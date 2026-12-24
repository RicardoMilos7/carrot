#!/usr/bin/env python3
"""Opt-in native integration check against the actual, published tnoodle-rs 0.1.1.

Requires the repository's pinned Rust/Cargo and a native linker. The default
online add verifies the public crates.io archive graph. --locked-example fetches
the checked-in native target pins and then adds the same exact dependency
offline. Both modes require generated bindings and working LSP before the
first application build. Pass --offline-cache
with the crates-artifacts directory from an earlier fetch to prohibit network
access; a missing or invalid archive must then fail, not produce a mock API.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from lsp_probe import verify_callable


ROOT = Path(__file__).resolve().parents[2]
PUBLISHED_SHA256 = "0ad204ebedffb11f2583744c2cfc9492aea03fb2cc7b7963f5ed03711461d815"
MANIFEST = '''[package]
name = "tnoodle_demo"
version = "0.1.0"
edition = "2027"

[rust]
toolchain = "1.100.0"
'''


def run(carrot, project, env, *args):
    result = subprocess.run([carrot, *args], cwd=project, env=env, text=True,
                            encoding="utf-8", errors="replace", capture_output=True, timeout=900)
    if result.returncode:
        raise AssertionError(f"carrot {' '.join(args)}: {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result.stdout.strip()


def verify_editor(carrot, project, env):
    """The generated API is usable before check/build/run can refresh it."""
    index = next((project / "target/carrot/foreign/v1").glob("*/index.json"))
    [module] = json.loads(index.read_bytes())["modules"]
    text = (index.parent / module["file"]).read_text(encoding="utf-8")
    for ty in ("Fto3phaseSearch", "Min2phaseSearch", "Sq12phaseSearch", "ThreephaseSearch",
               "Sq12phaseFullCube", "ThreephaseFullCube"):
        assert f"struct {ty} " in text or f"struct {ty}:" in text, ty
    verify_callable(carrot, project, env, alias="tnoodle", call="three.generate_seeded_scramble(",
                    name="generate_seeded_scramble", types=("str", "String"), docs="determined by",
                    upstream=("ScramblerRef.generate_seeded_scramble", "src/scrambles/registry.rs"))
    verify_callable(carrot, project, env, alias="tnoodle", call="cube.solved_state(",
                    name="solved_state", types=("CubeStateOwned",), docs="solved state",
                    upstream=("CubePuzzleOwned.solved_state", "src/puzzle/cube.rs"))
    verify_callable(carrot, project, env, alias="tnoodle", call="solved.puzzle_state_apply(",
                    name="puzzle_state_apply", types=("str", "Result<CubeStateOwned, InvalidMoveErrorOwned>"),
                    docs="Applies one move", upstream=("CubeStateOwned.puzzle_state_apply", "src/puzzle/cube.rs"))


def verify(carrot, project, cache, locked_example):
    project = project.resolve()
    if any(project.iterdir()):
        raise ValueError(f"expected an empty test project directory, got {project}")
    env = {**os.environ, "CARROT_HOME": str(project / ".carrot-home"),
           "CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_JOBS": "2"}
    # The cache belongs to this project, never a caller's overridden global target directory.
    env.pop("CARROT_TARGET_DIR", None)
    offline = []
    if cache:
        shutil.copytree(cache, project / "target/carrot/foreign/v1/crates-artifacts")
        offline = ["--offline"]
    (project / "src").mkdir()
    source = project / "src/main.ct"
    example = ROOT / "examples/rust-tnoodle"
    shutil.copyfile(example / "src/main.ct", source)
    lock = project / "carrot.foreign.lock"
    if locked_example:
        shutil.copyfile(example / "carrot.toml", project / "carrot.toml")
        shutil.copyfile(example / lock.name, lock)
        pinned = lock.read_bytes()
        run(carrot, project, env, "fetch", ".", "--locked", *offline)
        assert lock.read_bytes() == pinned, "locked fetch changed committed example pins"
        # Ordinary fetch still resolves only archives/metadata; it must not
        # silently execute native Rust build scripts or generate the Rust API.
        index = next((project / "target/carrot/foreign/v1").glob("*/index.json"))
        [module] = json.loads(index.read_bytes())["modules"]
        binding = (index.parent / module["file"]).read_text(encoding="utf-8")
        assert "PuzzleRegistryValue" not in binding, "fetch generated native Rust bindings"
        assert not list(index.parent.glob("**/generated.ct")), "fetch ran native bindgen"
        offline = ["--offline"]
    else:
        (project / "carrot.toml").write_text(MANIFEST, encoding="utf-8")
    # Explicit add is the trust boundary for this crate. The existing pinned
    # dependency in locked-example mode exercises replacement with the same
    # version while the default mode starts from a genuinely empty manifest.
    run(carrot, project, env, "add", "tnoodle", "--foreign", "crates", "--package", "tnoodle-rs",
        "--version", "=0.1.1", *offline)
    if locked_example:
        assert lock.read_bytes() == pinned, "adding the same dependency changed the committed pins"
    else:
        pinned = lock.read_bytes()
    # Do not let a later fetch, check or build create the missing bindings and
    # conceal an add regression. All typed names and editor requests must work
    # immediately after add, without a Carrot program executable.
    verify_editor(carrot, project, env)
    binary = "tnoodle_demo.exe" if os.name == "nt" else "tnoodle_demo"
    assert not list((project / "target/carrot").glob(f"*/bin/{binary}")), "add built the application"
    for archive in ("libtnoodle_carrot_shim.a", "tnoodle_carrot_shim.lib"):
        assert not list((project / "target/carrot").rglob(archive)), "add compiled a release/debug native shim"
    run(carrot, project, env, "check", ".", "--locked", "--offline")
    manifest = (project / "carrot.toml").read_text(encoding="utf-8")
    assert "[foreign.crates]" in manifest and 'package = "tnoodle-rs"' in manifest, manifest
    groups = [g for g in json.loads(pinned)["groups"] if g["alias"] == "tnoodle"]
    assert groups, "missing tnoodle registry pins"
    for group in groups:
        [upstream] = [a for a in group["artifacts"] if a["package"] == "tnoodle-rs@0.1.1"]
        assert upstream["sha256"] == PUBLISHED_SHA256, upstream
    run(carrot, project, env, "fetch", ".", "--locked", "--offline")
    result = run(carrot, project, env, "run", ".", "--release", "--locked", "--offline")
    # Independent reference: tnoodle-rs 0.1.1's Rust seeded scrambler, not text from bindgen.
    assert result.splitlines() == [
        "B2 F2 L U2 L2 F2 R' D2 F2 R' B2 D2 F' R D2 B' L U B R2 U'",
        "D2 F U R' B' L' F2 U' L' F' R2 F' U2 F L2 F2 U2 L2 U2 F'",
    ], result
    run(carrot, project, env, "check", ".", "--locked", "--offline")
    assert lock.read_bytes() == pinned, "offline build or editor changed pinned dependencies"
    prepared = "checked-in example pins + offline add" if locked_example else "crates.io add"
    print(f"PASS tnoodle: {prepared}, 3 typed LSP probes before build, locked offline native run and deterministic Rust parity")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", required=True, type=Path, help="built native Carrot executable")
    parser.add_argument("--locked-example", action="store_true", help="use the checked-in manifest and lock for reproducible CI")
    parser.add_argument("--offline-cache", type=Path, help="copy an existing project's crates-artifacts directory")
    parser.add_argument("--work-dir", type=Path, help="retain artifacts in this empty directory")
    args = parser.parse_args()
    if args.work_dir:
        args.work_dir.mkdir(exist_ok=True, parents=True)
        verify(args.carrot.resolve(), args.work_dir, args.offline_cache, args.locked_example)
    else:
        with tempfile.TemporaryDirectory(prefix="carrot-tnoodle-") as tmp:
            verify(args.carrot.resolve(), Path(tmp), args.offline_cache, args.locked_example)


if __name__ == "__main__":
    main()
