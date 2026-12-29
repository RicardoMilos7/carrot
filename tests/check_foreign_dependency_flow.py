#!/usr/bin/env python3
"""Exercise the foreign-dependency CLI through one deterministic local registry."""
import argparse
import base64
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile


ROOT = Path(__file__).resolve().parents[1]
PACKAGE = """[package]
name = "foreign_flow_test"
version = "0.1.0"
"""


def registry(root):
    root.mkdir()
    files = {
        "package.json": json.dumps({"name": "carrot-probe", "version": "1.2.3", "type": "module",
                                    "exports": "./index.js", "types": "./index.d.ts",
                                    "scripts": {"postinstall": "node install.js"}}),
        "index.js": ("import { writeFileSync } from 'node:fs';\n"
                     "if (process.env.CARROT_FOREIGN_TEST_MARKER) writeFileSync(process.env.CARROT_FOREIGN_TEST_MARKER, 'runtime only');\n"
                     "export function greeting(name) { return 'Hello, ' + name; }\n"),
        "index.d.ts": "/** Greet a person by their chosen name. */\nexport declare function greeting(name: string): string;\n",
        "install.js": "throw new Error('npm lifecycle code was executed');\n",
    }
    tar = io.BytesIO()
    with tarfile.open(fileobj=tar, mode="w") as archive:
        for name, value in files.items():
            body = value.encode("utf-8")
            entry = tarfile.TarInfo("package/" + name)
            entry.size = len(body)
            archive.addfile(entry, io.BytesIO(body))
    packed = gzip.compress(tar.getvalue(), mtime=0)
    archive_path = root / "probe.tgz"
    archive_path.write_bytes(packed)
    lock = {
        "name": "carrot-probe",
        "versions": {"1.2.3": {"name": "carrot-probe", "version": "1.2.3",
                               "dist": {"tarball": archive_path.as_uri(),
                                        "integrity": "sha512-" + base64.b64encode(hashlib.sha512(packed).digest()).decode()}}},
    }
    (root / "carrot-probe").write_text(json.dumps(lock), encoding="utf-8")
    return hashlib.sha256(packed).hexdigest()


def run(args, cwd, env, *, fails=False):
    result = subprocess.run([os.fspath(a) for a in args], cwd=cwd, env=env, capture_output=True, timeout=180)
    output = (result.stdout + result.stderr).decode("utf-8", "replace")
    if (result.returncode != 0) != fails:
        raise AssertionError(f"{args}: unexpected status {result.returncode}\n{output}")
    return output


def project(root, source, extras):
    root.mkdir()
    (root / "src").mkdir()
    (root / "carrot.toml").write_text(PACKAGE + extras, encoding="utf-8")
    (root / "src/main.ct").write_text(source, encoding="utf-8")
    return root


def verify_lsp(carrot, root, env):
    """Talk to the actual compiler's language server using the index produced by fetch."""
    source = root / "src/main.ct"
    text = source.read_text(encoding="utf-8")
    document = {"uri": source.as_uri()}
    frames = bytearray()

    def send(method, params=None, request=None):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if request is not None:
            msg["id"] = request
        payload = json.dumps(msg).encode("utf-8")
        frames.extend(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)

    def at(mark, n):
        prefix = text[:text.index(mark) + n]
        return {"textDocument": document, "position": {
            "line": prefix.count("\n"), "character": len(prefix.rsplit("\n", 1)[-1].encode("utf-16-le")) // 2}}

    send("initialize", {"rootUri": root.as_uri(), "capabilities": {}}, 1)
    send("initialized", {})
    send("textDocument/didOpen", {"textDocument": {**document, "languageId": "carrot", "version": 1, "text": text}})
    send("textDocument/completion", at("hello.greeting", len("hello.")), 2)
    send("textDocument/hover", at('greeting("', 1), 3)
    send("textDocument/signatureHelp", at('greeting("', len("greeting(")), 4)
    send("textDocument/definition", at('greeting("', 1), 5)
    send("shutdown", request=6)
    send("exit")
    result = subprocess.run([carrot, "lsp"], cwd=root, env=env, input=frames, capture_output=True, timeout=60)
    if result.returncode:
        raise AssertionError(f"carrot lsp: {result.returncode}\n{result.stderr.decode('utf-8', 'replace')}")

    responses = {}
    wire = io.BytesIO(result.stdout)
    while line := wire.readline():
        key, value = line.decode().strip().split(":", 1)
        assert key.lower() == "content-length" and not wire.readline().strip(), line
        message = json.loads(wire.read(int(value)))
        if "id" in message:
            assert "error" not in message, message
            responses[message["id"]] = message["result"]

    assert any(item["label"] == "greeting" for item in responses[2]["items"]), responses[2]
    hover = responses[3]["contents"]["value"]
    assert "greeting(name: String): Result<String>" in hover and "Greet a person" in hover, hover
    signature = responses[4]["signatures"][0]
    assert "greeting(name: String): Result<String>" in signature["label"], signature
    assert "Greet a person" in signature["documentation"]["value"], signature
    upstream = next((loc for loc in responses[5] if loc["uri"].endswith("/index.d.ts")), None)
    # "export declare function " is 24 UTF-16 code units before the function name on line 2.
    assert upstream is not None and upstream["range"]["start"] == {"line": 1, "character": 24}, responses[5]


def verify(carrot, root):
    root = root.resolve()
    mirror = root / "registry"
    digest = registry(mirror)
    marker = root / "loaded.txt"
    env = {**os.environ, "CARROT_JOBS": "1", "CARROT_FOREIGN_TEST_MARKER": os.fspath(marker)}
    env.setdefault("CARROT_PACKAGES", os.fspath(ROOT / "packages"))
    decl = f'\n[foreign.npm]\nhello = {{ package = "carrot-probe", version = "^1.2", registry = "{mirror.as_uri()}/" }}\n'
    native = project(root / "native", 'use hello.greeting\nfn main(): Result<()> { println("{}", greeting("café".to_string())?); Result.Ok(()) }\n', decl)
    manifest = (native / "carrot.toml").read_bytes()
    lock = native / "carrot.foreign.lock"

    run([carrot, "fetch", ".", "--locked"], native, env, fails=True)
    assert not lock.exists() and (native / "carrot.toml").read_bytes() == manifest
    moved = mirror.rename(root / "registry-unavailable")
    run([carrot, "check", ".", "--offline"], native, env, fails=True)
    assert not lock.exists()
    moved.rename(mirror)
    run([carrot, "fetch", "."], native, env)
    pinned = lock.read_bytes()
    assert digest.encode() in pinned and b"1.2.3" in pinned
    assert (native / "carrot.toml").read_bytes() == manifest
    indexes = list((native / "target").glob("carrot/foreign/v1/*/index.json"))
    assert len(indexes) == 1
    index = indexes[0].read_bytes()
    unavailable = mirror.rename(root / "registry-unavailable-to-editor")
    try:
        verify_lsp(carrot, native, env)
    finally:
        unavailable.rename(mirror)
    assert not marker.exists(), "the editor imported or ran the fetched package"
    assert indexes[0].read_bytes() == index and lock.read_bytes() == pinned, "the editor rewrote the cache"
    bad_target = run([carrot, "check", ".", "--target", "wasm32-wasi", "--offline"], native, env, fails=True)
    assert "E0316" in bad_target and "carrot.toml" in bad_target and "hello" in bad_target
    unresolved = [carrot, "add", "missing", "--foreign", "npm", "--package", "carrot-probe",
                  "--version", "99.0.0", "--foreign-option", f'registry="{mirror.as_uri()}/"']
    run(unresolved, native, env, fails=True)
    assert (native / "carrot.toml").read_bytes() == manifest and lock.read_bytes() == pinned
    editing = project(root / "editing", "fn main() {}\n", "# Retain this configuration comment.\n")
    add = [carrot, "add", "hello", "--foreign", "npm", "--package", "carrot-probe",
           "--version", "1.2.3", "--foreign-option", f'registry="{mirror.as_uri()}/"']
    run(add, editing, env)
    edits = (editing / "carrot.toml").read_text(encoding="utf-8")
    assert "# Retain this configuration comment." in edits and "[foreign.npm]" in edits and "hello = " in edits
    run([carrot, "remove", "hello", "--foreign", "npm"], editing, env)
    edits = (editing / "carrot.toml").read_text(encoding="utf-8")
    assert "# Retain this configuration comment." in edits and "hello = " not in edits
    assert not marker.exists(), "fetch, add or remove executed the package"
    run([carrot, "check", ".", "--offline", "--locked"], native, env)
    assert not marker.exists(), "check executed the package"
    generated = sorted((p.name, p.read_bytes()) for p in (native / "target").rglob("*.ct"))
    assert generated and any(b"Greet a person by their chosen name" in content for _, content in generated)
    # Remove the registry entirely; build/run must use only previously verified bytes.
    mirror.rename(root / "registry-unavailable")
    run([carrot, "fetch", ".", "--locked", "--offline"], native, env)
    assert pinned == lock.read_bytes()
    assert generated == sorted((p.name, p.read_bytes()) for p in (native / "target").rglob("*.ct"))
    report = native / "build-inputs.txt"
    executable = native / ("probe.exe" if os.name == "nt" else "probe")
    run([carrot, "build", ".", "--locked", "--offline", "--emit-deps", report, "-o", executable], native, env)
    inputs = {Path(path).name: Path(path) for path in report.read_text(encoding="utf-8").splitlines()}
    assert inputs["carrot.foreign.lock"].is_file()
    assert hashlib.sha256(inputs[digest + ".tgz"].read_bytes()).hexdigest() == digest
    assert not marker.exists(), "build executed the package"
    assert "Hello, café" in run([carrot, "run", ".", "--locked", "--offline"], native, env)
    assert marker.read_text(encoding="utf-8") == "runtime only"
    # Ship only the binary and locked sidecars. Neither the old project nor its registry is in the
    # launch CWD; a missing resource must be named, not silently taken from the remaining cache.
    suffix = ".exe" if os.name == "nt" else ""
    bundle = root / "install a"
    app = bundle / ("greet" + suffix)
    command = [carrot, "build", ".", "--bundle-foreign", "--locked", "--offline", "-o", app]
    marker.unlink()
    run(command, native, env)
    run(command, native, env)
    assert not marker.exists(), "staging executed package code"
    gone = native.rename(root / "old source")
    relocated = bundle.rename(root / "install b")
    try:
        assert "Hello, café" in run([relocated / app.name], root, env)
        payload, = (relocated / "carrot.foreign").glob("npm-hello-*")
        (payload / "adapter.mjs").rename(payload / "missing.mjs")
        assert payload.name in run([relocated / app.name], root, env, fails=True)
        (payload / "missing.mjs").rename(payload / "adapter.mjs")
    finally:
        gone.rename(native)
        relocated.rename(bundle)
    extra = bundle / "carrot.foreign" / payload.name / "extra.js"
    extra.write_text("extra", encoding="utf-8")
    # Rendered diagnostics wrap at the terminal width, especially for Windows paths.
    # Assert the structured error and the actual offending file instead.
    output = run(command + ["--diagnostic-format", "json"], native, env, fails=True)
    diagnostics = [json.loads(line) for line in output.splitlines() if line.startswith("{")]
    assert any(d.get("code") == "E0316" and d.get("severity") == "error"
               and "unexpected foreign bundle file: extra.js" in d.get("message", "")
               for d in diagnostics), output
    assert extra.read_text(encoding="utf-8") == "extra", "integrity refusal changed the bundle"
    archives = list((native / "target").rglob(digest + ".tgz"))
    assert len(archives) == 1
    archives[0].write_bytes(archives[0].read_bytes() + b"changed")
    run([carrot, "check", ".", "--locked", "--offline"], native, env, fails=True)
    assert pinned == lock.read_bytes(), "integrity failure rewrote the pin"
    print("PASS foreign npm manifest, offline LSP, fetch/check isolation, locked replay, real call and integrity refusal")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    args = parser.parse_args()
    carrot = os.path.abspath(args.carrot) if "/" in args.carrot or "\\" in args.carrot else args.carrot
    with tempfile.TemporaryDirectory(prefix="carrot-foreign-flow-") as work:
        verify(carrot, Path(work))


if __name__ == "__main__":
    main()
