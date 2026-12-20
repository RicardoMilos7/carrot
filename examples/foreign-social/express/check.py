#!/usr/bin/env python3
"""Compile both directions of the real, locked Express social feed."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
from check import REPO, command, smoke  # noqa: E402


def run(work, carrot, node, offline, lock):
    domain = work / "carrot"
    shutil.copytree(HERE.parent / "carrot", domain)
    host = work / "host"
    shutil.copytree(HERE, host, ignore=shutil.ignore_patterns("__pycache__", "target"))
    runner = work / ("carrot-exports.exe" if os.name == "nt" else "carrot-exports")
    entry_runner = work / ("express-entry.exe" if os.name == "nt" else "express-entry")
    driven = work / ("express-carrot.exe" if os.name == "nt" else "express-carrot")
    generated = domain / "src/generated"
    command([carrot, "interop", "--lang", "javascript", "--module", "api", "--source", "src/api.ct",
             "--out", generated], domain, "Carrot JavaScript binding generation")
    command([carrot, "build", ".", "--offline", "--bin", "exports", "-o", runner],
            domain, "Carrot domain build")
    if offline:
        cache = host / "target/carrot/foreign/v1/artifacts/npm"
        cache.parent.mkdir(parents=True, exist_ok=True)
        shutil.copytree(offline, cache)
        shutil.copyfile(lock, host / "carrot.foreign.lock")
    command([carrot, "fetch", ".", *(["--offline"] if offline else [])], host, "npm dependency resolution")
    command([carrot, "build", ".", "--locked", "--offline", "--bin", "express-entry", "-o", entry_runner], host, "Locked Carrot npm entry build")
    entry = subprocess.check_output([entry_runner], cwd=host, text=True, timeout=30).strip()
    smoke([node, host / "server.mjs", entry, REPO / "packages/javascript/src/carrot-client.mjs", runner,
           generated / "bindings.json"], host, "Express 5.1.0 calling Carrot")
    command([carrot, "build", ".", "--locked", "--offline", "--bin", "express-carrot", "-o", driven],
            host, "Carrot-driven Express app build")
    smoke([driven, node], host, "Carrot calling Express 5.1.0")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--node", default=os.environ.get("CARROT_NPM_NODE", "node"))
    parser.add_argument("--offline-cache", type=Path, help="Use these previously downloaded locked npm tarballs")
    parser.add_argument("--lockfile", type=Path, help="Manifest-compatible lockfile for the offline cache")
    args = parser.parse_args()
    if bool(args.offline_cache) != bool(args.lockfile):
        parser.error("--offline-cache and --lockfile must be used together")
    carrot = shutil.which(args.carrot) or args.carrot
    node = shutil.which(args.node) or args.node
    with tempfile.TemporaryDirectory(prefix="carrot-social-express-") as temp:
        run(Path(temp).resolve(), Path(carrot).absolute(), Path(node).absolute(), args.offline_cache, args.lockfile)


if __name__ == "__main__":
    main()
