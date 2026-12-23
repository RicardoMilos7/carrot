#!/usr/bin/env python3
"""Validate actual Wasm library archives in both lowering modes, not a successful inline fallback."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
EXPECTED = b"drop direct\ndrop closure\ndrop any\naggregate value ABI passed\n"


def run(cmd, **kwargs):
    p = subprocess.run(cmd, capture_output=True, timeout=360, **kwargs)
    if p.returncode:
        raise RuntimeError(f"{cmd}: {p.returncode}\n{p.stdout.decode(errors='replace')}\n{p.stderr.decode(errors='replace')}")
    return p


def write_fixture(root):
    """Use a real ownership/ABI executable and an uneven, multi-member source dependency."""
    for name in ("app", "kernels"):
        pkg = root / name
        (pkg / "src").mkdir(parents=True)
        manifest = f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2027"\n'
        if name == "app":
            manifest += '[dependencies]\nkernels={path="../kernels"}\n'
        (pkg / "carrot.toml").write_text(manifest, encoding="utf-8")
    kernels = []
    for i in range(80):
        body = [f"fn k{i}(x: i32): i32 {{", "    let mut a = x"]
        for j in range(32):
            body.append(f"    a = a ^ {i + j}")
        kernels.append("\n".join([*body, "    a", "}", ""]))
    (root / "kernels/src/lib.ct").write_text("\n".join(kernels), encoding="utf-8")
    app = (ROOT / "tests/wasm_browser_compiler/aggregate_abi.ct").read_text(encoding="utf-8")
    return (root / "app/src/main.ct", "use kernels.k0\n" + app.replace("fn main() {", "fn main() {\n    assert_eq(k0(41), 41)"))


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--carrot", required=True, type=Path)
    ap.add_argument("--profile", choices=("dev", "release"), action="append")
    ap.add_argument("--target", choices=("wasm32-browser", "wasm32-wasi"), default="wasm32-browser")
    ap.add_argument("--wasmtime", default=os.environ.get("CARROT_WASI_RUNNER", "wasmtime"))
    ap.add_argument("--node", default="node")
    ap.add_argument("--ar", default=os.environ.get("CARROT_AR", "llvm-ar"))
    a = ap.parse_args()
    carrot = a.carrot.resolve(strict=True)
    ar = shutil.which(a.ar) or a.ar
    node = shutil.which(a.node) or a.node
    wasmtime = shutil.which(a.wasmtime) or a.wasmtime
    with tempfile.TemporaryDirectory(prefix="carrot-portable-archives-") as temp:
        root = Path(temp)
        source, fixture = write_fixture(root)
        for profile in a.profile or ("dev", "release"):
            for direct in (False, True):
                d = root / (profile + ("-direct" if direct else "-legacy"))
                d.mkdir()
                env = dict(os.environ, CARROT_HOME=str(d / "home"), XDG_CACHE_HOME=str(d / "xdg-cache"), CARROT_TARGET_DIR=str(d / "target"),
                           CARROT_PACKAGES=str(ROOT / "packages"), CARROT_AR=os.fspath(ar),
                           CARROT_EXPERIMENTAL_DIRECT_ARCHIVES=str(int(direct)), NO_COLOR="1")
                for name in ("CARROT_NO_LIBRARY_CODE", "CARROT_MAKE_BUNDLE", "CARROT_NO_STD_CACHE", "CARROT_STD_CACHE_DIR", "CARROT_CODEGEN_UNITS", "CARROT_WHOLE_MODULE"):
                    env.pop(name, None)
                artifact = d / "example.wasm"
                archives = []
                for cold in (True, False):
                    # Relink from cached library code, not the pre-frontend executable cache.
                    source.write_text(fixture + ("\n// body edit\n" if not cold else ""), encoding="utf-8")
                    log = run([carrot, "build", "--backend", "llvm", "--offline", "--profile", profile,
                               "-j1", "-v", "--target", a.target, root / "app", "-o", artifact],
                              cwd=root, env=env).stderr.decode()
                    if "not kept" in log or "the executable is up to date" in log:
                        raise AssertionError(log)
                    cache = d / "home/cache/std/libraries"
                    files = sorted(cache.glob("*.a"))
                    if len(files) != 2 or not all(any(p.name.startswith(name + "-") for p in files) for name in ("std", "kernels")):
                        raise AssertionError(f"missing actual archives: {files}\n{log}")
                    if cold:
                        if ("direct archive `kernels`" in log) != direct:
                            raise AssertionError(log)
                        for path in files:
                            members = run([ar, "t", path]).stdout.decode().splitlines()
                            if not members or not all(run([ar, "p", path, name]).stdout.startswith(b"\x00asm") for name in members):
                                raise AssertionError(f"non-Wasm member in {path}")
                        archives = [(p, p.stat().st_mtime_ns) for p in files]
                    elif archives != [(p, p.stat().st_mtime_ns) for p in files] or any(f"phase library code `{name}`:" in log for name in ("std", "kernels")):
                        raise AssertionError(f"warm archives were not reused\n{log}")
                    argv = [node, artifact.with_suffix(".mjs"), artifact] if a.target == "wasm32-browser" else [wasmtime, "run", artifact]
                    result = run(argv, cwd=root, env=env)
                    if (result.stdout, result.stderr) != (EXPECTED, b""):
                        raise AssertionError((result.stdout, result.stderr))
                print(f"{profile} {'direct' if direct else 'legacy'}: cold and warm archives, object format, {a.target} ownership/ABI passed", flush=True)


if __name__ == "__main__":
    main()
