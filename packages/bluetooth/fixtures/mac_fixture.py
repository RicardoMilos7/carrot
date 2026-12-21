"""Prepare and explicitly run a trusted, already authorized Mac BLE fixture."""

import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import stat
import subprocess
import uuid


BUNDLE_ID = "org.carrotlang.bluetooth.fixture"
EXECUTABLE = "carrot-bluetooth-fixture"
INFO = {
    "CFBundleIdentifier": BUNDLE_ID,
    "CFBundleExecutable": EXECUTABLE,
    "CFBundlePackageType": "APPL",
    "CFBundleName": "Carrot Bluetooth Fixture",
    "CFBundleVersion": "1",
    "NSBluetoothAlwaysUsageDescription": "Read Battery Level from the selected Bluetooth test peripheral.",
}


def peripheral_uuid(raw):
    if not raw or not re.fullmatch(r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}", raw):
        raise ValueError("supply the fixture app's CoreBluetooth peripheral UUID, not a MAC address")
    parsed = uuid.UUID(raw)
    if parsed.int == 0:
        raise ValueError("the CoreBluetooth peripheral UUID cannot be nil")
    return str(parsed)


def bundle_path(raw):
    app = Path(raw).absolute()
    if app.suffix != ".app" or app.is_symlink() or app.resolve(strict=False) != app:
        raise ValueError("choose a canonical local .app path without symbolic links")
    return app


def prepare_app(raw, compiler, profile, work, env, fixture_dir):
    if platform.system() != "Darwin":
        raise ValueError("build the signed-app fixture on a Mac")
    app = bundle_path(raw)
    app.mkdir(mode=0o700, exist_ok=False)
    contents = app / "Contents"
    native = contents / "MacOS" / EXECUTABLE
    try:
        native.parent.mkdir(parents=True)
        (contents / "Info.plist").write_bytes(plistlib.dumps(INFO))
        subprocess.run(
            [compiler, "build", "--offline", *profile, str(fixture_dir / "live_corebluetooth_gatt.ct"), "-o", str(native)],
            cwd=work, env=env, check=True, timeout=180,
        )
    except Exception:
        # This invocation created the app at an empty destination.
        shutil.rmtree(app)
        raise
    return app


def owned_entry(path, kind):
    info = path.lstat()
    if not kind(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o022:
        raise ValueError("the app must be owned by this user, with no symlink or group/other writable component")
    return info


def checked_executable(raw):
    app = bundle_path(raw)
    contents = app / "Contents"
    native = contents / "MacOS" / EXECUTABLE
    info = contents / "Info.plist"
    for folder in (app, contents, native.parent):
        owned_entry(folder, stat.S_ISDIR)
    if owned_entry(info, stat.S_ISREG).st_size > 16384:
        raise ValueError("the fixture Info.plist exceeds 16 KiB")
    metadata = plistlib.loads(info.read_bytes())
    if not isinstance(metadata, dict) or any(metadata.get(key) != value for key, value in INFO.items()):
        raise ValueError("use the app produced by --prepare-macos-app with its original Bluetooth usage description")
    if owned_entry(native, stat.S_ISREG).st_mode & 0o100 == 0:
        raise ValueError("the fixture executable must be executable by its owner")
    return app, native


def run_app(raw, peer, name, env, work):
    if platform.system() != "Darwin":
        raise ValueError("the signed-app hardware fixture runs only on macOS")
    if any(env.get(key, "").strip().lower() in {"true", "1"} for key in ("CI", "GITHUB_ACTIONS")):
        raise ValueError("the physical Mac Bluetooth check is not allowed in CI")
    if name is None:
        args = [peripheral_uuid(peer)]
    else:
        if not name or len(name.encode("utf-8")) > 248 or not name.isprintable():
            raise ValueError("supply a nonempty, printable advertised name of at most 248 UTF-8 bytes")
        args = ["--identify-exact-name", name]
    app, native = checked_executable(raw)
    # Do not let a caller's debug loader overrides change the signed code.
    clean_env = {key: value for key, value in env.items() if not key.startswith(("DYLD_", "LD_"))}
    subprocess.run(
        ["/usr/bin/codesign", "--verify", "--deep", "--strict", "-R", f'identifier "{BUNDLE_ID}"', str(app)],
        cwd=work, env=clean_env, check=True, timeout=20,
    )
    subprocess.run([str(native), *args], cwd=work, env=clean_env, check=True, timeout=60)
