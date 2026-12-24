#!/usr/bin/env python3
"""Exercise real crates.io errors, inherent method generics and typed enums.

Both packages are pinned to public published releases and their SHA256
values. Explicit add must prepare usable typed editor output before any
application or native shim build. Native run then checks Rust's own behavior,
including error context ownership, downcasting, and logger-state changes.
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
MANIFEST = """[package]
name = "real_rust_errors"
version = "0.1.0"
edition = "2027"

[rust]
toolchain = "1.100.0"
"""

ANYHOW = """use anyhow.Error

fn main() {
    let source = Error.msg_text("network issue")
    assert(source.is_text())
    assert(source.borrow_text().unwrap() == "network issue")
    assert(source.display() == "network issue")
    let combined = source.context_text("failed")
    assert(combined.display() == "failed")
    assert(combined.is_text())
    let message = combined.take_text().unwrap()
    assert(message == "failed")
    println("{}", message)
}
"""

LOG = """use rust_log.{LevelValue, LevelFilterValue, set_max_level, max_level}

fn main() {
    let warning = LevelValue.from_str("warn").unwrap()
    assert(warning.as_str() == "WARN")
    assert(warning.display() == "WARN")
    assert(warning.to_level_filter() == LevelFilterValue.Warn())
    assert(warning.decrement_severity() == LevelValue.Error())
    assert(LevelFilterValue.Off().to_level().is_none())
    let invalid = LevelValue.from_str("invalid").unwrap_err()
    assert(invalid.display() == "attempted to convert a string that doesn't match an existing log level")
    set_max_level(LevelFilterValue.Debug())
    assert(max_level() == LevelFilterValue.Debug())
    println("{}", max_level().to_level().unwrap().as_str())
}
"""

CASES = (
    ("anyhow", "1.0.104", "330a5ed07fa54e4702c9d6c4174f74427fc0ef6e214bbd677ae50a5099946470",
     "anyhow", ANYHOW, "failed",
     ["msg_text = Error::msg::<String>", "context_text = Error::context::<String>",
      "is_text = Error::is::<String>", "take_text = Error::downcast::<String>",
      "borrow_text = Error::downcast_ref::<String>"],
     [
         ("source.is_text(", "is_text", ("bool",), "Returns true", "ErrorOwned.is_text", "src/error.rs"),
         ("source.borrow_text(", "borrow_text", ("Option<String>",),
          "Downcast this error object by reference", "ErrorOwned.borrow_text", "src/error.rs"),
         ("combined.take_text(", "take_text", ("Result<String, ErrorOwned>",),
          "Attempt to downcast", "ErrorOwned.take_text", "src/error.rs"),
     ]),
    ("log", "0.4.35", "5d15f86d12da44cd8d4ec3c73984537eb7f4cadcb9776a575a0a8a05ca11005c",
     "rust_log", LOG, "DEBUG", [],
     [
         ("warning.as_str(", "as_str", ("String",),
          "Returns the string representation", "LevelValue.as_str", "src/lib.rs"),
     ]),
)


def run(carrot, project, env, *args):
    result = subprocess.run([carrot, *args], cwd=project, env=env, text=True,
                            encoding="utf-8", errors="replace", capture_output=True, timeout=300)
    assert result.returncode == 0, (args, result.stdout, result.stderr)
    return result.stdout.strip()


def verify(carrot, root, cache):
    for package, version, checksum, alias, source, expected, instances, probes in CASES:
        project = root / package
        (project / "src").mkdir(parents=True)
        env = {**os.environ, "CARROT_HOME": str(project / "home"),
               "CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_JOBS": "2"}
        env.pop("CARROT_CONFIG", None)
        env.pop("CARROT_TARGET_DIR", None)
        args = []
        if cache:
            shutil.copytree(cache, project / "target/carrot/foreign/v1/crates-artifacts")
            args.append("--offline")
            env["CARROT_OFFLINE"] = "1"
        manifest = project / "carrot.toml"
        manifest.write_text(MANIFEST, encoding="utf-8")
        main = project / "src/main.ct"
        main.write_text("fn main() {}\n", encoding="utf-8")
        if instances:
            args += ["--foreign-option", "instantiate=" + json.dumps(instances)]
        run(carrot, project, env, "add", alias, "--foreign", "crates", "--package", package,
            "--version", f"={version}", *args)
        lock = project / "carrot.foreign.lock"
        pinned = lock.read_bytes()
        [group] = [g for g in json.loads(pinned)["groups"] if g["alias"] == alias]
        [upstream] = [a for a in group["artifacts"] if a["package"] == f"{package}@{version}"]
        assert upstream["sha256"] == checksum, upstream
        for call, name, types, docs, key, file in probes:
            verify_callable(carrot, project, env, alias=alias, call=call, name=name,
                            types=types, docs=docs, upstream=(key, f"{package}-{version}/{file}"),
                            source_text=source)
            print(f"PASS {package}: immediate typed LSP {key}", flush=True)
        main.write_text(source, encoding="utf-8")
        run(carrot, project, env, "check", ".", "--locked", "--offline")
        assert not list((project / "target/carrot").rglob("*carrot_shim.a"))
        assert not list((project / "target/carrot").rglob("*carrot_shim.lib"))
        for profile in ((), ("--release",)):
            assert run(carrot, project, env, "run", ".", "--locked", "--offline", *profile).splitlines()[-1] == expected
        assert lock.read_bytes() == pinned
        print(f"PASS {package} {version}: typed API, immediate editor and native debug/release", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", required=True, type=Path)
    parser.add_argument("--offline-cache", type=Path,
                        help="copy an existing project's verified crates-artifacts directory")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="carrot-rust-errors-") as work:
        verify(args.carrot.resolve(), Path(work), args.offline_cache)


if __name__ == "__main__":
    main()
