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
EXE = ".exe" if os.name == "nt" else ""
LEGACY_TARGET = ("--target", "wasm32-unknown-unknown")
# There is no browser line-oriented stdin. The rest of the portable roster
# includes argv (supplied explicitly, not the ambient environment), stdout,
# stderr, exit, UTF-8, allocators, consts, generics, and build scripts.
PROGRAMS = tuple(item for item in WASI_PROGRAMS if item != "m24_stdlib/io_stdin_read_bytes.ct")
UNIT_TESTS = tuple(item for item in WASI_UNIT_TESTS if not item[0].startswith("wasm/")) + (
    ("m24_stdlib/float_math_exact.ct", "", 4),
    ("m24_stdlib/float_parse_binary64.ct", "", 4),
    ("m24_stdlib/float_parse_binary32.ct", "", 6),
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


def simd_deployment_profiles(carrot, node, cwd, env):
    """The same public program must link/run with and without a Wasm SIMD promise."""
    project = cwd / "cpu-profile"
    (project / "src").mkdir(parents=True)
    source = project / "src" / "main.ct"
    shutil.copyfile(ROOT / "tests/simd/codegen/src/main.ct", source)
    (project / "carrot.toml").write_text(
        '[package]\nname = "cpu_profile"\n[profile.vectors]\ninherits = "release"\n'
        'target-features = "+simd128"\n', encoding="utf-8",
    )
    case = Case(source, project)
    modules = []
    for profile in ("release", "vectors"):
        artifact = cwd / f"cpu-{profile}.wasm"
        build(carrot, case, ("--profile", profile), artifact, (*TARGET, "--emit", "asm"), cwd, env)
        asm = artifact.with_suffix(".s").read_text(encoding="utf-8")
        has_vectors = any(op in asm for op in ("i32x4.mul", "f32x4.sqrt", "i8x16.add_sat_u"))
        require(has_vectors == (profile == "vectors"), f"{profile}: unexpected SIMD instructions")
        compare(f"{profile}: browser SIMD program", run([node, "--", artifact.with_suffix(".mjs"), artifact],
                cwd=cwd, env=env), (0, b"40\n", b""))
        modules.append(artifact)
    return modules


def program_matrix(carrot, node, profile, cwd, env):
    modules = []
    for i, relative in enumerate(PROGRAMS):
        case = parity_case(relative)
        native = cwd / f"native-{i}{EXE}"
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
                         ("aggregate_abi", b"drop direct\ndrop closure\ndrop any\naggregate value ABI passed\n"),
                         ("quic_wire", b"WebTransport wire passed\n")):
        source = FIXTURES / f"{name}.ct"
        artifact = cwd / f"{name}.wasm"
        build(carrot, Case(source, source), profile, artifact, TARGET, cwd, env)
        compare(name, run([node, "--", artifact.with_suffix(".mjs"), artifact], cwd=cwd, env=env), (0, stdout, b""))
        modules.append(artifact)
    modules.append(caller_slot_contracts(carrot, node, profile, cwd, env))
    source = FIXTURES / "numeric.ct"
    numeric = Case(source, source)
    native = cwd / f"numeric-native{EXE}"
    artifact = cwd / "numeric.wasm"
    expected = (0, b"numeric 1.25 -0.5\n", b"")
    build(carrot, numeric, profile, native, (), cwd, env)
    compare("native clocks/entropy/float math", run([native], cwd=cwd, env=env), expected)
    build(carrot, numeric, profile, artifact, TARGET, cwd, env)
    compare("browser clocks/entropy/float math", run([node, "--", artifact.with_suffix(".mjs"), artifact], cwd=cwd, env=env), expected)
    modules.append(artifact)
    if profile:  # Both deployment contracts use release optimization.
        modules.extend(simd_deployment_profiles(carrot, node, cwd, env))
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


def runtime_skips(carrot, profile, cwd, env):
    source = FIXTURES / "runtime_skips.ct"
    for target in ((), TARGET):
        command = [carrot, "test", "--offline", "-j", "1", *profile, *target, "--format", "json", source]
        result = run([*command, "--filter", "skip"], cwd=cwd, env=env)
        success(result)
        events = [json.loads(line) for line in result.stdout.splitlines() if line.startswith(b"{")]
        skipped = [event for event in events if event.get("event") == "test_skipped"]
        require(len(skipped) == 4 and b"no browser display" in result.stdout
                and "faltó estado".encode() in result.stdout and b"context was skipped" in result.stdout
                and any(event.get("event") == "test_passed" for event in events), describe(result))
        result = run([*command, "--filter", "skip", "--fail-on-skip"], cwd=cwd, env=env)
        require(result.returncode == 1, describe(result))
        report = cwd / ("browser-skips.xml" if target else "native-skips.xml")
        junit = run([*command, "--junit", report, "--filter", "skip"], cwd=cwd, env=env)
        success(junit)
        xml = report.read_bytes()
        require(b"<skipped" in xml and b"no browser display" in xml, describe(junit))
        result = run([*command, "--filter", "exit without receipt"], cwd=cwd, env=env)
        require(result.returncode == 1 and b"test_failed" in result.stdout
                and b"test_skipped" not in result.stdout, describe(result))


def direct_cli_runs(carrot, profile, cwd, env):
    for relative in ("m09_stdlib/env_args.ct", "m09_stdlib/exit_code.ct", "m24_stdlib/io_stdout_write_bytes.ct"):
        case = parity_case(relative)
        result = run([carrot, "run", "--offline", *profile, *TARGET, case.target, "--", *case.args], cwd=cwd, env=env)
        compare(f"carrot run {relative}", result, case.expected)
    for relative, selection, count in UNIT_TESTS:
        path = ROOT / "tests" / relative
        tests_summary(carrot, path, selection, count, profile, (), cwd, env)
        tests_summary(carrot, path, selection, count, profile, TARGET, cwd, env)
    # Pure Carrot Debug GLB parsing needs more than 64 KiB even without a C library (#2332).
    # Run an existing uncompressed model and the real optional Draco core fallback, including
    # a second artifact with an explicit stack size so the test flag travels through linking.
    gltf = ROOT / "packages" / "gltf"
    tests_summary(carrot, gltf, "a rich GLB", 1, profile, TARGET, cwd, env)
    tests_summary(carrot, gltf, "Draco optional", 1, profile, TARGET + ("--wasm-stack-size", "2097152"), cwd, env)
    tests_summary(carrot, FIXTURES / "font_weights.ct", "browser system fonts", 1, profile, TARGET, cwd, env)
    runtime_skips(carrot, profile, cwd, env)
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


def bulk_interop(carrot, node, engine, browser, profile, cwd, env):
    folder = cwd / "bulk-page"
    folder.mkdir()
    source = FIXTURES / "bulk.ct"
    artifact = folder / "bulk.wasm"
    build(carrot, Case(source, source), profile, artifact, TARGET, cwd, env)
    shutil.copyfile(ROOT / "packages" / "javascript" / "browser" / "bulk.mjs", folder / "bulk-host.mjs")
    script = folder / "bulk_browser.mjs"
    shutil.copyfile(FIXTURES / script.name, script)
    expected = "4 MiB+ bounded multipart interoperability passed"
    program = f"import {{verify}} from {json.dumps(script.as_uri())}; console.log(await verify());"
    if node is not None:
        result = run([node, "--input-type=module", "-e", program], cwd=cwd, env=env)
        compare("multipart browser API under Node", result, (0, (expected + "\n").encode(), b""))
    in_browser(engine, browser, folder, script.name, expected, cwd, env)


C_ABI = FIXTURES / "c_abi"
# The output of the same C and Carrot sources built natively (x86-64, no floating-point contraction).
C_ABI_OUTPUT = b"""3 4.5 7
1.5 2.25 3.125
0 4999999999
-744934467 -56 18446744073709551010
2 4 6
42
3 2 1
42
3 6 9
320
41 42 2 0
102 67 0
"""
BODIES_OUTPUT = b"0.49629623 1.4962962 568\n"


def c_object(clang, source, output, cwd, env, *flags):
    success(run([clang, "--target=wasm32-unknown-unknown", "-ffreestanding", "-O2", *flags, "-c", source, "-o", output],
                cwd=cwd, env=env))


def c_libraries(carrot, node, clang, ar, engine, browser, profile, cwd, env):
    """Links freestanding C objects and an archive, and runs them under Node and in the browser (issue #2117)."""
    if node is not None:
        for size, flags in ((100000, ()), (1200000, ("--wasm-stack-size", "2097152"))):
            c_object(clang, C_ABI / "deep.c", cwd / "deep.o", cwd, env, f"-DFRAME_SIZE={size}")
            result = run([carrot, "run", "--offline", *profile, *TARGET, C_ABI / "deep.ct",
                          "--link-lib", "./deep.o", *flags], cwd=cwd, env=env)
            checksum = sum(i % 256 for i in range(size))
            compare(f"C stack frame of {size} bytes", result, (0, f"{checksum}\n".encode(), b""))
    for name in ("twice", "abi", "bodies", "solver", "unused"):
        c_object(clang, C_ABI / f"{name}.c", cwd / f"{name}.o", cwd, env)
    success(run([ar, "rc", "libbodies.a", "bodies.o", "solver.o", "unused.o"], cwd=cwd, env=env))
    page = cwd / "c-page"
    page.mkdir()
    bodies = page / "bodies.wasm"
    modules = []
    for source, artifact, link, expected in (
        (C_ABI / "scalar.ct", cwd / "scalar.wasm", ("--link-lib", "./twice.o"), b"42\n"),
        (C_ABI / "abi.ct", cwd / "abi.wasm", ("--link-lib", "./abi.o"), C_ABI_OUTPUT),
        # The manifest names the archive, and no member that this program does not reach is linked.
        (C_ABI / "package", bodies, (), BODIES_OUTPUT),
    ):
        success(run([carrot, "build", "--offline", *profile, *TARGET, source, "-o", artifact, *link], cwd=cwd, env=env))
        if node is not None:
            result = run([node, "--", artifact.with_suffix(".mjs"), artifact], cwd=cwd, env=env)
            compare(f"C library {source.name}", result, (0, expected, b""))
        modules.append(artifact)
    if node is not None:
        success(run([node, FIXTURES / "verify_modules.mjs", *modules], cwd=cwd, env=env))
        result = run([carrot, "test", "--offline", *profile, *TARGET, C_ABI / "package"], cwd=cwd, env=env)
        require(result.returncode == 0 and b"1 passed, 0 failed" in result.stdout, describe(result))
        success(run([carrot, "check", "--offline", *TARGET, C_ABI / "package"], cwd=cwd, env=env))
        # The object is an input of the build: a changed one is linked again.
        (cwd / "thrice.c").write_text("int twice(int x) { return x * 3; }\n", encoding="utf-8")
        c_object(clang, cwd / "thrice.c", cwd / "twice.o", cwd, env)
        result = run([carrot, "run", "--offline", *profile, *TARGET, C_ABI / "scalar.ct", "--link-lib", "./twice.o"],
                     cwd=cwd, env=env)
        compare("a changed C object", result, (0, b"63\n", b""))
    script = "c_abi_browser.mjs"
    shutil.copyfile(FIXTURES / script, page / script)
    in_browser(engine, browser, page, script, BODIES_OUTPUT.decode(), cwd, env)
    cpp_status_returns(carrot, node, clang, engine, browser, profile, cwd, env)


CPP_STATUS_OUTPUT = b"0 8 1\n1 123 2\n2 123 3\n"


def cpp_status_returns(carrot, node, clang, engine, browser, profile, cwd, env):
    """Exception-free C++ returns and ordinary scope cleanup through the C ABI (#2315)."""
    folder = cwd / "cpp-status-page"
    folder.mkdir()
    obj = cwd / "status.o"
    artifact = folder / "cpp-status.wasm"
    c_object(clang, C_ABI / "status.cc", obj, cwd, env,
             "-fno-exceptions", "-fno-rtti", "-fno-threadsafe-statics")
    success(run([carrot, "build", "--offline", *profile, *TARGET, C_ABI / "status.ct",
                 "--link-lib", "./status.o", "-o", artifact], cwd=cwd, env=env))
    if node is not None:
        compare("freestanding C++ status-return bridge", run([node, "--", artifact.with_suffix(".mjs"), artifact],
                cwd=cwd, env=env), (0, CPP_STATUS_OUTPUT, b""))
        success(run([node, FIXTURES / "verify_modules.mjs", artifact], cwd=cwd, env=env))
    script = "cpp_status_browser.mjs"
    shutil.copyfile(FIXTURES / script, folder / script)
    in_browser(engine, browser, folder, script, CPP_STATUS_OUTPUT.decode(), cwd, env)


def c_library_refusals(carrot, clang, ar, cwd, env):
    """Every C object the browser module cannot run is refused, and the message says what to change."""
    for target, size in ((TARGET, "0"), (TARGET, "65537"), (TARGET, "4294967296"), ((), "65536")):
        result = run([carrot, "build", *target, "--wasm-stack-size", size, C_ABI / "deep.ct"], cwd=cwd, env=env)
        require(result.returncode != 0 and b"--wasm-stack-size" in result.stderr, describe(result))
    for target, size in ((TARGET, "0"), (TARGET, "65537"), (TARGET, "4294967296"), ((), "65536")):
        result = run([carrot, "test", *target, "--wasm-stack-size", size, ROOT / "packages" / "gltf"], cwd=cwd, env=env)
        require(result.returncode != 0 and b"--wasm-stack-size" in result.stderr, describe(result))
    scalar = C_ABI / "scalar.ct"
    twice = "int twice(int x) { return x * 2; }\n"
    for name, language, flags, code, diagnostics in (
        ("unresolved", "c", (), "float sinf(float); int twice(int x) { return (int)sinf(x); }",
         ("needs `sinf`", "no linked file defines it")),
        ("wasi", "c", (), '__attribute__((import_module("wasi_snapshot_preview1"), import_name("random_get")))\n'
                          "int host(int); int twice(int x) { return host(x); }",
         ("imports `wasi_snapshot_preview1.random_get`", "browser module imports only")),
        ("wide", "c", (), "long long twice(long long x) { return x * 2; }",
         ("`twice` has the WebAssembly type (i64) -> (i64)", "uses it as (i32) -> (i32)")),
        ("threads", "c", ("-pthread", "-matomics", "-mbulk-memory"),
         "_Thread_local int last; int twice(int x) { last += x; return last; }", ("needs threads or shared memory",)),
        ("exceptions", "c++", ("-fwasm-exceptions",),
         'extern "C" int twice(int x) { if (x < 0) throw x; return x * 2; }', ("exceptions", "-fno-exceptions")),
        ("caught-exceptions", "c++", ("-fwasm-exceptions", "-fexceptions"),
         'extern "C" int twice(int x) { try { if (x == 0) throw 42; return x; } catch (int found) { return found; } }',
         ("exceptions", "-fno-exceptions")),
        ("constructors", "c", (), "volatile int start; __attribute__((constructor)) void set(void) { start = start + 1; }\n" + twice,
         ("has static constructors",)),
        ("allocator", "c", (), "void *malloc(unsigned long n) { return 0; }\n" + twice,
         ("`malloc` is defined by", "the Carrot program", "keep one")),
        ("bitcode", "c", ("-flto",), twice, ("LLVM bitcode", "-flto")),
        ("other", "c", (), "int thrice(int x) { return x * 3; }",
         ("E0314", "no linked WebAssembly object or archive defines the C function `twice`", "scalar.ct:2:6")),
    ):
        source = cwd / f"refused_{name}.{'c' if language == 'c' else 'cc'}"
        source.write_text(code + "\n", encoding="utf-8")
        c_object(clang, source, cwd / f"refused_{name}.o", cwd, env, *flags)
        output = cwd / f"refused_{name}.wasm"
        result = run([carrot, "build", "--offline", *TARGET, scalar, "--link-lib", f"./refused_{name}.o", "-o", output],
                     cwd=cwd, env=env)
        text = b" ".join(result.stderr.split()).decode()
        # An error of the program or of a file itself is status 1; a failed link is 2, as for a native program.
        status = 1 if name in ("bitcode", "other") else 2
        require(result.returncode == status and all(part in text for part in diagnostics) and not output.exists(),
                f"{name}: {describe(result)}")
    (cwd / "native.o").write_bytes(b"\x7fELF\x02\x01\x01" + bytes(57))
    linked = cwd / "linked.wasm"
    build(carrot, parity_case("m01_hello/hello.ct"), (), linked, TARGET, cwd, env)
    success(run([ar, "rc", "native.a", "native.o"], cwd=cwd, env=env))
    for path, diagnostics in (("./native.o", ("E0314", "a native ELF object", "--target=wasm32-unknown-unknown")),
                              ("./native.a", ("member `native.o`", "a native ELF object")),
                              ("./linked.wasm", ("a linked WebAssembly module",)),
                              ("./absent.o", ("cannot link `./absent.o`",))):
        result = run([carrot, "build", "--offline", *TARGET, scalar, "--link-lib", path, "-o", cwd / "refused.wasm"],
                     cwd=cwd, env=env)
        text = b" ".join(result.stderr.split()).decode()
        require(result.returncode == 1 and all(part in text for part in diagnostics), f"{path}: {describe(result)}")
    # A native library named in the manifest is still refused where it is declared.
    package = cwd / "named-library"
    shutil.copytree(C_ABI / "package", package)
    manifest = package / "carrot.toml"
    manifest.write_text(manifest.read_text(encoding="utf-8").replace("./libbodies.a", "z"), encoding="utf-8")
    result = run([carrot, "check", "--offline", *TARGET, package], cwd=cwd, env=env)
    require(result.returncode == 1 and b"E0314" in result.stderr and b"cannot link native libraries" in result.stderr,
            describe(result))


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
    parser.add_argument("--clang", default=os.environ.get("CARROT_CC_WASM32_WASI", "clang"),
                        help="A clang with the wasm32 target, for the C library fixtures")
    parser.add_argument("--ar", default=os.environ.get("CARROT_AR", "llvm-ar"))
    parser.add_argument("--c-only", action="store_true", help="Run only the C library fixtures")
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
            if args.c_only:
                c_libraries(carrot, node, executable(args.clang), executable(args.ar), engine, browser, profile, work, env)
                print(f"{label}: C objects and an archive passed in Node and {engine}", flush=True)
                continue
            if node is not None:
                program_matrix(carrot, node, profile, work, env)
                direct_cli_runs(carrot, profile, work, env)
                failure_paths(carrot, node, profile, work, env)
            browser_hello(carrot, engine, browser, profile, work, env)
            typed_interop(carrot, node, engine, browser, profile, work, env)
            bulk_interop(carrot, node, engine, browser, profile, work, env)
            c_libraries(carrot, node, executable(args.clang), executable(args.ar), engine, browser, profile, work, env)
            if args.browser_only:
                print(f"{label}: {engine} hello and typed Promise/DOM interop passed", flush=True)
                continue
            print(f"{label}: {len(PROGRAMS)} native/Node pairs, numeric/clock/entropy, target facts, module validation and failure reporting, "
                  f"{len(UNIT_TESTS)} unit selections and allocator leak, CLI run, {engine}, typed Promise/DOM interop")
        if args.browser_only:
            return 0
        c_library_refusals(carrot, executable(args.clang), executable(args.ar), cwd, env)
        if args.c_only:
            print("C library refusals checked")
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
