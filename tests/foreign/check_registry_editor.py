#!/usr/bin/env python3
"""Real published-crate editor regression beyond tnoodle.

No Carrot executable or native Rust ABI shim is built by this test: each
explicit Rust add prepares the metadata, then LSP tests the typed wrappers and
the application is checked from that metadata. Use --offline-cache to supply
a previously verified public crates.io archive cache and prohibit network.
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
MANIFEST = '''[package]
name = "real_editor"
version = "0.1.0"
edition = "2027"
[rust]
toolchain = "1.100.0"
'''

SEMVER = '''use sem.{Version, VersionReq}

fn main() {
    let ver = Version.parse("1.2.3").unwrap()
    let req = VersionReq.parse("^1.0").unwrap()
    assert(req.matches(&ver))
}
'''

CRC32FAST = '''use crc.{Hasher, hash}

fn main() {
    let mut hasher = Hasher.new()
    let bytes: [u8; 3] = [1, 2, 3]
    hasher.update(bytes[0..3])
    assert_eq(hasher.total_len(), 3)
    assert_eq(hasher.finalize(), hash(bytes[0..3]))
}
'''

CASES = (
    ("semver", "1.0.28", "8a7852d02fc848982e0c167ef163aaff9cd91dc640ba85e263cb1ce46fae51cd", "sem", SEMVER, (
        ("Version.parse(", "parse", ("str", "Result<VersionOwned, ErrorOwned>"),
         "parsing from string representation", "Version.parse"),
        ("req.matches(", "matches", ("VersionOwned", "bool"),
         "satisfies the version requirement", "VersionReqOwned.matches"),
    )),
    ("crc32fast", "1.5.6", "fd9ae8fcb3ea71b0b26338b4ffb13006bb175de8fd07921089a906ce7e5e6945", "crc", CRC32FAST, (
        ("Hasher.new(", "new", ("HasherOwned",), "CPU feature detection", "Hasher.new"),
        ("hasher.update(", "update", ("[u8]",), "update the hash state", "HasherOwned.update"),
        ("hasher.total_len(", "total_len", ("u64",), "total number of bytes", "HasherOwned.total_len"),
        ("hasher.finalize(", "finalize", ("u32",), "return the computed CRC32 value", "HasherOwned.finalize"),
    )),
)


def run(carrot, project, env, *args):
    result = subprocess.run([carrot, *args], cwd=project, env=env, text=True,
                            encoding="utf-8", errors="replace", capture_output=True, timeout=300)
    assert result.returncode == 0, (args, result.stdout, result.stderr)


def verify(carrot, root, cache):
    for package, version, checksum, alias, source, probes in CASES:
        project = root / package
        (project / "src").mkdir(parents=True)
        env = {**os.environ, "CARROT_HOME": str(project / "home"),
               "CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_JOBS": "2"}
        env.pop("CARROT_CONFIG", None)
        env.pop("CARROT_TARGET_DIR", None)
        cache_args = []
        if cache:
            shutil.copytree(cache, project / "target/carrot/foreign/v1/crates-artifacts")
            cache_args.append("--offline")
            env["CARROT_OFFLINE"] = "1"
        manifest = project / "carrot.toml"
        manifest.write_text(MANIFEST, encoding="utf-8")
        main = project / "src/main.ct"
        main.write_text("fn main() {}\n", encoding="utf-8")
        run(carrot, project, env, "add", alias, "--foreign", "crates", "--package", package,
            "--version", f"={version}", *cache_args)
        lock = project / "carrot.foreign.lock"
        pinned = lock.read_bytes()
        [group] = [g for g in json.loads(pinned)["groups"] if g["alias"] == alias]
        [upstream] = [a for a in group["artifacts"] if a["package"] == f"{package}@{version}"]
        assert upstream["sha256"] == checksum, upstream

        # No run/check/fetch has intervened. Test typed namespace/method calls in an editor overlay even though
        # the Carrot source on disk still has its original empty main. Docs and origin keys must be qualified
        # (e.g. distinct parse functions and the owning handle's update method).
        index = next((project / "target/carrot/foreign/v1").glob("*/index.json"))
        [module] = json.loads(index.read_bytes())["modules"]
        assert not module.get("note"), module
        for call, name, types, docs, key in probes:
            verify_callable(carrot, project, env, alias=alias, call=call, name=name, types=types, docs=docs,
                            upstream=(key, f"{package}-{version}/src/lib.rs"), source_text=source)
            print(f"PASS {package} {version}: {key} immediate completion, hover, signature, Rust source navigation", flush=True)
        assert main.read_text(encoding="utf-8") == "fn main() {}\n"
        assert not list((project / "target/carrot").rglob("*carrot_shim.a"))
        assert not list((project / "target/carrot").rglob("*carrot_shim.lib"))
        main.write_text(source, encoding="utf-8")
        run(carrot, project, env, "check", ".", "--locked", "--offline")
        assert lock.read_bytes() == pinned
        print(f"PASS {package} {version}: real verified crate; editor and static checking require no program build", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", required=True, type=Path)
    parser.add_argument("--offline-cache", type=Path,
                        help="copy an existing project's crates-artifacts directory")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="carrot-registry-editor-") as work:
        verify(args.carrot.resolve(), Path(work), args.offline_cache)


if __name__ == "__main__":
    main()
