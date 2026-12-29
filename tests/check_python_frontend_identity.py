"""Regression #2245: importing a verified SDK frontend must not change its package."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parents[1]
compiler = os.environ.get("CARROT_FOREIGN_TEST_COMPILER") or os.environ.get("CARROT_BIN", "carrot")
with tempfile.TemporaryDirectory() as work:
    work = Path(work)
    packages = work / "packages"
    for package in ("python", "json", "subprocess", "tempfile", "linux", "macos", "windows"):
        shutil.copytree(root / "packages" / package, packages / package,
                        ignore=shutil.ignore_patterns("target"))
    app = work / "app"
    (app / "src").mkdir(parents=True)
    (app / "carrot.toml").write_text('[package]\nname="probe"\nversion="0.1.0"\n')
    (app / "src/main.ct").write_text('use python\nfn main() { }\n')
    env = dict(os.environ, CARROT_PACKAGES=str(packages), CARROT_HOME=str(work / "home"))
    command = [compiler, "build", "--offline", str(app), "-o", str(work / "probe")]
    subprocess.run(command, env=env, check=True)
    command.insert(2, "--locked")
    subprocess.run(command, env=env, check=True)
    runtime = packages / "python/runtime"
    before = sorted(path.name for path in runtime.iterdir())
    # -I ignores PYTHONDONTWRITEBYTECODE, inherited PYTHONPATH and user site.
    subprocess.run([sys.executable, "-I", "-c",
        "import sys; assert not sys.dont_write_bytecode; sys.path.insert(0,sys.argv[1]); "
        "from carrot_exports import load; assert callable(load)", str(runtime)], check=True)
    assert sorted(path.name for path in runtime.iterdir()) == before
    subprocess.run(command, env=env, check=True)
    source = runtime / "carrot_exports.py"
    original = source.read_bytes()
    source.write_bytes(original + b"\n# real source edit\n")
    stale = subprocess.run(command, env=env, capture_output=True)
    assert stale.returncode != 0 and b"checksum" in stale.stderr, stale.stderr
    source.write_bytes(original)
    subprocess.run(command, env=env, check=True)
print("Python SDK import preserved locked identity; a source edit was still rejected.")
