#!/usr/bin/env python3
"""Build a typed Carrot domain module, then exercise the actual HTTP host."""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
NO_PROXY = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def command(args, cwd, label):
    start = time.perf_counter()
    subprocess.run([os.fspath(arg) for arg in args], cwd=cwd, check=True, timeout=900)
    print(f"{label}: {(time.perf_counter() - start):.3f}s", flush=True)


def http(port, path, body=None):
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=data,
                                    headers={"Content-Type": "application/json"} if data else {})
    try:
        with NO_PROXY.open(request, timeout=5) as reply:
            return reply.status, reply.read(65_536)
    except urllib.error.HTTPError as error:
        return error.code, error.read(65_536)


def smoke(command_prefix, cwd, host):
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    with tempfile.TemporaryFile() as logs:
        worker = subprocess.Popen([*map(os.fspath, command_prefix), str(port)], cwd=cwd,
                                  stdout=logs, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline and worker.poll() is None:
                try:
                    if http(port, "/health") == (200, b"ok"):
                        break
                except (OSError, urllib.error.URLError):
                    pass
                time.sleep(0.1)
            else:
                raise RuntimeError(f"{host} server did not start")
            assert json.loads(http(port, "/posts")[1]) == []
            post = {"author": "Ari 🌱", "body": "Hello from Carrot"}
            status, body = http(port, "/posts", post)
            assert status == 201 and json.loads(body) == post, (status, body)
            assert http(port, "/posts", {"author": "", "body": "no"})[0] == 400
            assert http(port, "/posts", {"author": "valid", "body": "🌱" * 71})[0] == 400
            assert json.loads(http(port, "/posts")[1]) == [post]
            print(f"PASS {host}: create/list and reject invalid UTF-8 byte lengths", flush=True)
        except BaseException:
            logs.seek(0)
            print(logs.read(64_000).decode("utf-8", "replace"), flush=True)
            raise
        finally:
            if worker.poll() is None:
                worker.terminate()
                try:
                    worker.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    worker.kill()
                    worker.wait()


def run(work, host, carrot, swift, dotnet):
    marker = work / (".carrot-social-" + host)
    if not marker.is_file():
        if any(work.iterdir()):
            raise RuntimeError("Use an empty work directory; this command owns its generated files.")
        marker.touch()
    fixture = work / "carrot"
    shutil.copytree(HERE / "carrot", fixture, dirs_exist_ok=True)
    name = "csharp" if host == "csharp" else "swift"
    runner = work / ("carrot-exports.exe" if os.name == "nt" else "carrot-exports")
    generated = fixture / "src/generated"
    if generated.is_symlink():
        raise RuntimeError("Refusing to overwrite a symlink instead of the generated directory.")
    if generated.is_dir():
        shutil.rmtree(generated)
    command([carrot, "interop", "--lang", name, "--module", "api", "--source", "src/api.ct",
             "--out", "src/generated"], fixture, "Carrot binding generation")
    command([carrot, "build", ".", "--offline", "--bin", "exports", "-o", runner],
            fixture, "Carrot export runner build")
    server = work / host
    shutil.copytree(HERE / host, server, dirs_exist_ok=True)
    if host == "csharp":
        shutil.copyfile(REPO / "packages/csharp/managed/CarrotModule.cs", server / "CarrotModule.cs")
        shutil.copyfile(fixture / "src/generated/CarrotExports.cs", server / "CarrotExports.cs")
        command([dotnet, "restore", "--configfile", "NuGet.Config"], server, ".NET offline restore")
        command([dotnet, "build", "--no-restore", "-o", "out"], server, ".NET host build")
        smoke([dotnet, server / "out/Feed.dll", runner], server, "ASP.NET Core")
    else:
        dst = server / "Sources/Feed"
        shutil.copyfile(REPO / "packages/swift/sdk/GeneratedCarrotModule.swift", dst / "GeneratedCarrotModule.swift")
        shutil.copyfile(fixture / "src/generated/CarrotExports.swift", dst / "CarrotExports.swift")
        # SwiftPM is used only to build this opt-in example against the public Hummingbird release.
        # Neither Carrot's dependency resolver nor its language server uses SwiftPM here.
        command([swift, "package", "resolve", "--force-resolved-versions"], server, "SwiftPM dependency resolution")
        command([swift, "build", "--force-resolved-versions", "--jobs", "2"], server, "Swift host build")
        smoke([server / ".build/debug/Feed", runner], server, "Hummingbird")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("host", choices=("csharp", "swift"))
    parser.add_argument("--carrot", default=os.environ.get("CARROT", "carrot"))
    parser.add_argument("--dotnet", default=os.environ.get("DOTNET", "dotnet"))
    parser.add_argument("--swift", default=os.environ.get("SWIFT", "swift"))
    parser.add_argument("--work-dir", type=Path, help="Keep a separate build directory for repeat timings.")
    args = parser.parse_args()
    # Resolve relative executable paths against the invocation directory, not the
    # temporary app. Do not follow symlinks: Swift's driver dispatches by argv[0].
    for option in ("carrot", "dotnet", "swift"):
        value = getattr(args, option)
        if "/" in value or "\\" in value:
            setattr(args, option, os.path.abspath(value))
    if args.work_dir:
        args.work_dir.mkdir(parents=True, exist_ok=True)
        run(args.work_dir.resolve(), args.host, args.carrot, args.swift, args.dotnet)
    else:
        with tempfile.TemporaryDirectory(prefix="carrot-social-") as directory:
            run(Path(directory).resolve(), args.host, args.carrot, args.swift, args.dotnet)


if __name__ == "__main__":
    main()
