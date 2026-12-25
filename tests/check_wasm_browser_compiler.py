#!/usr/bin/env python3
"""Real Carrot → browser WebAssembly conformance (issue #1530, spec/wasm-browser.md).

The separate check_wasm_browser.py validates the JS loader's raw C ABI.
This suite uses the actual Carrot compiler, not a C stand-in.
"""

import argparse
from functools import partial
import json
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from threading import Event, Thread
import time

from check_wasm import (
    Case, FIXTURES as WASI_FIXTURES, PROGRAMS as WASI_PROGRAMS, ROOT, UNIT_TESTS as WASI_UNIT_TESTS, allocator_leak, assert_marked_refusal,
    build, compare, describe, executable, parity_case, require, run, success, tests_summary,
)


FIXTURES = ROOT / "tests" / "wasm_browser_compiler"
TARGET = ("--target", "wasm32-browser")
LEGACY_TARGET = ("--target", "wasm32-unknown-unknown")
# There is no browser line-oriented stdin. The rest of the portable roster
# includes argv (supplied explicitly, not the ambient environment), stdout,
# stderr, exit, UTF-8, allocators, consts, generics, and build scripts.
PROGRAMS = tuple(item for item in WASI_PROGRAMS if item != "m24_stdlib/io_stdin_read_bytes.ct")
UNIT_TESTS = tuple(item for item in WASI_UNIT_TESTS if not item[0].startswith("wasm/")) + (
    ("m24_stdlib/float_math_exact.ct", "", 4),
    ("m24_stdlib/float_parse_binary64.ct", "", 4),
)


def in_browser(engine, browser, folder, script, expected, cwd, env, *, chromium_gpu=False, chromium_args=()):
    # A dedicated ephemeral loopback directory, not the source tree or the
    # user's files. A real HTTP origin allows ESM + fetch of the wasm module.
    page = folder / "index.html"
    page.write_text(
        f'''<!doctype html><meta charset="utf-8"><title>Carrot browser conformance</title>
<pre id="carrot-result"></pre>
<script type="module">
const status = document.getElementById("carrot-result");
let result;
try {{
    const {{verify}} = await import("./{script}");
    result = {{ok: true, text: await verify()}};
}} catch (error) {{
    result = {{ok: false, text: String(error?.stack ?? error)}};
}}
status.textContent = result.text;
await fetch("/__result", {{method: "POST", body: JSON.stringify(result)}});
</script>''',
        encoding="utf-8",
    )
    complete = Event()
    reports = []

    class Handler(SimpleHTTPRequestHandler):
        def log_message(self, _format, *_args):
            pass

        def do_POST(self):
            if self.path != "/__result":
                self.send_error(404)
                return
            size = int(self.headers.get("Content-Length", "0"))
            if not 0 < size <= 16384:
                self.send_error(400)
                return
            reports.append(self.rfile.read(size))
            self.send_response(204)
            self.end_headers()
            complete.set()

    handler = partial(Handler, directory=folder)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        server.daemon_threads = True
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            url = f"http://127.0.0.1:{server.server_port}/index.html"
            if engine == "manual":
                print(f"Open in the browser under test ({cwd.name}/{folder.name}): {url}", flush=True)
                require(complete.wait(180), f"No report received for {url} after 180 seconds")
            else:
                with tempfile.TemporaryDirectory(prefix=f"{engine}-profile-", dir=cwd) as profile, tempfile.TemporaryFile() as log:
                    # Keep the page event loop alive until async promises and fetch settle.
                    browser_env = env
                    if engine == "firefox":
                        browser_env = dict(env, HOME=profile, XDG_CONFIG_HOME=f"{profile}/config",
                                           XDG_CACHE_HOME=f"{profile}/cache", XDG_RUNTIME_DIR=profile)
                        cmd = [browser, "-headless", "-no-remote", "-profile", profile, url]
                    else:
                        cmd = [
                            browser, "--headless", "--disable-background-networking", "--no-first-run",
                            "--no-proxy-server", "--remote-debugging-port=0", f"--user-data-dir={profile}",
                            "--no-sandbox", "--disable-dev-shm-usage",
                            *(("--enable-unsafe-webgpu", "--use-angle=swiftshader", "--enable-unsafe-swiftshader",
                               "--use-vulkan=swiftshader", "--enable-features=Vulkan")
                              if chromium_gpu else ("--disable-gpu",)),
                            *chromium_args,
                            url,
                        ]
                    process = subprocess.Popen(cmd, cwd=cwd, env=browser_env, stdin=subprocess.DEVNULL, stdout=log, stderr=log)
                    try:
                        deadline = time.monotonic() + 45
                        while not complete.wait(0.1) and process.poll() is None and time.monotonic() < deadline:
                            pass
                        if not complete.is_set():
                            log.seek(0, os.SEEK_END)
                            log.seek(max(0, log.tell() - 6000))
                            raise RuntimeError(f"{engine} did not report a result (exit {process.poll()}): {log.read()!r}")
                    finally:
                        if process.poll() is None:
                            process.terminate()
                            try:
                                process.wait(5)
                            except subprocess.TimeoutExpired:
                                process.kill()
                                process.wait()
        finally:
            server.shutdown()
            thread.join()
    observed = json.loads(reports[0])
    require(observed.get("ok") is True and isinstance(observed.get("text"), str)
            and (expected is None or observed["text"] == expected),
            f"{engine} {cwd.name}/{folder.name} conformance result: {observed!r}")
    return observed["text"]


def caller_slot_contracts(carrot, node, profile, cwd, env):
    """Check observable cleanup and the narrow LLVM contract on a fresh Wasm slot."""
    source = FIXTURES / "slot_contracts.ct"
    artifact = cwd / "slot_contracts.wasm"
    ir = cwd / "slot_contracts.ll"
    target = TARGET if profile else (*TARGET, "--emit-ir", ir)
    build(carrot, Case(source, source), profile, artifact, target, cwd, env)
    expected = (0, b"drop early\ndrop entered\n", b"")
    compare("owned direct-call argument drops", run([node, "--", artifact.with_suffix(".mjs"), artifact],
            cwd=cwd, env=env), expected)
    if not profile:  # Release may inline the entire call.
        lines = ir.read_text(encoding="utf-8").splitlines()
        calls = [line for line in lines if "call i64 @carrot.accept_slot(" in line]
        require(len(calls) == 1, "expected one unoptimized call to accept_slot")
        args = calls[0].split("@carrot.accept_slot(", 1)[1].split(")", 1)[0].split(", ")
        slots = [i for i, arg in enumerate(args) if "noalias" in arg.split()]
        require(len(slots) == 1, f"only the fresh slot may be noalias: {args}")
        index = slots[0]
        attrs = args[index].split()
        require("nonnull" in attrs and "align" in attrs and attrs[attrs.index("align") + 1] == "8",
                f"missing actual non-null 8-byte packet alignment: {attrs}")
        require(len(args) >= index + 3 and args[index + 1].split()[-1] == args[index + 2].split()[-1],
                f"both ordinary references must name the same object: {args}")
    return artifact


def program_matrix(carrot, node, profile, cwd, env):
    modules = []
    for i, relative in enumerate(PROGRAMS):
        case = parity_case(relative)
        native = cwd / f"native-{i}"
        artifact = cwd / f"browser-{i}.wasm"
        build(carrot, case, profile, native, (), cwd, env)
        compare(f"native {relative}", run([native, *case.args], cwd=cwd, env=env), case.expected)
        build(carrot, case, profile, artifact, TARGET, cwd, env)
        loader = artifact.with_suffix(".mjs")
        require(loader.is_file(), f"compiler did not emit {loader}")
        compare(f"browser/Node {relative}",
                run([node, "--", loader, artifact, *case.args], cwd=cwd, env=env), case.expected)
        modules.append(artifact)
    for name, stdout in (("target_facts", b"32-bit browser target\n"),
                         ("dead_native_branch", b"native browser branch omitted\n"),
                         ("zeroed_list", b"zeroed list passed\n"),
                         ("aggregate_abi", b"drop direct\ndrop closure\ndrop any\naggregate value ABI passed\n")):
        source = FIXTURES / f"{name}.ct"
        artifact = cwd / f"{name}.wasm"
        build(carrot, Case(source, source), profile, artifact, TARGET, cwd, env)
        compare(name, run([node, "--", artifact.with_suffix(".mjs"), artifact], cwd=cwd, env=env), (0, stdout, b""))
        modules.append(artifact)
    modules.append(caller_slot_contracts(carrot, node, profile, cwd, env))
    source = FIXTURES / "numeric.ct"
    numeric = Case(source, source)
    native = cwd / "numeric-native"
    artifact = cwd / "numeric.wasm"
    expected = (0, b"numeric 1.25 -0.5\n", b"")
    build(carrot, numeric, profile, native, (), cwd, env)
    compare("native clocks/entropy/float math", run([native], cwd=cwd, env=env), expected)
    build(carrot, numeric, profile, artifact, TARGET, cwd, env)
    compare("browser clocks/entropy/float math", run([node, "--", artifact.with_suffix(".mjs"), artifact], cwd=cwd, env=env), expected)
    modules.append(artifact)
    success(run([node, FIXTURES / "verify_modules.mjs", *modules], cwd=cwd, env=env))



def failure_paths(carrot, node, profile, cwd, env):
    for relative, expected_stdout, diagnostic in (
        ("m02_basics/panic_flushes_stdout.ct", b"flushed line\n", b"boom"),
        ("m16_errors/main_result_err.ct", b"before\n", b"loading settings: cannot read cfg.toml: not found"),
    ):
        source = ROOT / "tests" / relative
        artifact = cwd / f"{source.stem}.wasm"
        build(carrot, Case(source, source), profile, artifact, TARGET, cwd, env)
        result = run([node, "--", artifact.with_suffix(".mjs"), artifact], cwd=cwd, env=env)
        require(result.returncode > 0 and result.stdout == expected_stdout and diagnostic in result.stderr, describe(result))


def direct_cli_runs(carrot, profile, cwd, env):
    for relative in ("m09_stdlib/env_args.ct", "m09_stdlib/exit_code.ct", "m24_stdlib/io_stdout_write_bytes.ct"):
        case = parity_case(relative)
        result = run([carrot, "run", "--offline", *profile, *TARGET, case.target, "--", *case.args], cwd=cwd, env=env)
        compare(f"carrot run {relative}", result, case.expected)
    for relative, selection, count in UNIT_TESTS:
        path = ROOT / "tests" / relative
        tests_summary(carrot, path, selection, count, profile, (), cwd, env)
        tests_summary(carrot, path, selection, count, profile, TARGET, cwd, env)
    allocator_leak(carrot, profile, (), cwd, env)
    allocator_leak(carrot, profile, TARGET, cwd, env)


def browser_hello(carrot, engine, browser, profile, cwd, env):
    folder = cwd / "hello-page"
    folder.mkdir()
    artifact = folder / "hello.wasm"
    build(carrot, parity_case("m01_hello/hello.ct"), profile, artifact, TARGET, cwd, env)
    script = "hello_browser.mjs"
    shutil.copyfile(FIXTURES / script, folder / script)
    in_browser(engine, browser, folder, script, "browser compiler hello passed", cwd, env)



def typed_interop(carrot, node, engine, browser, profile, cwd, env):
    project = ROOT / "packages" / "browser" / "examples" / "web"
    folder = cwd / "typed-page"
    folder.mkdir()
    artifact = folder / "typed.wasm"
    build(carrot, Case(project / "src/main.ct", project), profile, artifact, TARGET, cwd, env)
    shutil.copyfile(project / "verify.mjs", folder / "api_verify.mjs")
    script = folder / "typed_browser.mjs"
    shutil.copyfile(FIXTURES / script.name, script)
    expected = "browser API interoperability passed"
    program = f"import {{verify}} from {json.dumps(script.as_uri())}; console.log(await verify());"
    if node is not None:
        result = run([node, "--input-type=module", "-e", program], cwd=cwd, env=env)
        compare("typed browser API under Node", result, (0, (expected + "\n").encode(), b""))
    in_browser(engine, browser, folder, script.name, expected, cwd, env)


def cli_refusals(carrot, cwd, env):
    source = ROOT / "tests" / "m01_hello" / "hello.ct"
    for extra, diagnostic in (
        (("--sanitize", "address"), b"`--target` cannot be combined"),
        (("--pgo-generate",), b"profile-guided optimization"),
        (("--link-lib", "not-a-browser-library"), b"`--link-lib` is not supported"),
        (("--backend", "cranelift"), b"`--backend cranelift` is not supported"),
    ):
        result = run([carrot, "build", source, *TARGET, *extra], cwd=cwd, env=env)
        require(result.returncode == 2 and diagnostic in result.stderr, describe(result))



def toolchain_boundaries(carrot, node, cwd, env):
    case = parity_case("m01_hello/hello.ct")
    missing = os.fspath(cwd / "missing-wasi-tool")
    no_wasi = dict(env, CARROT_CC=missing, CARROT_CC_WASM32_WASI=missing, CARROT_SYSROOT=missing,
                   CARROT_SYSROOT_WASM32_WASI=missing, CARROT_WASI_RUNNER=missing)
    artifact = cwd / "custom module.browser-wasm"
    loader = Path(str(artifact) + ".mjs")
    build(carrot, case, (), artifact, TARGET, cwd, no_wasi)
    require(loader.is_file(), "compiler did not preserve the custom filename when emitting the loader")
    # wasm-ld can record the output name in a custom section. Compare the
    # spellings at the same path so this only measures the target alias.
    wasm, esm = artifact.read_bytes(), loader.read_bytes()
    build(carrot, case, (), artifact, LEGACY_TARGET, cwd, no_wasi)
    require(artifact.read_bytes() == wasm, "browser target spellings emitted different modules")
    require(loader.read_bytes() == esm, "browser target spellings emitted different loaders")
    compare("freestanding module without a WASI SDK/sysroot/runner configuration",
            run([node, "--", loader, artifact], cwd=cwd, env=env), case.expected)
    from_default = cwd / "run-default.mjs"
    from_default.write_text(
        "import { pathToFileURL } from 'node:url';\n"
        "const { instantiate } = await import(pathToFileURL(process.argv[2]));\n"
        "const session = await instantiate(undefined, { stdout: bytes => process.stdout.write(bytes) });\n"
        "try { process.exitCode = session.run(); } finally { session.dispose(); }\n",
        encoding="utf-8",
    )
    compare("custom filename resolves relative to the generated loader without an explicit module URL",
            run([node, "--", from_default, loader], cwd=cwd, env=env), case.expected)

    artifact = cwd / "preserve.wasm"
    loader = artifact.with_suffix(".mjs")
    original = b"// Application-owned JavaScript file.\n"
    loader.write_bytes(original)
    result = run([carrot, "build", "--offline", *TARGET, case.target, "-o", artifact], cwd=cwd, env=env)
    require(result.returncode != 0 and b"cannot overwrite" in result.stderr and
            loader.read_bytes() == original and not artifact.exists(), describe(result))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", ROOT / "target/ci/carrot"))
    parser.add_argument("--node", default=os.environ.get("CARROT_BROWSER_NODE", os.environ.get("NODE", "node")))
    browsers = parser.add_mutually_exclusive_group()
    browsers.add_argument("--chromium", help="Path to Chrome/Chromium (default: CHROMIUM or chromium)")
    browsers.add_argument("--firefox", help="Path to Firefox; uses an isolated headless profile")
    browsers.add_argument("--manual-browser", action="store_true", help="Print loopback URLs for a real installed browser")
    parser.add_argument("--browser-only", action="store_true", help="Skip the native and Node suites; run browser pages only")
    parser.add_argument("--profile", choices=("debug", "release"), action="append", help="default: both")
    args = parser.parse_args()
    carrot = executable(args.carrot)
    node = None if args.browser_only else executable(args.node)
    if args.manual_browser:
        engine, browser = "manual", None
    elif args.firefox:
        engine, browser = "firefox", executable(args.firefox)
    else:
        engine, browser = "chromium", executable(args.chromium or os.environ.get("CHROMIUM", "chromium"))
    env = dict(os.environ, CARROT_JOBS=os.environ.get("CARROT_JOBS", "2"),
               CARROT_PACKAGES=os.environ.get("CARROT_PACKAGES", os.fspath(ROOT / "packages")), NO_COLOR="1")
    if node is not None:
        env["CARROT_BROWSER_NODE"] = os.fspath(node)
    with tempfile.TemporaryDirectory(prefix="carrot-browser-") as temp:
        cwd = Path(temp).resolve()
        env["CARROT_TARGET_DIR"] = os.fspath(cwd / "target")
        env["CARROT_HOME"] = os.fspath(cwd / "carrot-home")
        for label in args.profile or ("debug", "release"):
            work = cwd / label
            work.mkdir()
            profile = ("--release",) if label == "release" else ()
            if node is not None:
                program_matrix(carrot, node, profile, work, env)
                direct_cli_runs(carrot, profile, work, env)
                failure_paths(carrot, node, profile, work, env)
            browser_hello(carrot, engine, browser, profile, work, env)
            typed_interop(carrot, node, engine, browser, profile, work, env)
            if args.browser_only:
                print(f"{label}: {engine} hello and typed Promise/DOM interop passed", flush=True)
                continue
            print(f"{label}: {len(PROGRAMS)} native/Node pairs, numeric/clock/entropy, target facts, module validation and failure reporting, "
                  f"{len(UNIT_TESTS)} unit selections and allocator leak, CLI run, {engine}, typed Promise/DOM interop")
        if args.browser_only:
            return 0
        toolchain_boundaries(carrot, node, cwd, env)
        cli_refusals(carrot, cwd, env)
        paths = sorted((WASI_FIXTURES / "refusals").glob("*.ct")) + sorted((FIXTURES / "refusals").glob("*.ct"))
        for fixture in paths:
            assert_marked_refusal(carrot, fixture, cwd, env, target=TARGET)
        print(f"{len(paths)} browser capability refusals checked at exact source lines in check and build")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except RuntimeError as error:
        print(error, file=sys.stderr)
        sys.exit(1)
