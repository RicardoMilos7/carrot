#!/usr/bin/env python3
"""Offline provider/status/staged mock smoke, never a real accessibility client.

Foreign targets use non-executable header fixtures only. Linux compiles a local
pinned-symbol mock, runs the gated Carrot bridge provider tests, then runs a
real pure-Carrot program from a staged bundle against that mock. No upstream
provider, GUI or screen reader is used.
"""
from pathlib import Path
import hashlib
import json
import os
import platform
import shlex
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ROOT / "packages/radish/tools"
sys.path.insert(0, str(TOOLS))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import accesskit_provider as provider  # noqa: E402
import stage  # noqa: E402
import radish_accesskit_mock as mock  # noqa: E402

subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", str(TOOLS), "-p", "test_accesskit_provider.py"], check=True)
if not sys.platform.startswith("linux"):
    print("Provider integrity fixtures passed; Linux mock loader and staged smoke not run on this OS")
    raise SystemExit(0)
arch = {"x86_64": "x86_64", "amd64": "x86_64", "aarch64": "aarch64", "arm64": "aarch64"}.get(platform.machine().lower())
if arch is None:
    print("Provider integrity fixtures passed; no mock provider for this Linux architecture")
    raise SystemExit(0)

cc = shlex.split(os.environ.get("CC", "cc"))
flags = ["-std=c11", "-O2", "-Wall", "-Wextra", "-Werror"]
compiler = Path(os.environ.get("CARROT", ROOT / "target" / "ci" / "carrot"))
if not compiler.is_file():
    raise SystemExit(f"missing compiler: {compiler}")

with tempfile.TemporaryDirectory(prefix="carrot-accesskit-provider-") as temporary:
    root = Path(temporary)
    mock_source = root / "mock_provider.c"
    mock.write_source(mock_source)
    mock_library = root / "controlled-mock.so"
    incomplete = root / "missing-symbol.so"
    (root / "incomplete.c").write_text("int not_an_accesskit_provider(void) { return 0; }\n")
    subprocess.run(
        cc + flags + ["-DCARROT_TEST_ACCESSKIT_PROVIDER", "-fPIC", "-shared", str(mock_source),
                      "-I", str(ROOT / "packages/radish/native"), "-o", str(mock_library), "-lm"],
        check=True,
    )
    subprocess.run(cc + flags + ["-fPIC", "-shared", str(root / "incomplete.c"), "-o", str(incomplete)], check=True)

    base_env = {**os.environ, "CARROT_PACKAGES": str(ROOT / "packages")}

    def run_bridge_test(filter_text, extra):
        env = {**base_env, **extra}
        subprocess.run(
            [str(compiler), "test", "packages/radish", filter_text],
            cwd=ROOT, env=env, check=True,
        )

    run_bridge_test("access provider info reports discovery", {})
    for value, expected in (("relative.so", "2"), (str(root / "absent.so"), "3"),
                            (str(incomplete), "4"), (str(mock_library), "1")):
        run_bridge_test("access provider controlled", {
            "CARROT_ACCESSKIT_LIBRARY": value,
            "CARROT_RADISH_ACCESSKIT_EXPECT": expected,
        })
    run_bridge_test("access provider controlled", {
        "CARROT_ACCESSKIT_LIBRARY": str(root / "absent.so"),
        "CARROT_RADISH_ACCESSKIT_EXPECT": "3",
        "CARROT_RADISH_ACCESSKIT_RETRY": str(mock_library),
    })

    # The mock is local audited test source, not a purported official binary.
    # Its digest is generated only for fixture consistency, not origin evidence.
    manifest = root / "provider-input.json"
    manifest.write_text(json.dumps({
        "format": 1, "provider": "accesskit-c", "version": provider.VERSION,
        "source_commit": provider.SOURCE, "target": "linux-" + arch,
        "library": {"file": mock_library.name, "sha256": hashlib.sha256(mock_library.read_bytes()).hexdigest()},
        "license": {"file": str(ROOT / "packages/radish/native/LICENSE.accesskit"), "sha256": provider.LICENSE_SHA256},
    }))
    supplied = root / "provisioned"
    provider.provision(manifest, supplied)

    source = root / "access_probe.ct"
    source.write_text('''use std.cstring.CString
use radish.{AccessProviderState, probe_accesskit_provider}

c {
    priv fn carrot_ui_native_access_open(backend: i32, first: u64, second: u64, title: CPtr<CChar>): u64
    priv fn carrot_ui_native_access_close(token: u64)
    priv fn carrot_ui_native_access_status(token: u64): i32
}

fn main() {
    let info = probe_accesskit_provider()
    if info.state != AccessProviderState.Available {
        panic("staged provider unavailable: {info.detail}")
    }
    if !info.detail.contains("symbol set loaded") {
        panic("staged provider detail missing pinned symbol set: {info.detail}")
    }
    let title = CString.from("Owned window")
    let token = unsafe { carrot_ui_native_access_open(4, 1, 2, title.as_ptr()) }
    if token == 0 || unsafe { carrot_ui_native_access_status(token) } != 1 {
        panic("staged provider could not create and retire the bridge lease")
    }
    unsafe { carrot_ui_native_access_close(token) }
}
''', encoding="utf-8")
    bridge = root / "bridge"
    build_env = {**os.environ, "CARROT_PACKAGES": str(ROOT / "packages")}
    subprocess.run([str(compiler), "build", str(source), "-o", str(bridge)], cwd=ROOT, env=build_env, check=True)

    # `link_accesskit` takes the archive into the executable (issue #2100). The probe above calls no `link_accesskit`,
    # and linking it without a library shows that such a program needs none.
    mock_object, archive = root / "mock_provider.o", root / "libaccesskit.a"
    subprocess.run(
        cc + flags + ["-DCARROT_TEST_ACCESSKIT_PROVIDER", "-c", str(mock_source),
                      "-I", str(ROOT / "packages/radish/native"), "-o", str(mock_object)],
        check=True,
    )
    subprocess.run(["ar", "rcs", str(archive), str(mock_object)], check=True)
    linked_source = root / "linked_probe.ct"
    linked_source.write_text(
        source.read_text(encoding="utf-8")
        .replace("use radish.{AccessProviderState,", "use radish.{AccessProviderState, link_accesskit,")
        .replace("fn main() {\n", "fn main() {\n    link_accesskit<24>()\n")
        .replace('"symbol set loaded"', '"linked into this program"'),
        encoding="utf-8",
    )
    linked = root / "linked"
    subprocess.run(
        [str(compiler), "build", str(linked_source), "-o", str(linked), "--link-lib", str(archive), "--link-lib", "m"],
        cwd=ROOT, env=build_env, check=True,
    )
    # A library the loader could find is not looked for: the override names a missing file.
    subprocess.run([str(linked)], cwd=root,
                   env={**os.environ, "CARROT_ACCESSKIT_LIBRARY": str(root / "absent.so")}, check=True)
    print("Linked mock provider: Carrot probe and native bridge lease smoke passed")

    application = root / "app.json"
    application.write_text(json.dumps({
        "name": "AccessFixture", "identifier": "org.example.accessfixture", "version": "0.1.0",
        "target": "linux-" + arch, "executable": bridge.name,
        "providers": {"accesskit": provider.stage_entry(supplied)},
    }))
    bundle = root / "bundle with spaces"
    staged = stage.stage(application, bundle)
    stage.verify(bundle)
    # The standard launcher selects the bundle provider, not the developer env.
    env = {**os.environ, "CARROT_ACCESSKIT_LIBRARY": str(root / "wrong.so")}
    subprocess.run([str(bundle / staged["entrypoint"])], cwd=root, env=env, check=True)
    print("Staged mock provider loaded from bundle: Carrot probe and native bridge lease smoke passed")
print("AccessKit integrity/discovery/staging checks passed; no real provider or screen-reader verification")
