#!/usr/bin/env python3
"""Exercise foreign pins across an immutable Git monorepo and nested path dependency."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from check_foreign_dependency_flow import ROOT, registry, run


def write_package(root, name, source, extras=""):
    (root / "src").mkdir(parents=True)
    (root / "carrot.toml").write_text(f'[package]\nname = "{name}"\n{extras}', encoding="utf-8")
    (root / "src" / ("main.ct" if name == "app" else "lib.ct")).write_text(source, encoding="utf-8")


def git(repo, *args):
    subprocess.run(
        ["git", "-c", "user.name=Carrot Fixture", "-c", "user.email=fixture@example.invalid", *args],
        cwd=repo,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )


def verify(carrot, work):
    mirror = work / "registry"
    registry(mirror)
    repo = work / "library"
    api = repo / "crates" / "api"
    transport = repo / "crates" / "transport"
    app = work / "app"
    write_package(
        transport,
        "transport",
        'use hello.greeting\nfn reply(): String { greeting("hello".to_string()).unwrap() }\n',
        f'[foreign.npm]\nhello = {{ package = "carrot-probe", version = "^1.2", registry = "{mirror.as_uri()}/" }}\n',
    )
    write_package(
        api, "api", "use transport.reply\nfn message(): String { reply() }\n",
        '[dependencies]\ntransport = { path = "../transport" }\n',
    )
    write_package(
        app, "app", 'use api.message\nfn main() { println("{}", message()) }\n',
        f'[dependencies]\napi = {{ git = "{repo.as_uri()}", subdir = "crates/api" }}\n',
    )
    git(repo, "init", "-q")
    git(repo, "add", "crates")
    git(repo, "commit", "-qm", "immutable fixture without foreign pins")
    env = {
        **os.environ,
        "CARROT_HOME": str(work / "carrot-home"),
        "CARROT_PACKAGES": os.environ.get("CARROT_PACKAGES", str(ROOT / "packages")),
        "CARROT_JOBS": "1",
        "CARROT_FOREIGN_TEST_MARKER": str(work / "executed.txt"),
    }
    error = run([carrot, "check", "."], app, env, fails=True)
    assert "E0316" in error and "source-locked dependency must commit a verified pin" in " ".join(error.split()), error
    git_cache = work / "carrot-home" / "git" / "checkouts"
    assert git_cache.is_dir(), "the test did not use an isolated Git checkout cache"
    assert not list(git_cache.rglob("carrot.foreign.lock")), "implicit preparation altered a Git source checkout"

    run([carrot, "fetch", "."], transport, env)
    expected = (transport / "carrot.foreign.lock").read_bytes()
    git(repo, "add", "crates/transport/carrot.foreign.lock")
    git(repo, "commit", "-qm", "pin the foreign registry graph")
    run([carrot, "update", "."], app, env)
    ordinary_lock = (app / "carrot.lock").read_bytes()
    run([carrot, "check", ".", "--locked"], app, env)
    moved = mirror.rename(work / "registry-unavailable")
    run([carrot, "check", ".", "--locked", "--offline"], app, env)
    assert moved.is_dir()
    assert (app / "carrot.lock").read_bytes() == ordinary_lock
    pins = list(git_cache.rglob("carrot.foreign.lock"))
    assert pins and all(pin.read_bytes() == expected for pin in pins)
    assert list(git_cache.rglob("index.json")), "the nested cache was not written"
    assert not (work / "executed.txt").exists()
    print("PASS immutable Git/relative dependency pin refusal, nested cache integrity, and frozen offline replay")


def verify_workspace(carrot, work):
    mirror = work / "workspace-registry"
    registry(mirror)
    workspace = work / "workspaces"
    workspace.mkdir()
    (workspace / "carrot.toml").write_text('[workspace]\nmembers = ["alpha", "beta"]\n', encoding="utf-8")
    alias = f'registry = "{mirror.as_uri()}/"'
    both = ["alpha", "beta"]
    paths = []
    for name in both:
        path = workspace / name
        version = "1" if name == "alpha" else "99.0.0"
        write_package(
            path,
            name,
            'use hello.greeting\nfn main() { let _ = greeting("workspace".to_string()) }\n',
            f'[foreign.npm]\nhello = {{ package = "carrot-probe", version = "{version}", {alias} }}\n',
        )
        (path / "src" / "lib.ct").rename(path / "src" / "main.ct")
        paths.append(path)
    env = {
        **os.environ,
        "CARROT_HOME": str(work / "workspace-home"),
        "CARROT_PACKAGES": os.environ.get("CARROT_PACKAGES", str(ROOT / "packages")),
        "CARROT_JOBS": "1",
        "CARROT_FOREIGN_TEST_MARKER": str(work / "workspace-executed.txt"),
    }
    error = run([carrot, "fetch", "."], workspace, env, fails=True)
    assert "beta" in error and "99.0.0" in error, error
    lockfiles = [workspace / "carrot.lock", *(path / "carrot.foreign.lock" for path in paths)]
    assert not any(lock.exists() for lock in lockfiles), "a failed member published a durable lock"
    assert not any(list((p / "target").rglob("index.json")) for p in paths), "a failed member published a binding index"

    manifest = workspace / "beta" / "carrot.toml"
    manifest.write_text(manifest.read_text(encoding="utf-8").replace("99.0.0", "1"), encoding="utf-8")
    run([carrot, "fetch", ".", "--workspace"], workspace / "alpha", env)
    pinned = [lock.read_bytes() for lock in lockfiles]
    mirror.rename(work / "workspace-registry-unavailable")
    run([carrot, "fetch", ".", "--locked", "--offline"], workspace, env)
    run([carrot, "check", ".", "--workspace", "--locked", "--offline"], workspace, env)
    assert [lock.read_bytes() for lock in lockfiles] == pinned
    assert not any((p / "carrot.lock").exists() for p in paths)
    assert not (work / "workspace-executed.txt").exists()
    print("PASS virtual workspace fetch, late-member rollback, member selection, and two-member frozen replay")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    args = parser.parse_args()
    carrot = shutil.which(args.carrot) or args.carrot
    if "/" in carrot or "\\" in carrot:
        carrot = str(Path(carrot).resolve())
    with tempfile.TemporaryDirectory(prefix="carrot-foreign-immutable-") as work:
        verify(carrot, Path(work).resolve())
        verify_workspace(carrot, Path(work).resolve())


if __name__ == "__main__":
    main()
