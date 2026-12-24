#!/usr/bin/env python3
"""Exercise the real Carrot CLI, Cargo, archive cache, trust, and native Rust ABI."""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
from urllib.parse import unquote

from lsp_probe import verify_callable


def package(index, download, name, version, files, *, dependencies=(), features=None,
            yanked=False, links=None, extra_tar=None):
    relative = f"{len(name)}/{name}" if len(name) < 3 else (
        f"3/{name[0]}/{name}" if len(name) == 3 else f"{name[:2]}/{name[2:4]}/{name}"
    )
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.PAX_FORMAT) as tar:
        for path, text in sorted(files.items()):
            body = text.encode()
            header = tarfile.TarInfo(f"{name}-{version}/{path}")
            header.size = len(body)
            tar.addfile(header, io.BytesIO(body))
        if extra_tar is not None:
            tar.addfile(extra_tar)
    data = gzip.compress(buf.getvalue(), mtime=0)
    archive_path = download / f"{name}-{version}.crate"
    archive_path.write_bytes(data)
    artifact = {
        "name": name, "vers": version, "deps": list(dependencies), "features": {},
        "features2": features or {}, "cksum": hashlib.sha256(data).hexdigest(),
        "v": 2, "yanked": yanked, "links": links,
    }
    sparse = index / relative
    sparse.parent.mkdir(parents=True, exist_ok=True)
    with sparse.open("a", encoding="utf-8") as file:
        print(json.dumps(artifact, separators=(",", ":")), file=file)
    return archive_path


def run(carrot, project, *args, env=None, ok=True, diagnostic=None):
    result = subprocess.run([carrot, *args], cwd=project, text=True, capture_output=True,
                            timeout=300, env=env)
    if (result.returncode == 0) != ok:
        raise AssertionError(f"{args}: status {result.returncode}\n{result.stdout}\n{result.stderr}")
    if diagnostic is not None and diagnostic not in " ".join(result.stderr.split()):
        raise AssertionError(f"{args}: missing {diagnostic!r}\n{result.stdout}\n{result.stderr}")
    return result.stdout.strip()


def metadata(root):
    index, download = root / "index", root / "download"
    index.mkdir()
    download.mkdir()
    (index / "config.json").write_text(json.dumps({
        "dl": f"{download.as_uri()}/{{crate}}-{{version}}.crate"
    }), encoding="utf-8")
    contents = {
        "Cargo.toml": '[package]\nname="engine"\nversion="1.5.0"\nedition="2024"\n[features]\nsimd=[]\n',
        "src/lib.rs": 'pub fn value() -> i32 { if cfg!(feature="simd") { 42 } else { -1 } }\n',
    }
    package(index, download, "engine", "1.5.0", contents, features={"simd": []})
    package(index, download, "engine", "1.6.0", contents, features={"simd": []}, yanked=True)
    deps = [{
        "name": "backend", "package": "engine", "req": "^1.4", "features": [], "optional": True,
        "default_features": False, "target": None, "kind": "normal", "registry": None,
    }]
    contents = {
        "Cargo.toml": '[package]\nname="example-math"\nversion="1.0.0"\nedition="2024"\n'
                      '[dependencies]\nbackend={package="engine",version="^1.4",optional=true,default-features=false}\n'
                      '[features]\nfast=["dep:backend","backend/simd"]\n',
        "src/lib.rs": '/// The example answer, provided by the optional engine.\n'
                      'pub fn answer() -> i32 { backend::value() }\n'
                      '/// Return the value with its concrete Rust type.\n'
                      'pub fn identity<T>(value: T) -> T { value }\n'
                      'pub struct Owned<T> { value: T }\n'
                      'impl<T: Copy> Owned<T> { pub fn new(value: T) -> Self { Self { value } }\n'
                      '/// Read without consuming the owned handle.\n'
                      'pub fn read(&self) -> T { self.value } }\n'
                      '/// Wake once before returning the requested value.\n'
                      'pub async fn delayed(value: i32) -> i32 { let mut wake = false; '
                      'std::future::poll_fn(|cx| if wake { std::task::Poll::Ready(value) } '
                      'else { wake = true; cx.waker().wake_by_ref(); std::task::Poll::Pending }).await }\n',
        "build.rs": 'fn main() { if let Some(path) = std::env::var_os("CARROT_CRATE_TEST_MARKER") { '
                    'std::fs::write(path, "compiled").unwrap(); } }\n',
    }
    archive = package(index, download, "example-math", "1.0.0", contents, dependencies=deps,
                      features={"fast": ["dep:backend", "backend/simd"]})
    return index, archive


def project(root, index, toolchain, package="example-math", features='["fast"]'):
    root.mkdir()
    (root / "src").mkdir()
    (root / "src/main.ct").write_text(
        "use arithmetic.example_math_answer\n"
        "fn main() { println(\"{}\", unsafe { example_math_answer() }) }\n", encoding="utf-8")
    source = f'''[package]
name = "crates_smoke"
version = "0.1.0"
edition = "2027"
[rust]
toolchain = "{toolchain}"
[foreign.crates]
arithmetic = {{ package = "{package}", version = "=1.0.0", registry = "{index.as_uri()}",
                features = {features}, default-features = false }}
'''.replace(",\n                features", ", features")
    (root / "carrot.toml").write_text(source, encoding="utf-8")
    return root


def verify_lsp(carrot, project, upstream, env):
    """Check that the generated ABI is visible through the real stdio LSP."""
    source = project / "src/main.ct"
    text = source.read_text(encoding="utf-8")
    doc = {"uri": source.as_uri()}
    frames = bytearray()

    def send(method, params=None, request=None):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if request is not None:
            msg["id"] = request
        payload = json.dumps(msg).encode("utf-8")
        frames.extend(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)

    def at(mark, n):
        prefix = text[:text.index(mark) + n]
        return {"textDocument": doc, "position": {
            "line": prefix.count("\n"), "character": len(prefix.rsplit("\n", 1)[-1].encode("utf-16-le")) // 2}}

    send("initialize", {"rootUri": project.as_uri(), "capabilities": {}}, 1)
    send("initialized", {})
    send("textDocument/didOpen", {"textDocument": {**doc, "languageId": "carrot", "version": 1, "text": text}})
    send("textDocument/completion", at("arithmetic.example_math_answer", len("arithmetic.")), 2)
    send("textDocument/hover", at("example_math_answer()", 1), 3)
    send("textDocument/definition", at("example_math_answer()", 1), 4)
    send("shutdown", request=5)
    send("exit")
    result = subprocess.run([carrot, "lsp"], cwd=project, input=frames, capture_output=True, timeout=60, env=env)
    assert result.returncode == 0, result.stderr.decode("utf-8", "replace")
    wire, responses = io.BytesIO(result.stdout), {}
    while line := wire.readline():
        key, value = line.decode().strip().split(":", 1)
        assert key.lower() == "content-length" and not wire.readline().strip(), line
        message = json.loads(wire.read(int(value)))
        if "id" in message:
            assert "error" not in message, message
            responses[message["id"]] = message["result"]
    assert any(item["label"] == "example_math_answer" for item in responses[2]["items"]), responses[2]
    hover = responses[3]["contents"]["value"]
    assert "example_math_answer()" in hover and "i32" in hover and "The example answer" in hover, hover
    want_uri = os.path.normcase(unquote(upstream.as_uri()))
    match = next((loc for loc in responses[4] if os.path.normcase(unquote(loc["uri"])) == want_uri), None)
    assert match is not None and match["range"]["start"] == {"line": 1, "character": 0}, responses[4]


def specialization(carrot, root, index, toolchain, env):
    """Compile and run the actual manifest-to-Carrot generic and async surface."""
    app = project(root / "specialized", index, toolchain)
    manifest = app / "carrot.toml"
    content = manifest.read_text(encoding="utf-8").replace(
        "default-features = false }",
        'default-features = false, instantiate = ["copy_i32 = identity::<i32>", '
        '"type BoxedInt = Owned::<i32> { new, read }"], async = ["later = delayed"] }',
    )
    manifest.write_text(content, encoding="utf-8")
    (app / "src/main.ct").write_text(
        """use arithmetic.{example_math_copy_i32, example_math_boxed_int_new, example_math_boxed_int_read,
    example_math_boxed_int_free, example_math_later_start, example_math_later_is_ready,
    example_math_later_poll, example_math_later_free}

fn main() {
    let a = unsafe { example_math_copy_i32(17) }
    let h = unsafe { example_math_boxed_int_new(25) }
    let b = unsafe { example_math_boxed_int_read(h) }
    unsafe { example_math_boxed_int_free(h) }
    let pending = unsafe { example_math_later_start(a + b) }
    let mut result: i32 = 0
    let before = unsafe { example_math_later_poll(pending, (&mut result) as CPtr<i32>) }
    let notified = unsafe { example_math_later_is_ready(pending) }
    let after = unsafe { example_math_later_poll(pending, (&mut result) as CPtr<i32>) }
    let stale = unsafe { example_math_later_poll(pending, (&mut result) as CPtr<i32>) }
    let released = unsafe { example_math_later_free(pending) }
    println("{} {} {} {} {} {}", before, notified, after, stale, released, result)
}
""", encoding="utf-8",
    )
    exe = app / ("example" + (".exe" if os.name == "nt" else ""))
    run(carrot, app, "fetch", ".", "--offline", env=env)
    run(carrot, app, "build", ".", "--offline", "--locked", "-o", str(exe), env=env)
    assert subprocess.check_output([exe], cwd=app, text=True, timeout=10).strip() == "0 1 1 -2 1 42"

    text = """use arithmetic
fn main() {
    let a = unsafe { arithmetic.example_math_copy_i32(17) }
    let h = unsafe { arithmetic.example_math_boxed_int_new(25) }
    let b = unsafe { arithmetic.example_math_boxed_int_read(h) }
    let future = unsafe { arithmetic.example_math_later_start(a + b) }
    unsafe { arithmetic.example_math_later_free(future) }
    unsafe { arithmetic.example_math_boxed_int_free(h) }
}
"""
    airgap = index.rename(root / "disconnected-sparse-index")
    try:
        for name, types, docs in [
            ("example_math_copy_i32", ("i32",), "Return the value with its concrete Rust type."),
            ("example_math_boxed_int_read", ("BoxedInt", "i32"), "Read without consuming the owned handle."),
            ("example_math_later_start", ("i32", "example_math_later_future"),
             "Wake once before returning the requested value."),
        ]:
            verify_callable(carrot, app, env, alias="arithmetic", call=f"arithmetic.{name}(",
                            name=name, types=types, docs=docs, upstream=(name, "src/lib.rs"), source_text=text)
    finally:
        airgap.rename(index)

    no_runtime = project(root / "unbound-tokio", index, toolchain)
    manifest = no_runtime / "carrot.toml"
    content = manifest.read_text(encoding="utf-8").replace(
        "default-features = false }",
        'default-features = false, async-runtime = "tokio", async = ["later = delayed"] }',
    )
    manifest.write_text(content, encoding="utf-8")
    run(carrot, no_runtime, "fetch", ".", "--offline", ok=False, env=env,
        diagnostic="Tokio version in the pinned Rust crate graph")
    assert not (no_runtime / "carrot.foreign.lock").exists()


def data_only(carrot, root, index, toolchain, env):
    """A crate with no exported functions must still be a usable, linked Carrot dependency."""
    files = {
        "Cargo.toml": '[package]\nname="just-data"\nversion="1.0.0"\nedition="2024"\n',
        "src/lib.rs": "#[repr(C)] pub struct Point { pub x: i32 }\npub enum Mode { Idle, Ready }\n",
    }
    package(index, root / "download", "just-data", "1.0.0", files)
    app = project(root / "data-only", index, toolchain, "just-data", features="[]")
    (app / "src/main.ct").write_text(
        "use arithmetic.{PointValue, ModeValue}\n"
        "fn main() {\n    let p = PointValue { x: 42 }\n"
        "    assert(ModeValue.Ready() != ModeValue.Idle())\n    println(\"{}\", p.x)\n}\n",
        encoding="utf-8")
    assert run(carrot, app, "run", ".", "--offline", env=env).splitlines()[-1] == "42"


def assert_no_native_shim(project, crate):
    # Cargo rustdoc may compile dependency rlibs, proc macros, and native
    # build-script libraries. It must not compile the generated static shim.
    for pattern in (f"lib{crate}_carrot_shim.a", f"{crate}_carrot_shim.lib"):
        assert not list((project / "target").rglob(pattern)), pattern


def rustdoc_parity(carrot, root, index, toolchain, env):
    """Same crate, three production entry points; no live registry or hand-edited binding."""
    fixture = Path(__file__).resolve().parents[1] / "rust"
    crate = root / "geometry"
    shutil.copytree(fixture / "geometry", crate, ignore=shutil.ignore_patterns("target"))
    files = {path.relative_to(crate).as_posix(): path.read_text(encoding="utf-8")
             for path in [crate / "Cargo.toml", *sorted((crate / "src").rglob("*.rs"))]}
    package(index, root / "download", "geometry", "0.1.0", files)
    standalone = root / "geometry.ct"
    run(carrot, root, "bindgen", "--rust", str(crate / "Cargo.toml"), "--out", str(standalone),
        "--shim", str(root / "geometry-shim"), "--rust-toolchain", toolchain, env=env)
    golden = (fixture / "expected/geometry.ct").read_text(encoding="utf-8")
    assert standalone.read_text(encoding="utf-8") == golden, "standalone bindgen differs from the golden"

    for source in ("path", "registry"):
        app = root / ("docs-" + source)
        (app / "src").mkdir(parents=True)
        (app / "src/main.ct").write_text(
            'use geo.geometry_native_add\nfn main() { println("{}", unsafe { geometry_native_add(20, 22) }) }\n',
            encoding="utf-8")
        dependency = '[rust.crates]\ngeo = {path = "../geometry"}\n' if source == "path" else ""
        (app / "carrot.toml").write_text('[package]\nname = "docs"\nversion = "0.1.0"\nedition = "2027"\n'
                                       f'[rust]\ntoolchain = "{toolchain}"\n' + dependency, encoding="utf-8")
        if source == "path":
            assert run(carrot, app, "run", ".", "--offline", env=env).splitlines()[-1] == "42"
            binding = app / "target/carrot/debug/rust-src/geo.ct"
        else:
            # Adding a crate is an explicit trusted operation. A new Rust import
            # should type-check, provide LSP and publish documentation immediately;
            # none of these probes is allowed to perform an application build.
            run(carrot, app, "add", "geo", "--foreign", "crates", "--package", "geometry",
                "--version", "=0.1.0", "--foreign-option", f"registry={json.dumps(index.as_uri())}",
                "--offline", env=env)
            assert_no_native_shim(app, "geometry")
            snapshot = next(app.glob("target/carrot/foreign/v1/*/index.json"))
            module, = json.loads(snapshot.read_text(encoding="utf-8"))["modules"]
            binding = snapshot.parent / module["file"]
            origins = {o["item"]: o for o in module["origins"]}
            for name, raw in [("CanvasOwned", "Canvas"), ("CanvasRef", "Canvas"),
                              ("KindValue", "Kind"), ("KindValue.Line", "KIND_LINE"),
                              ("Vec2Value", "Vec2"), ("Vec2Value.x", "Vec2.x")]:
                assert all(origins[name][k] == origins[raw][k] for k in ("file", "line", "column")), name
            verify_callable(carrot, app, env, alias="geo", call="KindValue.Line(", name="Line",
                            types=("KindValue",), docs="An open line", upstream=("KindValue.Line", "src/lib.rs"),
                            source_text="use geo.KindValue\nfn main() { let line = KindValue.Line() }\n")
            (app / "src/main.ct").write_text(
                "use geo.{Canvas, KindValue, Vec2Value}\n"
                "fn main() {\n    let canvas = Canvas.new(\"map\")\n"
                "    let point = Vec2Value { x: 20.0, y: 22.0 }\n"
                "    assert(canvas.len() == 0 && KindValue.Line() != KindValue.Point())\n"
                "    println(\"{}\", (point.x + point.y) as i32)\n}\n", encoding="utf-8")
            run(carrot, app, "check", ".", "--locked", "--offline", env=env)
            assert_no_native_shim(app, "geometry")
        # Includes skip notes: even spans from a vendored sparse-registry crate are
        # relative to its verified source root, never the transient build directory.
        assert binding.read_text(encoding="utf-8") == golden, source
        # Unlike passive check and LSP, the explicit documentation command may
        # run native build tooling as part of its established semantic docs path.
        api = json.loads(run(carrot, app, "doc", ".", "--output-format", "json", env=env))
        geo, = [module for module in api["modules"] if module["segments"] == ["geo"]]
        assert geo["file"] == "rust-bindings/geo.ct", geo["file"]
        items = {item["name"]: item for item in geo["items"]}
        assert "laid out as C" in items["Vec2"]["docs"], items["Vec2"]
        for name in ("Canvas", "CanvasOwned", "CanvasRef"):
            assert "A handle with a `Vec`" in items[name]["docs"], (source, name)
        for name in ("Vec2", "Vec2Value"):
            assert "laid out as C" in items[name]["docs"]
            member, = [f for f in items[name]["fields"] if f["name"] == "x"]
            assert "Horizontal Cartesian coordinate" in member["docs"], member
        assert "geometric primitive" in items["KindValue"]["docs"]
        assert "open line" in items["KIND_LINE"]["docs"]
        for name in ("geometry_native_len", "geometry_fill"):
            assert "\n\n# Safety\n" in items[name]["docs"], (source, items[name])
        if source == "registry":
            receipt = snapshot.read_bytes()
            # The first native build reuses the already published declarations.
            assert run(carrot, app, "run", ".", "--offline", "--locked", env=env).splitlines()[-1] == "42"
            assert snapshot.read_bytes() == receipt
    print("PASS Rust path / explicit add / standalone declarations, pre-build LSP, rustdoc and docs")


def add_transaction(carrot, root, index, toolchain, env):
    """Generate only the explicitly added alias, and retain prior publication on rustdoc failure."""
    app = project(root / "add-transaction", index, toolchain)
    manifest = app / "carrot.toml"
    before = manifest.read_text(encoding="utf-8")
    (app / "src/main.ct").write_text("fn this is not yet a complete Carrot program", encoding="utf-8")
    assert not (app / "carrot.foreign.lock").exists()
    marker = root / "unrelated-script-ran"
    env = dict(env, CARROT_CRATE_TEST_MARKER=str(marker))
    run(carrot, app, "fetch", ".", "--offline", env=env)
    assert not marker.exists()
    snapshot = next(app.glob("target/carrot/foreign/v1/*/index.json"))
    before_module, = json.loads(snapshot.read_bytes())["modules"]
    assert before_module["alias"] == "arithmetic" and before_module.get("note")
    add = ("--foreign", "crates", "--foreign-option", f"registry={json.dumps(index.as_uri())}", "--offline")
    run(carrot, app, "add", "geo", "--package", "geometry", "--version", "=0.1.0", *add, env=env)
    assert before.rstrip() in manifest.read_text(encoding="utf-8")
    assert not marker.exists(), "adding geometry executed an unrelated pending alias's build script"
    modules = {m["alias"]: m for m in json.loads(snapshot.read_bytes())["modules"]}
    assert modules["arithmetic"] == before_module, "adding geometry changed the unrelated deferred alias"
    assert "note" not in modules["geo"]
    assert "struct CanvasOwned" in (snapshot.parent / modules["geo"]["file"]).read_text(encoding="utf-8")
    # Removing a declaration remains passive. Generate the selected original
    # dependency now, proving add is trusted without running our broken app.
    run(carrot, app, "remove", "geo", "--foreign", "crates", "--offline", env=env)
    assert not marker.exists(), "remove executed a Rust build script"
    run(carrot, app, "add", "arithmetic", "--package", "example-math", "--version", "=1.0.0",
        "--features", "fast", "--no-default-features", *add, env=env)
    assert marker.read_text(encoding="utf-8") == "compiled", "explicit Rust add didn't run rustdoc"
    marker.unlink()
    assert_no_native_shim(app, "example_math")
    (app / "src/main.ct").write_text(
        "use arithmetic.answer\nfn main() { println(\"{}\", answer()) }\n", encoding="utf-8")
    run(carrot, app, "check", ".", "--locked", "--offline", env=env)
    verify_callable(carrot, app, env, alias="arithmetic", call="arithmetic.answer(", name="answer",
                    types=("i32",), docs="The example answer", upstream=("answer", "src/lib.rs"),
                    source_text="use arithmetic\nfn main() { let n = arithmetic.answer() }\n")
    assert not marker.exists(), "check or LSP executed a Rust build script"
    assert_no_native_shim(app, "example_math")

    files = {
        "Cargo.toml": '[package]\nname="broken-docs"\nversion="1.0.0"\nedition="2024"\n',
        "src/lib.rs": 'compile_error!("intentional Rust doc generation failure");\n',
    }
    package(index, root / "download", "broken-docs", "1.0.0", files)
    # A failed add/replace cannot silently overwrite a previously working
    # manifest, its pins, or the index used by the open editor.
    paths = (manifest, app / "carrot.foreign.lock", app / "carrot.lock", snapshot)
    receipts = {p: p.read_bytes() if p.exists() else None for p in paths}
    run(carrot, app, "add", "arithmetic", "--package", "broken-docs", "--version", "=1.0.0",
        *add, env=env, ok=False, diagnostic="intentional Rust doc generation failure")
    assert all((p.read_bytes() if p.exists() else None) == previous for p, previous in receipts.items())
    run(carrot, app, "check", ".", "--locked", "--offline", env=env)
    assert run(carrot, app, "run", ".", "--locked", "--offline", env=env).splitlines()[-1] == "42"
    print("PASS Explicit add targeted generation, passive remove, and transactional Rustdoc failure")


def smoke(carrot, root, toolchain):
    index, archive = metadata(root)
    source = project(root / "app", index, toolchain)
    marker = root / "build-script-ran"
    env = dict(os.environ, CARROT_CRATE_TEST_MARKER=str(marker))
    run(carrot, source, "fetch", ".", "--offline", env=env)
    assert not marker.exists(), "fetch ran a native build script"
    lock_path = source / "carrot.foreign.lock"
    lock = lock_path.read_bytes()
    assert b"engine@1.5.0" in lock and b"1.6.0" not in lock
    run(carrot, source, "fetch", ".", "--offline", "--locked", env=env)
    assert lock_path.read_bytes() == lock and not marker.exists()
    run(carrot, source, "check", ".", "--offline", "--locked", env=env, ok=False,
        diagnostic="its bindings have not been generated")
    assert not marker.exists(), "cold check ran a native build script"
    title = "example" + (".exe" if os.name == "nt" else "")
    target = source / title
    run(carrot, source, "build", ".", "--offline", "--locked", "-o", str(target), env=env)
    assert marker.read_text(encoding="utf-8") == "compiled"
    snapshot = next((source / "target/carrot/foreign/v1").glob("*/index.json"))
    snapshot_bytes = snapshot.read_bytes()
    index_data = json.loads(snapshot_bytes)
    module = index_data["modules"][0]
    binding = snapshot.parent / module["file"]
    assert "/// The example answer, provided by the optional engine." in binding.read_text(encoding="utf-8")
    upstream = next(o for o in module["origins"] if o["item"] == "example_math_answer")
    upstream_file = snapshot.parent / upstream["file"]
    if os.name == "nt":
        assert len(str(upstream_file.parent.parent).encode("utf-16-le")) // 2 >= 260, upstream_file
    assert upstream["line"] == 2 and upstream["column"] == 1
    assert hashlib.sha256(upstream_file.read_bytes()).hexdigest() == upstream["sha256"]
    verify_lsp(carrot, source, upstream_file, env)
    output = subprocess.check_output([target], cwd=source, text=True, timeout=10)
    assert output.strip() == "42", output
    run(carrot, source, "check", ".", "--offline", "--locked", env=env)
    run(carrot, source, "build", ".", "--release", "--offline", "--locked", "-o", str(target), env=env)
    assert subprocess.check_output([target], cwd=source, text=True, timeout=10).strip() == "42"
    assert snapshot.read_bytes() == snapshot_bytes, "a warm native build changed binding source links"

    rustdoc_parity(carrot, root, index, toolchain, env)
    add_transaction(carrot, root, index, toolchain, env)
    specialization(carrot, root, index, toolchain, env)
    data_only(carrot, root, index, toolchain, env)

    # A transitive Carrot crate can never make the entry application's build
    # run its Rust build scripts without an explicit allow entry.
    untrusted = root / "untrusted-entry"
    (untrusted / "src").mkdir(parents=True)
    (untrusted / "src/main.ct").write_text("fn main() {}\n", encoding="utf-8")
    (untrusted / "carrot.toml").write_text(
        '[package]\nname="untrusted_entry"\nversion="0.1.0"\nedition="2027"\n'
        '[dependencies]\ncrates_smoke={path="../app"}\n', encoding="utf-8")
    marker.unlink()
    run(carrot, untrusted, "build", ".", "--offline", ok=False, diagnostic="not trusted by the entry package", env=env)
    assert not marker.exists()

    # A cached directory source cannot replace an archived build script,
    # even when the original verified .crate bytes still exist.
    script = next(source.glob("target/carrot/foreign/v1/*/*/*/*/vendor/example-math-1.0.0/build.rs"))
    saved = script.read_bytes()
    script.write_bytes(saved.replace(b"compile", b"MUTATED"))
    run(carrot, source, "build", ".", "--offline", "--locked", "-o", str(target), env=env, ok=False,
        diagnostic="does not match the verified archive")
    assert not marker.exists()
    script.write_bytes(saved)

    # Corrupted downloads are not admitted to a fresh cache; a source lock
    # never silently allows archive substitution.
    archive.write_bytes(b"not the indexed archive")
    corrupt = project(root / "bad-archive", index, toolchain)
    run(carrot, corrupt, "fetch", ".", "--offline", ok=False, diagnostic="SHA-256 mismatch", env=env)
    assert not (corrupt / "carrot.foreign.lock").exists()

    # Supply valid bytes and valid index SHA, but an invalid archive layout.
    download = archive.parent
    files = {"Cargo.toml": '[package]\nname="bad-layout"\nversion="1.0.0"\nedition="2024"\n'}
    header = tarfile.TarInfo("bad-layout-1.0.0/escape")
    header.type, header.linkname = tarfile.SYMTYPE, "../outside"
    package(index, download, "bad-layout", "1.0.0", files, extra_tar=header)
    layout = project(root / "bad-layout", index, toolchain, "bad-layout", features="[]")
    run(carrot, layout, "build", ".", "--offline", ok=False, diagnostic="links and special files are not allowed", env=env)
    assert not (layout / "carrot.foreign.lock").exists()
    assert not (layout / "outside").exists()

    print(f"PASS Cargo sparse resolution, checksums, trusted Rust FFI, and offline locked builds on {platform.system()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--toolchain", default="1.100.0")
    args = parser.parse_args()
    carrot = shutil.which(args.carrot)
    if carrot is None:
        parser.error("could not find the Carrot compiler")
    with tempfile.TemporaryDirectory(prefix="carrot crates-test-") as raw:
        root = Path(raw).resolve()
        if os.name == "nt":
            # Keep the application cwd short enough for subprocesses, but
            # make the content-addressed Cargo vendor cwd exceed MAX_PATH.
            root = root / "deep project tree with spaces" / "registry dependency regression"
            root.mkdir(parents=True)
        smoke(os.path.abspath(carrot), root, args.toolchain)


if __name__ == "__main__":
    main()
