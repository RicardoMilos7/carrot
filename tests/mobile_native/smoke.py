#!/usr/bin/env python3
"""Run the native GPU and audio packages on an Android emulator or an iOS Simulator.

  smoke.py link    --target T --provider FILE   link the app for one triple, simulator or device
  smoke.py android --target T --provider FILE   package, install and drive it on an emulator
  smoke.py ios     --provider FILE              bundle, install and drive it in a simulator

The provider is what `packages/gpu/tools/provider.py --target T DIR` installs.
What a person has to see or hear on a physical device is listed in spec/gpu-backends.md and spec/audio.md.
"""

import argparse
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import time
import zipfile
import zlib

HERE = Path(__file__).resolve().parent
APP_ID = "org.carrot.nativesmoke"
ANDROID = {"aarch64-linux-android": "arm64-v8a", "x86_64-linux-android": "x86_64"}
IOS = {"aarch64-apple-ios": ("iphoneos", "arm64-apple-ios15.0"),
       "aarch64-apple-ios-sim": ("iphonesimulator", "arm64-apple-ios15.0-simulator")}
IOS_FRAMEWORKS = ("AVFoundation", "AudioToolbox", "CoreAudio", "CoreFoundation", "CoreGraphics", "Foundation",
                  "IOSurface", "Metal", "QuartzCore", "UIKit")
TONE_FRAMES = 72000


def run(*argv, timeout=60, **options):
    return subprocess.run([str(a) for a in argv], check=True, timeout=timeout, **options)


def read(*argv, timeout=60):
    return run(*argv, timeout=timeout, stdout=subprocess.PIPE).stdout


# --- What the app reported -------------------------------------------------------------------------------------------


def smoke_lines(text):
    """The app's own lines, from a console or from `logcat -v raw`."""
    return [line.strip().removeprefix("SMOKE ") for line in text.splitlines() if line.strip()]


def fail_on_report(lines):
    failures = [line for line in lines if line.startswith("FAIL")]
    if failures:
        raise SystemExit("The app reported a failure:\n" + "\n".join(failures))


def sizes(lines, what):
    """(surface, width, height) of every `what` line."""
    pattern = re.compile(re.escape(what) + r" surface=(\d+) size=(\d+)x(\d+)")
    return [tuple(map(int, match.groups())) for match in map(pattern.fullmatch, lines) if match]


def after(lines, mark):
    """The lines after the last `mark`; none before it was reported."""
    for index in range(len(lines) - 1, -1, -1):
        if lines[index].startswith(mark):
            return lines[index + 1:]
    return []


def check_start(lines, backends, audio):
    """The device and stream are the platform's own, and capture is refused without the permission."""
    gpu = next((m for m in (re.match(r"gpu open backend=(\w+) software=(\w+)", l) for l in lines) if m), None)
    if gpu is None or gpu[1] not in backends:
        raise SystemExit(f"Expected a GPU backend out of {backends}, got {gpu and gpu[0]}")
    if f"audio open backend={audio}" not in lines:
        raise SystemExit(f"Expected the {audio} audio backend: {lines}")
    if not any(line.startswith("capture refused") for line in lines):
        raise SystemExit(f"Capture without the permission must be refused: {lines}")
    return gpu[1]


# --- Pixels ----------------------------------------------------------------------------------------------------------


def png_pixels(data):
    """(width, height, pixel) of a non-interlaced RGB or RGBA image, where pixel(x, y) is 8-bit RGB."""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG image")
    at, packed, header = 8, bytearray(), None
    while at + 8 <= len(data):
        size, kind = struct.unpack_from(">I4s", data, at)
        body = data[at + 8:at + 8 + size]
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            packed += body
        at += size + 12
    if header is None:
        raise ValueError("the image has no header")
    width, height, depth, color, _, _, interlace = header
    if depth not in (8, 16) or color not in (2, 6) or interlace:
        raise ValueError(f"unsupported PNG: depth {depth}, color {color}, interlace {interlace}")
    step = (3 if color == 2 else 4) * depth // 8
    stride = width * step
    raw = zlib.decompress(bytes(packed))
    rows, above = [], bytearray(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        if kind == 2:
            row = bytearray((a + b) & 255 for a, b in zip(row, above))
        elif kind:
            for x in range(stride):
                left = row[x - step] if x >= step else 0
                up = above[x]
                corner = above[x - step] if x >= step else 0
                if kind == 1:
                    guess = left
                elif kind == 3:
                    guess = (left + up) // 2
                elif kind == 4:
                    p = left + up - corner
                    guess = min((left, up, corner), key=lambda c: abs(p - c))
                else:
                    raise ValueError(f"unknown PNG filter {kind}")
                row[x] = (row[x] + guess) & 255
        rows.append(row)
        above = row

    def pixel(x, y):
        at = x * step
        return tuple(rows[y][at + channel * depth // 8] for channel in range(3))

    return width, height, pixel


def is_triangle(rgb):
    r, g, b = rgb
    return r > 170 and 100 < g < 220 and b < 130 and r > g > b


def is_background(rgb):
    r, g, b = rgb
    return b > 60 and b > g > r and b > r + 40


def shows_triangle(image):
    """Whether the picture is the app's: an orange triangle in the middle of a dark blue window."""
    width, height, pixel = png_pixels(image)
    inside = [pixel(width // 2, height * y // 100) for y in (45, 55, 65)]
    outside = [pixel(width * x // 100, height * 30 // 100) for x in (14, 25, 75, 86)]
    return all(map(is_triangle, inside)) and all(map(is_background, outside))


def until(what, probe, seconds=60):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(1)
    raise SystemExit(f"Timed out waiting for {what}")


# --- Building --------------------------------------------------------------------------------------------------------


def archive(args, triple, work, ar):
    out = work / "libapp.a"
    run(args.carrot, "build", "--lib", HERE / "app.ct", "--target", triple, "-o", out,
        timeout=600, env={**os.environ, "CARROT_AR": str(ar)})
    return out


def link_android(args, triple, work):
    """The app's library directory, as an APK holds it."""
    bin_dir = args.ndk_bin
    library = work / "lib" / ANDROID[triple]
    library.mkdir(parents=True)
    app = archive(args, triple, work, bin_dir / "llvm-ar")
    run(bin_dir / "clang", f"--target={triple}29", "-std=c11", "-O2", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared",
        "-Wl,--no-undefined,-z,max-page-size=16384", HERE / "android/host.c", app,
        "-landroid", "-llog", "-lm", "-ldl", "-o", library / "libsmoke.so", timeout=300)
    shutil.copyfile(args.provider, library / "libwgpu_native.so")
    return library


def link_ios(args, triple, work):
    """The app's executable. An app cannot carry a loose dylib, so the provider is linked into it."""
    sdk, abi = IOS[triple]
    find = lambda *query: read("xcrun", "--sdk", sdk, *query, timeout=300).decode().strip()
    executable = work / "NativeSmoke"
    frameworks = [word for name in IOS_FRAMEWORKS for word in ("-framework", name)]
    app = archive(args, triple, work, find("--find", "ar"))
    run(find("--find", "clang"), f"--target={abi}", "-isysroot", find("--show-sdk-path"), "-fobjc-arc", "-O2",
        "-Wall", "-Wextra", "-Werror", HERE / "ios/main.m", app, "-force_load", args.provider,
        "-Wl,-export_dynamic", *frameworks, "-o", executable, timeout=300)
    return executable


def package_android(args, triple, work):
    link_android(args, triple, work)
    tools = args.build_tools
    base, aligned, signed, key = (work / name for name in ("base.apk", "aligned.apk", "smoke.apk", "debug.jks"))
    run(tools / "aapt2", "link", "-I", args.android_jar, "--manifest", HERE / "android/AndroidManifest.xml", "-o", base)
    with zipfile.ZipFile(base, "a", zipfile.ZIP_STORED) as apk:
        for path in sorted((work / "lib").rglob("*.so")):
            apk.write(path, path.relative_to(work).as_posix())
    run(tools / "zipalign", "-P", "16", "-f", "4", base, aligned)
    # A throwaway key: the APK is installed on a test emulator and never published.
    run("keytool", "-genkeypair", "-keystore", key, "-storepass", "android", "-keypass", "android", "-alias", "smoke",
        "-keyalg", "RSA", "-keysize", "2048", "-validity", "30", "-dname", "CN=Carrot smoke",
        stderr=subprocess.DEVNULL)
    run(tools / "apksigner", "sign", "--ks", key, "--ks-pass", "pass:android", "--out", signed, aligned)
    return signed


# --- Driving ---------------------------------------------------------------------------------------------------------


def android(args, work):
    if not re.fullmatch(r"emulator-\d+", args.device or ""):
        raise SystemExit("The automated check rotates and restarts the device: name an emulator serial with --device")
    adb = lambda *argv, timeout=60: read("adb", "-s", args.device, *argv, timeout=timeout)
    signed = package_android(args, args.target, work)
    # Another app's leftovers must not decide the result; the emulator belongs to this check.
    adb("install", "-r", signed, timeout=300)
    adb("shell", "wm", "user-rotation", "lock", "0")
    adb("logcat", "-c")

    def lines():
        text = adb("logcat", "-d", "-v", "raw", "-s", "CarrotSmoke:*").decode(errors="replace")
        (args.output / "android-smoke.log").write_text(text, encoding="utf-8")
        found = [line for line in smoke_lines(text) if not line.startswith("--------- ")]
        fail_on_report(found)
        return found

    def picture(name):
        def probe():
            image = adb("exec-out", "screencap", "-p")
            (args.output / f"{name}.png").write_bytes(image)
            return shows_triangle(image)

        until(f"the triangle on screen ({name})", probe, 90)

    presented = lambda: sizes(lines(), "presented")
    activity = f"{APP_ID}/android.app.NativeActivity"
    try:
        adb("shell", "am", "start", "-W", "-n", activity)
        first = until("the first frames", presented, 180)[0]
        if first[1] >= first[2]:
            raise SystemExit(f"Expected a portrait window, got {first}")
        backend = check_start(lines(), ("Vulkan", "GL"), "AAudio")
        picture("android-portrait")
        until("the whole tone to play", lambda: f"audio played frames={TONE_FRAMES} lost=false" in lines(), 60)

        adb("shell", "wm", "user-rotation", "lock", "1")
        until("the window to be resized to landscape",
              lambda: any(w > h for _, w, h in sizes(lines(), "resized") + sizes(lines(), "attached")))
        until("frames in landscape", lambda: any(w > h for _, w, h in presented()))
        picture("android-landscape")

        adb("shell", "input", "keyevent", "KEYCODE_HOME")
        until("the app to let go of its window and hold its audio",
              lambda: "audio held" in lines() and sizes(lines(), "detached"))
        gone = sizes(lines(), "detached")[-1][0]
        adb("shell", "am", "start", "-W", "-n", activity)
        until("frames after the app came back", lambda: any(surface > gone for surface, _, _ in presented()))
        if not any(line == "audio released" for line in after(lines(), "audio held")):
            raise SystemExit("Audio must be released when the app comes back")
        until("frames from the replaced device", lambda: sizes(after(lines(), "rebuilt"), "presented"))
        picture("android-restored")
        print(f"PASS Android {args.target}: {backend} triangle, rotation, pause/resume, device recreation, AAudio tone")
    finally:
        # An emulator that ended must not hide the failure that ended it.
        try:
            (args.output / "android-full.log").write_bytes(adb("logcat", "-d", "-t", "800", timeout=20))
            adb("shell", "am", "force-stop", APP_ID)
            adb("shell", "wm", "user-rotation", "free")
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
            print(f"Could not clean up on the emulator: {error}")


def ios(args, work):
    if not args.device:
        raise SystemExit("Name a simulator UUID with --device")
    executable = link_ios(args, "aarch64-apple-ios-sim", work)
    bundle = work / "NativeSmoke.app"
    bundle.mkdir()
    shutil.move(executable, bundle / "NativeSmoke")
    shutil.copyfile(HERE / "ios/Info.plist", bundle / "Info.plist")
    run("codesign", "--force", "--sign", "-", bundle)
    simctl = ("xcrun", "simctl")
    # A hosted runner is busy for minutes after a cold boot, so these commands get generous limits.
    run(*simctl, "bootstatus", args.device, "-b", timeout=300)
    run(*simctl, "install", args.device, bundle, timeout=300)
    log = args.output / "ios-smoke.log"
    with log.open("wb") as out:
        app = subprocess.Popen((*simctl, "launch", "--terminate-running-process", "--console-pty", args.device, APP_ID),
                               stdout=out, stderr=subprocess.STDOUT)

    def lines():
        text = log.read_text(encoding="utf-8", errors="replace")
        found = [line[6:] for line in map(str.strip, text.splitlines()) if line.startswith("SMOKE ")]
        fail_on_report(found)
        if app.poll() is not None:
            raise SystemExit(f"The app exited early:\n{text}")
        return found

    def picture(name):
        def probe():
            image = args.output / f"{name}.png"
            run(*simctl, "io", args.device, "screenshot", image, timeout=180)
            return shows_triangle(image.read_bytes())

        until(f"the triangle on screen ({name})", probe, 180)

    try:
        until("the first frames", lambda: sizes(lines(), "presented"), 180)
        backend = check_start(lines(), ("Metal",), "CoreAudio")
        until("the interruption to end", lambda: "session resumed" in lines())
        if "session interrupted" not in lines():
            raise SystemExit("An AVAudioSession interruption must hold the audio")
        until("the whole tone to play", lambda: f"audio played frames={TONE_FRAMES} lost=false" in lines())
        full = sizes(lines(), "attached")[0]
        until("frames at half the size",
              lambda: any((w, h) == (full[1] // 2, full[2] // 2) for _, w, h in sizes(lines(), "presented")))
        until("frames from the replaced device", lambda: sizes(after(lines(), "rebuilt"), "presented"))
        picture("ios-foreground")

        # Opening another app is what puts this one in the background.
        run(*simctl, "launch", args.device, "com.apple.Preferences", timeout=180)
        until("the app to suspend its surface and hold its audio",
              lambda: "audio held" in lines() and any(w == 0 for _, w, _ in sizes(lines(), "resized")))
        run(*simctl, "launch", args.device, APP_ID, timeout=180)
        until("frames after the app came back", lambda: sizes(after(lines(), "audio released"), "presented"), 120)
        picture("ios-restored")
        print(f"PASS iOS Simulator: {backend} triangle, resize, background/foreground, device recreation, "
              "CoreAudio tone, audio session interruption")
    finally:
        subprocess.run((*simctl, "terminate", args.device, APP_ID), timeout=60, check=False)
        app.kill()
        app.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("command", choices=("link", "android", "ios"))
    parser.add_argument("--carrot", type=Path, default=os.environ.get("CARROT"), help="the compiler ($CARROT)")
    parser.add_argument("--target", choices=(*ANDROID, *IOS))
    parser.add_argument("--provider", type=Path, required=True, help="libwgpu_native for the target")
    parser.add_argument("--device", help="emulator serial or simulator UUID")
    parser.add_argument("--output", type=Path, help="directory for logs and screenshots")
    parser.add_argument("--ndk-bin", type=Path, help="the NDK's LLVM bin directory")
    parser.add_argument("--build-tools", type=Path, help="Android SDK build tools")
    parser.add_argument("--android-jar", type=Path, help="android.jar of the platform to link against")
    args = parser.parse_args()
    if not args.carrot:
        parser.error("--carrot or $CARROT must name the compiler")
    args.carrot, args.provider = args.carrot.resolve(), args.provider.resolve()
    target = args.target or ("aarch64-apple-ios-sim" if args.command == "ios" else None)
    if target is None or (args.command == "android") > (target in ANDROID) or (args.command == "ios") > (target in IOS):
        parser.error(f"{args.command} needs a --target of its platform")
    if target in ANDROID and not args.ndk_bin:
        parser.error("Android needs --ndk-bin")
    if args.command == "android" and not (args.build_tools and args.android_jar):
        parser.error("android needs --build-tools and --android-jar")
    if args.command != "link":
        if not args.output:
            parser.error(f"{args.command} needs --output")
        args.output = args.output.resolve()
        args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="carrot-native-smoke-") as directory:
        work = Path(directory)
        if args.command == "link":
            made = (link_android if target in ANDROID else link_ios)(args, target, work)
            print(f"PASS {target}: linked {made.name} with the GPU provider")
        else:
            (android if args.command == "android" else ios)(args, work)


if __name__ == "__main__":
    main()
