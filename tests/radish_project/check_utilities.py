#!/usr/bin/env python3
"""Exercise the Radish CLI's icon, signer, clean, and completion utilities."""
import argparse
import os
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import tempfile
import zlib


def png(width, height):
    def chunk(tag, payload):
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag + payload))
    rows = (b"\x00" + bytes((237, 56, 104, 255)) * width) * height
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def check_icons(root, radish):
    (root / "square.png").write_bytes(png(32, 32))
    (root / "rectangle.png").write_bytes(png(4, 8))
    radish("icon", "square.png", "out icons")
    radish("icon", "square.png", "out icons", ok=False)
    radish("icon", "rectangle.png", "reject rectangle", ok=False)
    assert not (root / "reject rectangle").exists()
    icons = root / "out icons"
    sizes = [16, 32, 48, 64, 128, 192, 256, 512, 1024]
    for size in sizes:
        image = (icons / f"icon-{size}.png").read_bytes()
        assert image[:8] == b"\x89PNG\r\n\x1a\n"
        assert struct.unpack_from(">II", image, 16) == (size, size)
    ico = (icons / "icon.ico").read_bytes()
    entries = [n for n in sizes if n <= 256]
    assert struct.unpack_from("<HHH", ico) == (0, 1, len(entries))
    for i, size in enumerate(entries):
        axis, height, reserved, color, planes, depth, length, offset = struct.unpack_from("<BBBBHHII", ico, 6 + 16 * i)
        assert (axis or 256, height or 256, reserved, color, planes, depth) == (size, size, 0, 0, 1, 32)
        assert ico[offset:offset + length] == (icons / f"icon-{size}.png").read_bytes()
    icns = (icons / "icon.icns").read_bytes()
    assert struct.unpack_from(">4sI", icns) == (b"icns", len(icns))
    cursor = 8
    for tag, size in ((b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)):
        kind, length = struct.unpack_from(">4sI", icns, cursor)
        assert kind == tag
        assert icns[cursor + 8:cursor + length] == (icons / f"icon-{size}.png").read_bytes()
        cursor += length
    assert cursor == len(icns)


def check_signer(root, radish, require_openssl):
    tool = shutil.which("openssl")
    version = subprocess.run([tool, "version"], capture_output=True, timeout=10) if tool else None
    if not version or version.returncode or not version.stdout.startswith(b"OpenSSL 3."):
        assert not require_openssl, "OpenSSL 3.x is required for the signer smoke test"
        print("SKIP signer: OpenSSL 3.x is not installed")
        return
    (root / "artifact with spaces").write_text("disposable test artifact", encoding="utf-8")
    (root / "private").mkdir(mode=0o700)
    key = "private/test key.pem"
    public = "test public.pem"
    signature = "test artifact.sig"
    radish("signer", "generate", "--key", key)
    if os.name != "nt":
        assert stat.S_IMODE((root / key).stat().st_mode) == 0o600
    radish("signer", "generate", "--key", key, ok=False)
    radish("signer", "public", "--key", key, "--output", public)
    radish("signer", "sign", "--key", key, "--input", "artifact with spaces", "--output", signature)
    assert len((root / signature).read_bytes()) == 64
    radish("signer", "verify", "--key", public, "--input", "artifact with spaces", "--signature", signature)
    (root / "artifact with spaces").write_text("tampered", encoding="utf-8")
    radish("signer", "verify", "--key", public, "--input", "artifact with spaces", "--signature", signature, ok=False)


def check_clean(root, radish):
    (root / "radish.toml").write_text('[app]\nname = "Smoke"\n', encoding="utf-8")
    out = root / "target" / "radish" / "wasm32-browser"
    managed = out / "debug"
    unmanaged = out / "release"
    managed.mkdir(parents=True)
    unmanaged.mkdir()
    (managed / ".radish-generated").write_bytes(b"radish-output-v1\n")
    (managed / "test.wasm").write_bytes(b"artifact")
    (unmanaged / "notes.txt").write_text("keep", encoding="utf-8")
    if os.name != "nt":
        (managed / "linked").symlink_to(unmanaged, target_is_directory=True)
        radish("clean", "--project", ".", ok=False)
        assert (managed / "test.wasm").is_file()
        (managed / "linked").unlink()
    radish("clean", "--project", ".")
    assert not managed.exists()
    assert (unmanaged / "notes.txt").read_text(encoding="utf-8") == "keep"
    radish("clean", "--project", ".")


def check_completions(root, radish):
    for shell in ("bash", "zsh", "fish", "powershell"):
        payload = radish("completions", shell)
        assert b"radish" in payload and b"signer" in payload
        if shell in ("bash", "zsh") and shutil.which(shell):
            pattern = root / f"radish-completions.{shell}"
            pattern.write_bytes(payload)
            subprocess.run([shell, "-n", str(pattern)], check=True)
    radish("completions", "bad-shell", ok=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--radish", required=True, type=Path)
    parser.add_argument("--require-openssl", action="store_true")
    args = parser.parse_args()
    cli = args.radish.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="radish-utilities-") as directory:
        root = Path(directory).resolve()

        def radish(*argv, ok=True):
            result = subprocess.run([str(cli), *argv], cwd=root, capture_output=True, timeout=100)
            assert (result.returncode == 0) == ok, (argv, result.returncode, result.stdout, result.stderr)
            return result.stdout

        check_icons(root, radish)
        check_clean(root, radish)
        check_completions(root, radish)
        check_signer(root, radish, args.require_openssl)
    print("Radish icon, clean, completion and available signer checks passed")


if __name__ == "__main__":
    main()
