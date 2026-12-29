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

from foreign.lsp_probe import verify_callable


REPO = Path(__file__).resolve().parents[1]
PACKAGE = """[package]
name = "pypi_fixture_app"
version = "0.1.0"
"""

MAIN = """use python.{Module, PythonError}
use std.env
use std.time.Duration
use fixture

fn main(): Result<()> {
    if env.get("CARROT_PYPI_TEST_TIMEOUT").is_some() {
        let failure = fixture.slow_once().unwrap_err().downcast<PythonError>().unwrap()
        assert_eq(failure, PythonError.TimedOut)
        println("configured one-shot timeout passed")
        return Result.Ok(())
    }
    assert_eq(Module.distribution_timeout()?.as_millis(), 45000)
    let count = fixture.exact(9007199254740993)?
    assert_eq(count, 9007199254740994)
    assert_eq(fixture.exact(value: -5, bump: 0)?, -5)
    assert_eq(fixture.greet("café 🌱".to_string())?, "dependency:café 🌱".to_string())
    assert_eq(fixture.reverse(List<u8>.from([0 as u8, 255, 4]))?, List<u8>.from([4 as u8, 255, 0]))
    assert_eq(fixture.optional(Option.None)?, Option.None)
    assert_eq(fixture.optional(Option.Some(7))?, Option.Some(7))
    let err = fixture.wrong().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(err, PythonError.ResultType)
    let raised = fixture.raises().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(raised, PythonError.Raised)
    assert_eq(fixture.async_identity(-600)?, -600)
    let point = fixture.Point { x: 41, y: -2 }
    let shifted = fixture.move_point(point)?
    assert_eq(shifted.x, 42)
    assert_eq(shifted.y, -2)
    let named = fixture.name_point(fixture.Names { labels: List<String>.from(["sakura 🌸".to_string()]) }, shifted)?
    assert_eq(named.label, "sakura 🌸".to_string())
    assert_eq(named.position.x, 42)
    match fixture.flip(fixture.PyUnionIntOrString.Int(9007199254740993))? {
        Option.Some(fixture.PyUnionIntOrString.String(text)) => assert_eq(text, "9007199254740993".to_string()),
        _ => panic("wrong union alternative"),
    }
    match fixture.flip(fixture.PyUnionIntOrString.String("🚲".to_string()))? {
        Option.Some(fixture.PyUnionIntOrString.Int(size)) => assert_eq(size, 1),
        _ => panic("wrong Unicode union alternative"),
    }
    assert_eq(fixture.choose_by_int(8)?, 10)
    assert_eq(fixture.choose_by_string("abc".to_string())?, "abc!".to_string())
    let (tuple_id, label, active) = fixture.swap_tuple((9007199254740993, "🦦".to_string()))?
    assert_eq(tuple_id, 9007199254740993)
    assert_eq(label, "🦦".to_string())
    assert(active)
    assert_eq(fixture.reverse_tuple(List<i64>.from([1, 2, 3]))?, List<i64>.from([3, 2, 1]))
    assert_eq(fixture.lower_set(List<String>.from(["Z".to_string(), "A".to_string()]))?,
        List<String>.from(["a".to_string(), "z".to_string()]))
    let duplicated = fixture.lower_set(List<String>.from(["Z".to_string(), "Z".to_string()])).unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(duplicated, PythonError.InvalidArguments)
    assert_eq(fixture.frozen_numbers(List<i64>.from([4, 2]))?, List<i64>.from([2, 4]))
    assert_eq(fixture.get_exact_limit()?, 9007199254740993)
    fixture.nothing()?
    let mut counter = fixture.Counter.open(5)?
    assert_eq(counter.increment()?, 6)
    counter.set_value(120)?
    assert_eq(counter.get_value()?, 120)
    assert_eq(counter.get_revision()?, 2)
    let mut isolated = fixture.Counter.open(700)?
    assert_eq(isolated.get_value()?, 700)
    assert_eq(counter.get_value()?, 120)
    assert(!counter.in_context()?)
    isolated.close()?
    counter.close()?
    counter.close()?
    let stale = counter.get_value().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(stale, PythonError.ClosedSession)
    let mut scope = fixture.Counter.enter(3)?
    assert(scope.in_context()?)
    scope.close()?
    let unexpected = fixture.UnexpectedContext.enter().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(unexpected, PythonError.ResultType)
    let mut late = fixture.Counter.open(1)?
    late.set_timeout(Duration.from_millis(50))
    let timed = late.slow().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(timed, PythonError.TimedOut)
    let expired = late.get_value().unwrap_err().downcast<PythonError>().unwrap()
    assert_eq(expired, PythonError.ClosedSession)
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


def project_init(project, python, version="1.0", package="carrot-fixture", stub=None):
    project.mkdir()
    (project / "src").mkdir()
    (project / "src/main.ct").write_text(MAIN, encoding="utf-8")
    options = '' if stub is None else f', stubs = "{stub}", exclusions = ["dist-to-exclude"]'
    text = PACKAGE + (f'\n[foreign.pypi]\nfixture = {{ package = "{package}", module = "carrot_fixture", '
                      f'version = "{version}", python = "{python}", index = "./mirror"{options} }}\n')
    (project / "carrot.toml").write_text(text, encoding="utf-8")


def verify(carrot, root):
    cp = ".".join(map(str, sys.version_info[:3]))
    assert sys.implementation.name == "cpython" and sys.version_info >= (3, 9)
    project = root / "valid"
    if os.name == "nt":
        # Exercise the native Win32 limit regardless of the runner's temp root.
        padding = max(0, 100 - len(os.fspath(project)))
        project = root / ("valid" + "p" * padding)
    project_init(project, cp, stub="types-carrot-fixture==2.0")
    mirror = project / "mirror"
    mirror.mkdir()
    marker = root / "executed.txt"
    pth_marker = root / "pth_ran"
    # This fixture repeatedly launches fresh interpreters and imports a deep,
    # newly staged Windows wheel tree. A cold hosted runner can spend over 10s
    # on the very first worker startup. Keep a bounded, explicit integration
    # budget; separately prove the actual one-shot and live-session deadlines.
    env = dict(os.environ, CARROT_PYTHON=sys.executable, CARROT_PACKAGES=str(REPO / "packages"),
               CARROT_JOBS=os.environ.get("CARROT_JOBS", "1"), CARROT_PYTHON_TIMEOUT_MS="45000")
    env.pop("CARROT_PYPI_TEST_TIMEOUT", None)
    make_wheel(mirror, "carrot-helper", "1.1", {"carrot_helper.py": 'PREFIX = "dependency:"\n'})
    make_wheel(mirror, "carrot-helper", "2.0", {"carrot_helper.py": 'raise RuntimeError("unselected wheel")\n'})
    same = f"""from __future__ import annotations
from pathlib import Path
from carrot_helper import PREFIX
from dataclasses import dataclass
from typing import Final, NamedTuple, TypedDict, overload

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

def raises() -> int:
    raise RuntimeError("application error")

async def async_identity(value: int) -> int:
    return value

def flip(value: int | str) -> int | str | None:
    if isinstance(value, int):
        return str(value)
    return len(value)

@overload
def choose(value: int) -> int: ...
@overload
def choose(value: str) -> str: ...
def choose(value):
    return value + (2 if isinstance(value, int) else "!")

EXACT_LIMIT: Final[int] = 9007199254740993

def swap_tuple(value: tuple[int, str]) -> tuple[int, str, bool]:
    assert type(value) is tuple
    return (*value, True)

def reverse_tuple(value: tuple[int, ...]) -> tuple[int, ...]:
    assert type(value) is tuple
    return value[::-1]

def lower_set(value: set[str]) -> set[str]:
    assert type(value) is set
    return {{element.lower() for element in value}}

def frozen_numbers(value: frozenset[int]) -> frozenset[int]:
    assert type(value) is frozenset
    return value

def nothing() -> None:
    return None

def slow_once() -> int:
    import time
    time.sleep(2)
    return 17

@dataclass(frozen=True)
class Point:
    x: int
    y: int

class Names(TypedDict):
    labels: list[str]

class LabeledPoint(NamedTuple):
    label: str
    position: Point

def move_point(point: Point) -> Point:
    return Point(point.x + 1, point.y)

def name_point(names: Names, point: Point) -> LabeledPoint:
    return LabeledPoint(names["labels"][0], point)


class Counter:
    revision: int

    def __init__(self, value: int) -> None:
        self._value = value
        self.revision = 0
        self._entered = False

    def increment(self, by: int = 1) -> int:
        '''Increment one particular live object. Previous mutations persist.'''
        print("ordinary Python output is not the session protocol")
        self._value += by
        self.revision += 1
        return self._value

    @property
    def value(self) -> int:
        return self._value

    @value.setter
    def value(self, value: int) -> None:
        self._value = value
        self.revision += 1

    def in_context(self) -> bool:
        return self._entered

    def __enter__(self) -> Counter:
        self._entered = True
        return self

    def __exit__(self, _ty, _value, _tb) -> None:
        self._entered = False
        with open({str(marker.with_suffix('.lifecycle'))!r}, "a", encoding="utf-8") as audit:
            audit.write("exit:" + str(self._value) + "\\n")

    def close(self) -> None:
        with open({str(marker.with_suffix('.lifecycle'))!r}, "a", encoding="utf-8") as audit:
            audit.write("close:" + str(self._value) + "\\n")

    def slow(self) -> int:
        import time
        time.sleep(2)
        return self._value


class UnexpectedContext:
    def __init__(self) -> None:
        pass

    def __enter__(self) -> int:
        return 3

    def __exit__(self, _ty, _value, _tb) -> None:
        with open({str(marker.with_suffix('.lifecycle'))!r}, "a", encoding="utf-8") as audit:
            audit.write("rejected-context-exit\\n")
"""
    digest = make_wheel(mirror, "carrot-fixture", "1.0", {
        "carrot_fixture/__init__.py": same,
        "carrot_fixture/py.typed": "",
        "unexpected.pth": f"import pathlib; pathlib.Path({str(pth_marker)!r}).touch()\n",
    }, requires=("carrot-helper>=1.1,<2", "never-an-index; python_version < '3.0'", "dist-to-exclude>=9"))
    make_wheel(mirror, "types-carrot-fixture", "2.0", {
        "carrot_fixture-stubs/__init__.pyi": same,
    })
    lock = project / "carrot.foreign.lock"
    run(carrot, project, "fetch", env, "--locked", "--offline", failure="not pinned")
    assert not lock.exists()
    run(carrot, project, "fetch", env, "--offline")
    pinned = lock.read_bytes()
    assert all(term in pinned for term in (b"1.1", digest.encode()))
    assert all(term not in pinned for term in (b"never-an-index", b"dist-to-exclude"))
    assert b"types-carrot-fixture" in pinned and not marker.exists() and not pth_marker.exists()
    mismatch = subprocess.run([sys.executable, "-I", "-B", "-S", REPO / "packages/python/src/worker.py",
                               "json", "does-not-exist.py", "nothing", "no-input", "no-output", "", "3.999.999"],
                              timeout=10)
    assert mismatch.returncode == 27 and not marker.exists()
    shutil.rmtree(mirror)
    run(carrot, project, "check", env, "--offline", "--locked")
    assert not marker.exists() and not pth_marker.exists()
    assert lock.read_bytes() == pinned
    entries = json.loads(next((project / "target").glob("carrot/foreign/v1/*/index.json")).read_text())
    if os.name == "nt":
        [manifest] = (project / "target").glob("carrot/foreign/v1/*/fixture/*/python-site.json")
        site = json.loads(manifest.read_text(encoding="utf-8"))["site"]
        namespace = '\\\\?\\'
        assert site.startswith(namespace), site
        assert len(site[len(namespace):]) > 260 and Path(site).is_dir(), site
    origins = entries["modules"][0]["origins"]
    assert any(o["item"] == "exact" and o["line"] == 9 and o["column"] == 5 and o["file"].endswith("carrot_fixture-stubs/__init__.pyi") for o in origins), origins
    verify_callable(
        carrot,
        project,
        env,
        alias="fixture",
        call="counter.increment(",
        name="increment",
        types=("by: i64", "Result<i64>"),
        docs="Increment one particular live object.",
        upstream=("Counter.increment", "carrot_fixture-stubs/__init__.pyi"),
    )
    assert not marker.exists() and not pth_marker.exists()
    assert "typed Python wheel fixture passed" in run(carrot, project, "run", env, "--offline", "--locked")
    assert marker.read_text(encoding="utf-8") == "runtime only" and not pth_marker.exists()
    lifecycle = marker.with_suffix(".lifecycle").read_text(encoding="utf-8")
    assert lifecycle.splitlines() == ["close:700", "close:120", "exit:3", "rejected-context-exit"], lifecycle
    # The same generated one-shot function uses a deliberately short runtime
    # override. Its worker sleeps long enough to make the deadline deterministic.
    short = dict(env, CARROT_PYTHON_TIMEOUT_MS="50", CARROT_PYPI_TEST_TIMEOUT="1")
    assert "configured one-shot timeout passed" in run(carrot, project, "run", short, "--offline", "--locked")
    assert {o["item"] for o in origins} >= {"Counter", "Counter.open", "Counter.enter", "Counter.increment",
                                             "Counter.get_value", "Counter.set_value", "Counter.close"}

    # Both one-shot and live object-session calls must work with only the executable and sidecars.
    bundle = root / "install a"
    app = bundle / ("app.exe" if os.name == "nt" else "app")
    run(carrot, project, "build", env, "--locked", "--offline", "--bundle-foreign", "-o", app)
    source = project.rename(root / "old source")
    moved = bundle.rename(root / "install b")
    try:
        result = subprocess.run([moved / app.name], cwd=root, env=env, text=True, capture_output=True, timeout=180)
        assert result.returncode == 0 and "typed Python wheel fixture passed" in result.stdout, (result.stdout, result.stderr)
        payload, = (moved / "carrot.foreign").glob("pypi-fixture-*")
        (payload / "adapter.py").rename(payload / "gone.py")
        result = subprocess.run([moved / app.name], cwd=root, env=env, text=True, capture_output=True, timeout=180)
        assert result.returncode != 0 and payload.name in result.stderr + result.stdout, (result.stdout, result.stderr)
    finally:
        source.rename(project)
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
