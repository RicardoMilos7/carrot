"""Compare the native cpu package with the host OS, and check off-target instructions."""
import argparse
import ctypes
import os
from pathlib import Path
import platform
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SUFFIX = ".exe" if os.name == "nt" else ""
X86_NAMES = {"amd64", "x86_64"}
X86_FLAGS = {
    "Sse2": "sse2", "Sse3": "pni", "Ssse3": "ssse3", "Sse41": "sse4_1",
    "Sse42": "sse4_2", "Popcnt": "popcnt", "Avx": "avx", "Avx2": "avx2",
    "Fma": "fma", "Bmi1": "bmi1", "Bmi2": "bmi2", "Avx512F": "avx512f",
    "Avx512Bw": "avx512bw", "Avx512Dq": "avx512dq", "Avx512Vl": "avx512vl",
    "Avx512Vnni": "avx512_vnni", "Aes": "aes", "Pclmulqdq": "pclmulqdq",
    "Sha": "sha_ni", "Rdrand": "rdrand", "Rdseed": "rdseed",
}


def run(argv, env, *, checked=True):
    return subprocess.run(
        list(map(str, argv)), cwd=ROOT, env=env, text=True, capture_output=True,
        encoding="utf-8", timeout=180, check=checked,
    )


def parse_report(text):
    report = {}
    features = set()
    for line in text.splitlines():
        key, value = line.split("=", 1)
        if key == "feature":
            assert value not in features, value
            features.add(value)
        else:
            report[key] = value
    for key in ("logical", "online", "physical", "family", "model", "stepping", "arm_implementer", "arm_part"):
        report[key] = int(report[key])
    assert report["logical"] >= 1, report
    if report["online"] and report["physical"]:
        assert report["online"] >= report["physical"], report
    return report, features


def verify_linux(report, features, is_x86):
    cpu = Path("/proc/cpuinfo").read_text()
    pairs = [line.split(":", 1) for line in cpu.splitlines() if ":" in line]
    if is_x86:
        sets = [set(value.split()) for key, value in pairs if key.strip() == "flags"]
        assert sets, "x86 Linux provides no CPU flags"
        common = set.intersection(*sets)
        for capability in features:
            flag = X86_FLAGS[capability]
            aliases = {"pni": "sse3", "avx512_vnni": "avx512vnni"}
            assert flag in common or aliases.get(flag) in common, (capability, common)
        for label, key in [
            ("vendor_id", "vendor"), ("model name", "brand"),
            ("cpu family", "family"), ("model", "model"), ("stepping", "stepping"),
        ]:
            wanted = next(value.strip() for name, value in pairs if name.strip() == label)
            assert str(report[key]) == wanted, (key, report[key], wanted)
    else:
        # Compare the advertised ARM process capabilities against the host
        # ELF auxiliary vector. The native script runs in the same CPU mode
        # as the built probe, unlike a cross-target compilation.
        aux = ctypes.CDLL(None).getauxval
        aux.argtypes = [ctypes.c_ulong]
        aux.restype = ctypes.c_ulong
        hwcap = aux(16)
        hwcap2 = aux(26)
        by_bit = {
            "Aes": 3, "Pmull": 4, "Sha1": 5, "Sha2": 6, "Crc32": 7,
            "Lse": 8, "Sha3": 17, "DotProduct": 20, "Sha512": 21, "Sve": 22,
        }
        wanted = {"Neon"} | {feature for feature, bit in by_bit.items() if hwcap & (1 << bit)}
        if hwcap & 0x600 == 0x600:
            wanted.add("Fp16")
        if "Sve" in wanted and hwcap2 & 2:
            wanted.add("Sve2")
        assert features == wanted, (features, wanted, hex(hwcap), hex(hwcap2))
        for label, field in (("CPU implementer", "arm_implementer"), ("CPU part", "arm_part")):
            value = next((value.strip() for key, value in pairs if key.strip() == label), None)
            if value is not None and value.startswith("0x"):
                assert report[field] == int(value, 16), (field, report[field], value)
    online = Path("/sys/devices/system/cpu/online")
    if online.is_file():
        groups = [part.split("-") for part in online.read_text().strip().split(",")]
        wanted = sum(int(part[-1]) - int(part[0]) + 1 for part in groups)
        assert report["online"] == wanted, (report, wanted)


def verify_macos(report, features, is_x86, env):
    for key, selector in (("online", "hw.logicalcpu"), ("physical", "hw.physicalcpu")):
        wanted = int(run(["sysctl", "-n", selector], env).stdout.strip())
        assert report[key] == wanted, (key, report[key], wanted)
    if is_x86:
        for key in ("vendor", "family", "model", "stepping"):
            thought = run(["sysctl", "-n", f"machdep.cpu.{key}"], env).stdout.strip()
            assert str(report[key]) == thought, (key, report[key], thought)
    else:
        selectors = {
            "Aes": ("hw.optional.arm.FEAT_AES",),
            "Pmull": ("hw.optional.arm.FEAT_PMULL",),
            "Sha1": ("hw.optional.arm.FEAT_SHA1",),
            "Sha2": ("hw.optional.arm.FEAT_SHA256",),
            "Sha3": ("hw.optional.arm.FEAT_SHA3", "hw.optional.armv8_2_sha3"),
            "Sha512": ("hw.optional.arm.FEAT_SHA512", "hw.optional.armv8_2_sha512"),
            "Crc32": ("hw.optional.armv8_crc32",),
            "Lse": ("hw.optional.arm.FEAT_LSE", "hw.optional.armv8_1_atomics"),
            "DotProduct": ("hw.optional.arm.FEAT_DotProd",),
            "Fp16": ("hw.optional.arm.FEAT_FP16", "hw.optional.neon_fp16"),
            "Sve": ("hw.optional.arm.FEAT_SVE",),
            "Sve2": ("hw.optional.arm.FEAT_SVE2",),
        }
        for feature, names in selectors.items():
            wanted = False
            for name in names:
                value = run(["sysctl", "-n", name], env, checked=False)
                if value.returncode == 0 and value.stdout.strip().isdigit():
                    wanted = value.stdout.strip() == "1"
                    break
            assert (feature in features) == wanted, (feature, features, names)


def verify_windows(report, features, is_x86):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    total = kernel.GetActiveProcessorCount
    total.argtypes = [ctypes.c_ushort]
    total.restype = ctypes.c_uint
    wanted = total(0xFFFF)
    assert wanted and report["online"] == wanted, (report, wanted)
    feature_present = kernel.IsProcessorFeaturePresent
    feature_present.argtypes = [ctypes.c_uint]
    feature_present.restype = ctypes.c_int
    if is_x86:
        assert report["vendor"], report
        numbers = {"Sse3": 13, "Ssse3": 36, "Sse41": 37, "Sse42": 38, "Avx": 39, "Avx2": 40}
        for feature, value in numbers.items():
            if feature_present(value):
                assert feature in features, (feature, features)
    else:
        import winreg

        key_path = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
        try:
            with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, key_path) as key:
                for field, name in (("vendor", "VendorIdentifier"), ("brand", "ProcessorNameString")):
                    try:
                        value, kind = winreg.QueryValueEx(key, name)
                    except OSError:
                        continue
                    if kind == winreg.REG_SZ and value.strip() and all(ord(c) >= 32 and ord(c) != 127 for c in value):
                        assert report[field] == value.strip(), (field, report[field], value)
        except OSError:
            pass  # Some ARM firmware exposes no per-processor identity strings.
        numbers = {
            "Aes": 30, "Sha1": 30, "Sha2": 30, "Crc32": 31, "Lse": 34, "DotProduct": 43,
            "Sve": 46, "Sve2": 47, "Sha3": 64, "Sha512": 65, "Fp16": 67,
        }
        for feature, value in numbers.items():
            assert (feature in features) == bool(feature_present(value)), (feature, features)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / f"carrot{SUFFIX}")
    args = parser.parse_args()
    carrot = args.carrot.resolve()
    system = platform.system()
    is_x86 = platform.machine().lower() in X86_NAMES
    with tempfile.TemporaryDirectory(prefix="carrot-cpu-") as directory:
        probe = Path(directory) / f"probe{SUFFIX}"
        env = os.environ | {
            "CARROT_PACKAGES": str(ROOT / "packages"), "CARROT_TARGET_DIR": str(Path(directory) / "target"),
        }
        built = run([carrot, "build", "--offline", ROOT / "tests/cpu/probe.ct", "-o", probe], env, checked=False)
        assert built.returncode == 0, built.stderr
        report, features = parse_report(run([probe], env).stdout)
        assert ("Sse2" if is_x86 else "Neon") in features, features
        if system == "Linux":
            verify_linux(report, features, is_x86)
        elif system == "Darwin":
            verify_macos(report, features, is_x86, env)
        elif system == "Windows":
            verify_windows(report, features, is_x86)
        else:
            raise AssertionError(f"unrecognized host OS: {system}")

        # The same source must reject both raw operations for AArch64 even
        # on an x86 CI host. Check the kernel-backed package separately.
        source = ROOT / "tests/cpu/x86-only.ct"
        target = {
            "Linux": "aarch64-unknown-linux-gnu",
            "Darwin": "aarch64-apple-darwin",
            "Windows": "aarch64-pc-windows-msvc",
        }[system]
        refused = run([carrot, "check", "--offline", "--target", target, source], env, checked=False)
        assert refused.returncode != 0, refused.stdout
        assert refused.stderr.count("E0317") >= 2 and "xgetbv" in refused.stderr, refused.stderr
        portable = run(
            [carrot, "check", "--offline", "--target", target, ROOT / "tests/cpu/probe.ct"], env, checked=False,
        )
        assert portable.returncode == 0, portable.stderr
        if is_x86:
            native = run([carrot, "run", "--offline", source], env, checked=False)
            assert native.returncode == 0, native.stderr
    print(f"CPU {system}/{platform.machine()}: {len(features)} features and topology verified; off-target intrinsics refused")


if __name__ == "__main__":
    main()
