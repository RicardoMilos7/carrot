#!/usr/bin/env python3
"""Exercise PyPI wheels through the Carrot CLI without network or pip."""
import argparse
import base64
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import zipfile


REPO = Path(__file__).resolve().parents[1]
PACKAGE = """[package]
name = "pypi_fixture_app"
version = "0.1.0"
edition = "2027"
"""

MAIN = """use python.PythonError
use fixture

fn main(): Result<()> {
    let count = fixture.exact(9007199254740993)?
    assert_eq(count, 9007199254740994)
    assert_eq(fixture.exact(value: -5, bump: 0)?, -5)
    assert_eq(fixture.greet("café 🌱".to_string())?, "dependency:café 🌱".to_string())
    assert_eq(fixture.reverse(List<u8>.from([0 as u8, 255, 4]))?, List<u8>.from([4 as u8, 255, 0]))
    assert_eq(fixture.optional(Option.None)?, Option.None)
    assert_eq(fixture.optional(Option.Some(7))?, Option.Some(7))
    let err = fixture.wrong().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(err, PythonError.Raised)
    assert_eq(fixture.async_identity(-600)?, -600)
    fixture.nothing()?
    println("typed Python wheel fixture passed")
    Result.Ok(())
}
"""


def hash_hex(data):
    return hashlib.sha256(data).hexdigest()


def make_wheel(mirror, package, version, files, *, requires=(), forge_record=False, wheel_filename=None):
    stem = package.replace("-", "_")
    dist = f"{stem}-{version}.dist-info"
    files = {path: value.encode("utf-8") for path, value in files.items()}
    files[f"{dist}/METADATA"] = "".join([
        "Metadata-Version: 2.4\n", f"Name: {package}\n", f"Version: {version}\n",
        *(f"Requires-Dist: {line}\n" for line in requires), "\n",
    ]).encode()
    files[f"{dist}/WHEEL"] = b"Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
    buf = io.StringIO(newline="")
    writer = csv.writer(buf, lineterminator="\n")
    for path, data in files.items():
        hashed = hashlib.sha256(b"not the recorded file" if forge_record and path.endswith(".py") else data)
        sha = "sha256=" + base64.urlsafe_b64encode(hashed.digest()).decode().rstrip("=")
        writer.writerow((path, sha, len(data)))
    writer.writerow((f"{dist}/RECORD", "", ""))
    files[f"{dist}/RECORD"] = buf.getvalue().encode()
    filename = wheel_filename or f"{stem}-{version}-py3-none-any.whl"
    archive = mirror / filename
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as wheel:
        for path, data in files.items():
            entry = zipfile.ZipInfo(path, (2020, 1, 1, 0, 0, 0))
            wheel.writestr(entry, data, compress_type=zipfile.ZIP_DEFLATED)
    index = mirror / package / "index.json"
    index.parent.mkdir(exist_ok=True)
    parsed = json.loads(index.read_text()) if index.exists() else {"meta": {"api-version": "1.0"}, "files": []}
    digest = hash_hex(archive.read_bytes())
    parsed["files"].append({"filename": filename, "url": filename, "hashes": {"sha256": digest}, "yanked": False})
    index.write_text(json.dumps(parsed), encoding="utf-8")
    return digest


def run(carrot, project, operation, env, *args, failure=None):
    completed = subprocess.run([carrot, operation, ".", *args], cwd=project, env=env, text=True,
                               stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180)
    if failure is None:
        assert completed.returncode == 0, completed.stdout
    else:
        assert completed.returncode != 0 and failure in completed.stdout, completed.stdout
    return completed.stdout


def project_init(project, python, version="1.0", package="carrot-fixture"):
    project.mkdir()
    (project / "src").mkdir()
    (project / "src/main.ct").write_text(MAIN, encoding="utf-8")
    text = PACKAGE + (f'\n[foreign.pypi]\nfixture = {{ package = "{package}", module = "carrot_fixture", '
                      f'version = "{version}", python = "{python}", index = "./mirror" }}\n')
    (project / "carrot.toml").write_text(text, encoding="utf-8")


def verify(carrot, root):
    cp = ".".join(map(str, sys.version_info[:3]))
    assert sys.implementation.name == "cpython" and sys.version_info >= (3, 9)
    project = root / "valid"
    project_init(project, cp)
    mirror = project / "mirror"
    mirror.mkdir()
    marker = root / "executed.txt"
    pth_marker = root / "pth_ran"
    env = dict(os.environ, CARROT_PYTHON=sys.executable, CARROT_PACKAGES=str(REPO / "packages"), CARROT_JOBS="2")
    make_wheel(mirror, "carrot-helper", "1.1", {"carrot_helper.py": 'PREFIX = "dependency:"\n'})
    make_wheel(mirror, "carrot-helper", "2.0", {"carrot_helper.py": 'raise RuntimeError("unselected wheel")\n'})
    same = f"""from __future__ import annotations
from pathlib import Path
from carrot_helper import PREFIX

Path({str(marker)!r}).write_text("runtime only", encoding="utf-8")

def exact(value: int, bump: int = 1) -> int:
    \"\"\"Add two signed i64 values without rounding.\"\"\"
    return value + bump

def greet(name: str) -> str:
    return PREFIX + name

def optional(value: int | None) -> int | None:
    return value

def reverse(value: bytes) -> bytes:
    return value[::-1]

def wrong() -> int:
    return "not an integer"

async def async_identity(value: int) -> int:
    return value

def nothing() -> None:
    return None
"""
    digest = make_wheel(mirror, "carrot-fixture", "1.0", {
        "carrot_fixture/__init__.py": same,
        "carrot_fixture/py.typed": "",
        "unexpected.pth": f"import pathlib; pathlib.Path({str(pth_marker)!r}).touch()\n",
    }, requires=("carrot-helper>=1.1,<2", "never-an-index; python_version < '3.0'"))
    lock = project / "carrot.foreign.lock"
    run(carrot, project, "fetch", env, "--locked", "--offline", failure="not pinned")
    assert not lock.exists()
    run(carrot, project, "fetch", env, "--offline")
    pinned = lock.read_bytes()
    assert all(term in pinned for term in (b"1.1", digest.encode()))
    assert b"never-an-index" not in pinned and not marker.exists() and not pth_marker.exists()
    shutil.rmtree(mirror)
    run(carrot, project, "check", env, "--offline", "--locked")
    assert not marker.exists() and not pth_marker.exists()
    assert lock.read_bytes() == pinned
    entries = json.loads(next((project / "target").glob("carrot/foreign/v1/*/index.json")).read_text())
    origins = entries["modules"][0]["origins"]
    assert any(o["item"] == "exact" and o["line"] == 7 and o["column"] == 5 for o in origins), origins
    assert "typed Python wheel fixture passed" in run(carrot, project, "run", env, "--offline", "--locked")
    assert marker.read_text(encoding="utf-8") == "runtime only" and not pth_marker.exists()

    artifact = project / "target/carrot/foreign/v1/artifacts/pypi" / digest
    artifact.write_bytes(artifact.read_bytes() + b"oops")
    run(carrot, project, "check", env, "--offline", "--locked", failure="SHA-256 mismatch")
    assert lock.read_bytes() == pinned

    invalid = root / "invalid-record"
    project_init(invalid, cp)
    mirror = invalid / "mirror"
    mirror.mkdir()
    make_wheel(mirror, "carrot-fixture", "1.0", {"carrot_fixture.py": "def greet(name): return name"}, forge_record=True)
    run(carrot, invalid, "fetch", env, "--offline", failure="RECORD")
    assert not (invalid / "carrot.foreign.lock").exists()

    escape = root / "invalid-path"
    project_init(escape, cp)
    mirror = escape / "mirror"
    mirror.mkdir()
    make_wheel(mirror, "carrot-fixture", "1.0", {"../escape.py": "unexpected"})
    run(carrot, escape, "fetch", env, "--offline", failure="unsafe")
    assert not (escape / "escape.py").exists()

    print("PASS PyPI typed/async calls, integer precision, safe imports, target markers, locked replay, integrity and record/layout rejection")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    args = parser.parse_args()
    carrot = shutil.which(args.carrot)
    if not carrot:
        parser.error("could not find Carrot compiler")
    with tempfile.TemporaryDirectory(prefix="carrot-pypi-flow-") as work:
        verify(os.path.abspath(carrot), Path(work).resolve())


if __name__ == "__main__":
    main()
