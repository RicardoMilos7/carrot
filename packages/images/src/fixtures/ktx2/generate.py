"""Regenerate the original 4x4 tests with Khronos KTX-Software 4.4.2.

Usage: python3 generate.py [/path/to/ktx]
The KTX CLI is used only to generate fixtures, never by the package.
"""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import zlib

OUT = Path(__file__).resolve().parent
KTX = sys.argv[1] if len(sys.argv) > 1 else "ktx"


def run(*args):
    subprocess.run([KTX, *map(str, args)], check=True)


def chunk(tag, data):
    return struct.pack("!I", len(data)) + tag + data + struct.pack("!I", zlib.crc32(tag + data))


def rgba_rows():
    return [
        b"".join(bytes((24 + 18 * x, 36 + 19 * y, 156 + 10 * (x + y), 40 if x < 2 else 220)) for x in range(4))
        for y in range(4)
    ]


def write_source():
    rows = rgba_rows()
    digest = (
        bytes.fromhex("89504e470d0a1a0a")
        + chunk(b"IHDR", struct.pack("!2I5B", 4, 4, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"".join(b"\x00" + row for row in rows)))
        + chunk(b"IEND", b"")
    )
    (OUT / "fixture.png").write_bytes(digest)
    (OUT / "expected.rgba").write_bytes(b"".join(rows))


def build():
    write_source()
    srgb = ["--format", "R8G8B8A8_SRGB", "--assign-tf", "srgb", "--assign-primaries", "bt709"]
    linear = ["--format", "R8G8B8A8_UNORM", "--assign-tf", "linear", "--assign-primaries", "none"]
    color_modes = [
        ("rgba-mips", srgb, ["--generate-mipmap"]),
        ("etc1s-color", srgb, ["--generate-mipmap", "--encode", "basis-lz", "--threads", "1"]),
        ("uastc-data", linear, ["--generate-mipmap", "--encode", "uastc", "--threads", "1", "--zstd", "9"]),
        ("uastc-raw", linear, ["--encode", "uastc", "--threads", "1"]),
    ]
    for name, fmt, options in color_modes:
        run("create", *fmt, *options, OUT / "fixture.png", OUT / f"{name}.ktx2")
    for option, name in [("--zlib", "zlib"), ("--zstd", "zstd")]:
        run("deflate", option, 6 if name == "zlib" else 3, OUT / "rgba-mips.ktx2", OUT / f"rgba-{name}.ktx2")
    with tempfile.TemporaryDirectory() as work:
        temp = Path(work)
        source = temp / "texels.bgra"
        source.write_bytes(bytes((1, 2, 3, 10, 4, 5, 6, 20, 7, 8, 9, 30, 11, 12, 13, 40)))
        run(
            "create", "--raw", "--width", 2, "--height", 2, "--format", "B8G8R8A8_UNORM",
            "--assign-texcoord-origin", "bottom-left", "--swizzle", "bgra", source, OUT / "bgra-orientation.ktx2",
        )
        for name in ("etc1s-color", "uastc-data", "uastc-raw"):
            decoded = temp / "transcoded.ktx2"
            run("transcode", "--target", "rgba8", OUT / f"{name}.ktx2", decoded)
            data = decoded.read_bytes()
            count = struct.unpack_from("<I", data, 40)[0]
            mips = []
            for level in range(count):
                offset, size, expanded = struct.unpack_from("<3Q", data, 80 + level * 24)
                assert size == expanded
                mips.append(data[offset : offset + size])
            (OUT / f"{name}.rgba").write_bytes(b"".join(mips))
    for texture in OUT.glob("*.ktx2"):
        run("validate", texture)


if __name__ == "__main__":
    build()
