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
edition = "2027"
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


def verify(carrot, root):
    root = root.resolve()
    mirror = root / "registry"
    digest = registry(mirror)
    marker = root / "loaded.txt"
    env = {**os.environ, "CARROT_PACKAGES": os.fspath(ROOT / "packages"), "CARROT_JOBS": "1",
           "CARROT_FOREIGN_TEST_MARKER": os.fspath(marker)}
    decl = f'\n[foreign.npm]\nhello = {{ package = "carrot-probe", version = "^1.2", registry = "{mirror.as_uri()}/" }}\n'
    native = project(root / "native", 'use hello.greeting\nfn main() { println("{}", greeting("café").unwrap()) }\n', decl)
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
    assert "Hello, café" in run([carrot, "run", ".", "--locked", "--offline"], native, env)
    assert marker.read_text(encoding="utf-8") == "runtime only"
    archives = list((native / "target").rglob(digest + ".tgz"))
    assert len(archives) == 1
    archives[0].write_bytes(archives[0].read_bytes() + b"changed")
    run([carrot, "check", ".", "--locked", "--offline"], native, env, fails=True)
    assert pinned == lock.read_bytes(), "integrity failure rewrote the pin"
    print("PASS foreign npm manifest, fetch/check isolation, deterministic locked replay, real call and integrity refusal")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    args = parser.parse_args()
    carrot = os.path.abspath(args.carrot) if "/" in args.carrot or "\\" in args.carrot else args.carrot
    with tempfile.TemporaryDirectory(prefix="carrot-foreign-flow-") as work:
        verify(carrot, Path(work))


if __name__ == "__main__":
    main()
