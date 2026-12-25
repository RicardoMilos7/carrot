"""Install *only* the pinned FFmpeg shared libraries (the LGPL build) into an explicit directory.

Not a build hook. Invoked manually, for example:
  python3 packages/video/tools/ffmpeg.py target/ffmpeg
Set CARROT_FFMPEG_DIR to that directory, or put the files beside the program. `--headers` adds FFmpeg's C headers,
which `bindgen.py` reads. The builds are for Linux and Windows; on macOS use `brew install ffmpeg`.
"""
import argparse
import hashlib
import io
from pathlib import Path
import platform
import re
import sys
import tarfile
import urllib.request
from zipfile import ZipFile

RELEASE = "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/autobuild-2026-11-30-12-45"
BUILDS = {"9.1": "n9.1-7-gb19b76de55", "8.1": "n8.1.3-1018-g945159fc5b"}
SHA256 = {
    ("9.1", "linux64"): "aa4a7da5ba80ffa819dd4eed785a40a5b3e28b513d72e48670208ec8f2afbbfc",
    ("9.1", "linuxarm64"): "db3966c106193787308e1fcbdd3d5357f837c1fc51c3d48c2275fcc912ea9f59",
    ("9.1", "win64"): "6a8af335105d39a89a4314b03d913e5e2d37a54301ba3c88e9d4a02b04fdced7",
    ("9.1", "winarm64"): "91171f33f07b04caa67289f8b84f95f67f33ced6a508def30188d635eb081a8e",
    ("8.1", "linux64"): "179ac9ed630bb93420b17fd21a4c790cf32e10e6a171ea40decff096d103f727",
    ("8.1", "linuxarm64"): "beee96a1bfa055d68367d582e1d260b81c74ae3b9cdc2685d97f47df89e50cc9",
    ("8.1", "win64"): "ee25bbe9f737686b2184ff119cada3f3db3371e73d9a5839c63feaee84537d4e",
    ("8.1", "winarm64"): "dde12c5d3b03a9c1d6aa1084fd792f3071da7009b4b518e51c34e5cddaaee503",
}
LIBRARY = re.compile(r"/(bin/(av|sw)[a-z]+-\d+\.dll|lib/lib(av|sw)[a-z]+\.so\.\d+)$")


def host() -> str:
    system = {"win32": "win", "linux": "linux"}.get(sys.platform)
    machine = {"amd64": "64", "x86_64": "64", "arm64": "arm64", "aarch64": "arm64"}.get(platform.machine().lower())
    if not system or not machine:
        raise SystemExit("There is no pinned FFmpeg build for this system; install FFmpeg 9 or 8 with its package "
                         "manager (macOS: brew install ffmpeg)")
    return system + machine


def wanted(name: str, headers: bool) -> str | None:
    """Where a file of the archive goes, or None."""
    if LIBRARY.search(name) or re.fullmatch(r"[^/]+/LICENSE[^/]*", name):
        return name.rsplit("/", 1)[1]
    inside = name.split("/", 1)[1] if "/" in name else ""
    if headers and inside.startswith("include/") and ".." not in inside and inside.endswith(".h"):
        return inside
    return None


def files(payload: bytes, target: str, headers: bool):
    if target.startswith("win"):
        with ZipFile(io.BytesIO(payload)) as archive:
            for name in archive.namelist():
                if place := wanted(name, headers):
                    yield place, archive.read(name)
    else:
        with tarfile.open(fileobj=io.BytesIO(payload), mode="r:xz") as archive:
            for member in archive.getmembers():
                # `libavutil.so.61` is a link to the file with the whole version; the copy takes the short name.
                if (member.isfile() or member.issym()) and (place := wanted(member.name, headers)):
                    yield place, archive.extractfile(member).read()


def install(directory: Path, version: str, target: str, headers: bool) -> Path:
    ending = "zip" if target.startswith("win") else "tar.xz"
    url = f"{RELEASE}/ffmpeg-{BUILDS[version]}-{target}-lgpl-shared-{version}.{ending}"
    with urllib.request.urlopen(url, timeout=90) as response:
        payload = response.read(256 * 1024 * 1024)
    if hashlib.sha256(payload).hexdigest() != SHA256[version, target]:
        raise SystemExit(f"SHA256 mismatch for {url}; refusing to install")
    for place, data in files(payload, target, headers):
        path = directory / place
        if path.exists():
            if path.read_bytes() != data:
                raise SystemExit(f"Refusing to overwrite {path} (choose an empty directory)")
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as out:
            out.write(data)
    return directory.resolve()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Install the pinned FFmpeg shared libraries")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--version", choices=sorted(BUILDS), default="9.1")
    parser.add_argument("--target", choices=sorted({target for _, target in SHA256}), help="default: this computer")
    parser.add_argument("--headers", action="store_true", help="the C headers too")
    args = parser.parse_args()
    print(install(args.directory, args.version, args.target or host(), args.headers))
