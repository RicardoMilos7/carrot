#!/usr/bin/env python3
"""Exercise the CLI-built native fixture on an explicitly selected emulator/simulator."""

import argparse
from io import BytesIO
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET


ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "packages" / "radish" / "examples" / "mobile-counter"
APP_ID = "org.radish.mobilefixture"
ACTIVITY = f"{APP_ID}/org.radish.host.RadishActivity"
ANDROID_DUMP = "/sdcard/radish-mobile-smoke.xml"
RENDER_READY = re.compile(r"Radish mobile ready \((OpenGL ES|Metal|software|CoreGraphics)\)")


def run(*argv, timeout=30, **options):
    return subprocess.run(argv, check=True, timeout=timeout, **options)


def read(*argv, timeout=30):
    return run(*argv, timeout=timeout, stdout=subprocess.PIPE).stdout


def until(what, probe, seconds=45):
    deadline = time.monotonic() + seconds
    last_error = None
    while time.monotonic() < deadline:
        try:
            result = probe()
            if result:
                return result
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired, ET.ParseError) as error:
            last_error = error
        time.sleep(0.5)
    raise RuntimeError(f"Timed out waiting for {what}; last command error: {last_error}")


def check_png(data):
    if len(data) < 24 or data[:16] != b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR":
        raise RuntimeError("The device did not return a PNG screenshot")
    width, height = struct.unpack_from(">II", data, 16)
    if min(width, height) < 200:
        raise RuntimeError(f"Unexpected screenshot dimensions {width} x {height}")
    return width, height


def android_bounds(xml, label, widget_class=None):
    for node in ET.fromstring(xml).iter("node"):
        if widget_class is not None and node.get("class") != widget_class:
            continue
        if node.get("text") != label and node.get("content-desc") != label:
            continue
        coords = re.fullmatch(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", node.get("bounds", ""))
        if coords:
            left, top, right, bottom = map(int, coords.groups())
            if right > left and bottom > top:
                return left, top, right, bottom
    return None


def rendered_changes(before, after, rect):
    # Compare only the count's accessibility rectangle, not unrelated paint
    # (status bar clock, ripple on the button, keyboard or navigation bars).
    from PIL import Image, ImageChops

    first = Image.open(BytesIO(before)).convert("RGB")
    second = Image.open(BytesIO(after)).convert("RGB")
    left, top, right, bottom = rect
    width, height = first.size
    if first.size != second.size or not (0 <= left < right <= width and 0 <= top < bottom <= height):
        return False
    return ImageChops.difference(first.crop(rect), second.crop(rect)).getbbox() is not None


def android(args, project):
    if not re.fullmatch(r"emulator-\d+", args.device):
        raise SystemExit("The automated rotation/input test requires an Android emulator serial")

    def adb(*argv, timeout=30):
        return run("adb", "-s", args.device, *argv, timeout=timeout)

    def capture(*argv, timeout=30):
        return read("adb", "-s", args.device, *argv, timeout=timeout)

    def xml():
        adb("shell", "rm", "-f", ANDROID_DUMP)
        capture("shell", "uiautomator", "dump", ANDROID_DUMP, timeout=15)
        tree = capture("shell", "cat", ANDROID_DUMP)
        (args.output / "android-ui.xml").write_bytes(tree)
        return tree

    def bounds(label, widget_class=None):
        return until(f"accessibility node {label!r}", lambda: android_bounds(xml(), label, widget_class))

    def tap(rect):
        left, top, right, bottom = rect
        adb("shell", "input", "tap", str((left + right) // 2), str((top + bottom) // 2))

    def screenshot(name):
        data = capture("exec-out", "screencap", "-p")
        check_png(data)
        (args.output / f"{name}.png").write_bytes(data)
        return data

    sdk = capture("shell", "getprop", "ro.build.version.sdk").strip()
    if not sdk.isdigit() or int(sdk) < 29:
        raise RuntimeError(f"Radish needs Android 10 (API 29) or newer; emulator reported {sdk!r}")
    adb("shell", "settings", "put", "system", "accelerometer_rotation", "0")
    adb("shell", "settings", "put", "system", "user_rotation", "0")
    adb("shell", "wm", "dismiss-keyguard")
    # Only the dedicated test emulator is touched. Clear stale events from a
    # previous instance of this fixture so a new launch can't pass on old logs.
    adb("shell", "am", "force-stop", APP_ID)
    adb("logcat", "-c")
    run(args.radish, "dev", "--project", project, "--target", "android-emulator",
        "--device", args.device, timeout=720)
    try:
        if args.android_build_tools is not None:
            apk = project / "target/radish/x86_64-linux-android/debug/mobile-counter.apk"
            run(sys.executable, ROOT / "packages/radish-cli/tests/check_android_apk.py", apk,
                "--build-tools", args.android_build_tools, "--application-id", APP_ID,
                "--abi", "x86_64", "--library", "libradish_host.so")
        log_args = ("logcat", "-d", "-s", "RadishMobile:*")
        ready = until("the native Android host's first frame",
                      lambda: RENDER_READY.search(capture(*log_args).decode(errors="replace")))
        if args.require_gpu and ready[1] != "OpenGL ES":
            raise RuntimeError(f"Android test requires OpenGL ES presentation, got {ready[1]}")
        count = bounds("Count: 0")
        before = screenshot("android-before")
        tap(bounds("Increment"))
        bounds("Count: 1")
        def updated_pixels():
            after = capture("exec-out", "screencap", "-p")
            return after if rendered_changes(before, after, count) else None

        after = until("the drawn count pixels to change", updated_pixels)
        (args.output / "android-incremented.png").write_bytes(after)

        edit_text = "android.widget.EditText"
        tap(bounds("Guest name", edit_text))
        adb("shell", "input", "text", "Radish")
        bounds("Radish", edit_text)
        bounds("Name: Radish")
        screenshot("android-form")
        # Hide the input method and confirm the same model survives backgrounding
        # and a real surface resize. Deliberately do not force-stop the app here.
        adb("shell", "input", "keyevent", "KEYCODE_BACK")
        bounds("Count: 1")
        adb("shell", "input", "keyevent", "KEYCODE_HOME")
        def launcher_focused():
            info = capture("shell", "dumpsys", "window").decode(errors="replace")
            return any("mCurrentFocus" in line and "Window{" in line and APP_ID not in line
                       for line in info.splitlines())

        until("Android to leave the app", launcher_focused)
        adb("shell", "am", "start", "-n", ACTIVITY)
        bounds("Name: Radish")
        adb("shell", "settings", "put", "system", "user_rotation", "1")
        def landscape():
            width, height = check_png(capture("exec-out", "screencap", "-p"))
            return width > height

        until("surface to rotate into landscape", landscape)
        bounds("Count: 1")
        bounds("Name: Radish")
        screenshot("android-landscape")
        print(f"PASS Android Emulator: {ready[1]}, changed pixels, touch, editor, background/restore, rotation")
    finally:
        (args.output / "android.log").write_bytes(capture("logcat", "-d", "-t", "600"))
        adb("shell", "settings", "put", "system", "user_rotation", "0")


def ios(args, project):
    sim = ("xcrun", "simctl")
    run(args.radish, "build", "--project", project, "--target", "ios-simulator", timeout=720)
    app = project / "target/radish/aarch64-apple-ios-sim/debug/mobile-counter.app"
    if not app.is_dir():
        raise RuntimeError(f"Radish did not emit an iOS Simulator bundle at {app}")
    run(*sim, "install", args.device, app, timeout=60)
    env = {**os.environ, "SIMCTL_CHILD_RADISH_MOBILE_SMOKE": "1"}
    path = args.output / "ios.log"
    with path.open("wb") as log:
        proc = subprocess.Popen(
            (*sim, "launch", "--terminate-running-process", "--console-pty", args.device, APP_ID),
            stdout=log, stderr=subprocess.STDOUT, env=env,
        )
        try:
            def report():
                contents = path.read_text(errors="replace")
                if proc.poll() is not None:
                    raise RuntimeError(f"Simulator app exited before verification: {contents}")
                return RENDER_READY.search(contents)

            ready = until("the native iOS host's first frame", report, seconds=90)
            if args.require_gpu and ready[1] != "Metal":
                raise RuntimeError(f"iOS test requires Metal presentation, got {ready[1]}")
            image = args.output / "ios-counter.png"
            run(*sim, "io", args.device, "screenshot", image)
            check_png(image.read_bytes())
            print(f"PASS iOS Simulator: CLI bundle, install, launch, native {ready[1]} frame")
        finally:
            subprocess.run((*sim, "terminate", args.device, APP_ID), timeout=30, check=False)
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=("android", "ios"))
    parser.add_argument("--radish", default=os.environ.get("RADISH", "radish"))
    parser.add_argument("--device", required=True, help="booted emulator serial or simulator UUID")
    parser.add_argument("--output", required=True, type=Path, help="directory for screenshots and host logs")
    parser.add_argument("--android-build-tools", type=Path, help="audit the emulator APK using these SDK tools")
    parser.add_argument("--require-gpu", action="store_true", help="reject the host's software fallback")
    args = parser.parse_args()
    if args.platform != "android" and args.android_build_tools is not None:
        parser.error("--android-build-tools applies only to Android")
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="radish-mobile-smoke-") as work:
        project = Path(work) / "fixture"
        # Include only authored inputs. Do not copy stale output/cache trees
        # from a developer's checkout of the example.
        project.mkdir()
        shutil.copytree(FIXTURE / "src", project / "src")
        for manifest in ("carrot.toml", "radish.toml"):
            shutil.copyfile(FIXTURE / manifest, project / manifest)
        (android if args.platform == "android" else ios)(args, project)


if __name__ == "__main__":
    main()
