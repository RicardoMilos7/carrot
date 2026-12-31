from pathlib import Path
import ctypes
import os
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CARROT = Path(sys.argv[1]).resolve()
ENV = dict(os.environ, CARROT_PACKAGES=str(ROOT / "packages"), CARROT_STD=str(ROOT / "std"))


def run(*args, env=ENV, ok=True, cwd=ROOT):
    result = subprocess.run([CARROT, *args], env=env, cwd=cwd, text=True, capture_output=True, timeout=180)
    if (result.returncode == 0) != ok:
        raise AssertionError(f"{args} returned {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result.stdout + result.stderr


def package(path, name, extra="", code=""):
    (path / "src").mkdir(parents=True)
    (path / "carrot.toml").write_text(f'[package]\nname = "{name}"\nversion = "0.1.0"\n{extra}')
    (path / "src" / f"{name}.ct").write_text(code)


def profiles(root, debug):
    package(root / "engine", "engine", code="fn identity<T>(value: T): T { value }\n")
    game = root / "game"
    package(game, "game", """[lib]
kind = "shared"
[dependencies]
engine = "../engine"
[profile.dev.package.engine]
opt-level = 2
""")
    env = dict(ENV, CARROT_TRACE_UNIT_TIERS="1", CARROT_TRACE_UNIT_IR="1", CARROT_UNIT_IR_CACHE="1")
    suffix = {"win32": ".dll", "darwin": ".dylib"}.get(sys.platform, ".so")
    loaded = []
    for delta in [1, 2]:
        (game / "src/game.ct").write_text(
            f"use engine\nfn game_logic(value: i32): i32 {{ engine.identity(value) + {delta} }}\nc fn score(value: i32): i32 {{ game_logic(value) }}\n")
        dest = root / f"game{delta}{suffix}"
        start = time.monotonic()
        trace = run("build", game, "-o", dest, *(["-g"] if debug else []), env=env)
        if delta == 2 and not debug:
            assert "unit-ir hit 1" in trace, trace
        print(f"reload {delta} in {time.monotonic() - start:.3f}s")
        for symbol, level in [("identity", 2), ("score", 0)]:
            assert any(symbol in line and f"-O{level} " in line for line in trace.splitlines()), trace
        loaded.append(ctypes.CDLL(str(dest)))
        assert [dll.score(40) for dll in loaded] == list(range(41, 41 + delta))
    for dll in loaded:
        if os.name == "nt":
            import _ctypes
            _ctypes.FreeLibrary(dll._handle)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as work:
        profiles(Path(work) / "debug", True)
        profiles(Path(work) / "cached", False)
