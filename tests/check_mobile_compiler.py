#!/usr/bin/env python3
"""Check Carrot's mobile archive entrypoint, target facts and final SDK links (#1971).

The default checks all four object ABIs without mobile SDKs. Pass --ndk and/or
--xcode to also link against the real SDKs. This does not launch mobile apps.
"""

import argparse
import os
from pathlib import Path
import struct
import subprocess
import tempfile


TARGETS = (
    ("aarch64-linux-android", "android", 183),
    ("x86_64-linux-android", "android", 62),
    ("aarch64-apple-ios", "ios", 2),
    ("aarch64-apple-ios-sim", "ios", 7),
)

FIXTURE = '''//! [dependencies]
//! mobile_dep = { path = "../dep" }
use mobile_dep.answer

const TEXT: str = embed("message.txt")
const TARGET_OK: () = if SPEC { } else { panic("incorrect mobile facts") }

c fn carrot_mobile_value(): i32 { answer() + TEXT.len() as i32 }

c fn carrot_mobile_errno(): i32 {
    match fs.metadata("carrot-mobile-fixture-does-not-exist") {
        Result.Ok(_) => 0,
        Result.Err(err) => err.os_code() orelse 0,
    }
}

c fn carrot_mobile_sample(): u64 {
    let now = time.Instant.now()
    random.random_seed() ^ (now.elapsed().as_nanos())
}
'''

HOST = '''#include <stdint.h>
#ifdef __ANDROID__
#include <stddef.h>
#include <dirent.h>
#include <netdb.h>
#include <signal.h>
#include <sys/epoll.h>
#include <sys/stat.h>
#include <unistd.h>

/* Independent checks against the real NDK headers, not running on the compiler host. */
_Static_assert(__ANDROID_API__ == 29, "verify against the minimum SDK");
_Static_assert(offsetof(struct dirent, d_name) == 19 && offsetof(struct dirent, d_type) == 18, "dirent");
_Static_assert(sizeof(struct addrinfo) == 48 && offsetof(struct addrinfo, ai_addr) == 32 &&
               offsetof(struct addrinfo, ai_next) == 40, "addrinfo");
_Static_assert(offsetof(struct stat, st_size) == 48 && offsetof(struct stat, st_atim) == 72 &&
               offsetof(struct stat, st_mtim) == 88, "stat");
_Static_assert(sizeof(struct sigaction) == 32 && offsetof(struct sigaction, sa_flags) == 0 &&
               offsetof(struct sigaction, sa_handler) == 8, "sigaction");
_Static_assert(_SC_NPROCESSORS_ONLN == 97, "sysconf");
#if defined(__aarch64__)
_Static_assert(sizeof(struct stat) == 128 && offsetof(struct stat, st_mode) == 16, "arm64 stat");
_Static_assert(sizeof(struct epoll_event) == 16 && offsetof(struct epoll_event, data) == 8, "arm64 epoll");
#else
_Static_assert(sizeof(struct stat) == 144 && offsetof(struct stat, st_mode) == 24, "x86_64 stat");
_Static_assert(sizeof(struct epoll_event) == 12 && offsetof(struct epoll_event, data) == 4, "x86_64 epoll");
#endif
#endif

extern int32_t carrot_mobile_value(void);
extern int32_t carrot_mobile_errno(void);
extern uint64_t carrot_mobile_sample(void);
int main(void) {
    (void)carrot_mobile_sample();
    return carrot_mobile_value() != 42 || carrot_mobile_errno() != 2;
}
'''


def run(*argv, cwd=None, env=None):
    child = subprocess.run(argv, cwd=cwd, env=env, text=True, capture_output=True, timeout=600)
    if child.returncode:
        raise RuntimeError(f"{argv!r}: exit {child.returncode}\n{child.stdout}{child.stderr}")
    return child.stdout


def mobile_fact_check(triple, os_name):
    arch = "X86_64" if triple.startswith("x86_64") else "Aarch64"
    os_const = "Android" if os_name == "android" else "Ios"
    env_const = {"android": "Android", "sim": "Simulator", "ios": "None"}[
        "sim" if triple.endswith("-sim") else os_name
    ]
    return (
        f'target.os == target.Os.{os_const} && target.arch == target.Arch.{arch} && '
        f'target.family == target.Family.Unix && target.env == target.Env.{env_const} && '
        f'target.triple == "{triple}" && target.pointer_width == 64'
    )


def check_object(path, system, identity):
    data = path.read_bytes()
    if system == "android":
        assert data[:6] == b"\x7fELF\x02\x01", "expected little-endian ELF64"
        assert struct.unpack_from("<H", data, 18)[0] == identity
        assert struct.unpack_from("<H", data, 16)[0] == 1, "expected relocatable ELF"
        return
    magic, cpu, _, kind, count, _, _, _ = struct.unpack_from("<8I", data)
    assert (magic, cpu, kind) == (0xFEEDFACF, 0x0100000C, 1), "expected an arm64 Mach-O object"
    pos = 32
    for _ in range(count):
        command, size = struct.unpack_from("<II", data, pos)
        if command == 0x32:  # LC_BUILD_VERSION
            platform, minimum = struct.unpack_from("<II", data, pos + 8)
            assert platform == identity, f"incorrect iOS platform {platform}, wanted {identity}"
            assert minimum == 15 << 16, f"incorrect deployment target {minimum:#x}"
            return
        assert size >= 8 and pos + size <= len(data), "malformed Mach-O load command"
        pos += size
    raise AssertionError("iOS object lacks a build-version command")


def fixture(root):
    (root / "app").mkdir()
    (root / "app/message.txt").write_text("ok", encoding="utf-8")
    (root / "dep/src").mkdir(parents=True)
    (root / "dep/carrot.toml").write_text('[package]\nname = "mobile_dep"\nversion = "0.1.0"\n', encoding="utf-8")
    (root / "dep/src/lib.ct").write_text("fn answer(): i32 { 40 }\n", encoding="utf-8")
    host = root / "host.c"
    host.write_text(HOST, encoding="utf-8")
    return host


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, required=True)
    parser.add_argument("--llvm-bin", type=Path, required=True, help="directory with llvm-ar and llvm-nm")
    parser.add_argument("--ndk", type=Path, help="NDK LLVM host bin directory with clang")
    parser.add_argument("--release", action="store_true", help="exercise release-profile code generation")
    parser.add_argument("--xcode", action="store_true", help="also link both Apple SDK variants via xcrun")
    args = parser.parse_args()
    carrot = args.carrot.resolve()
    suffix = ".exe" if os.name == "nt" else ""
    llvm_ar = args.llvm_bin.resolve() / f"llvm-ar{suffix}"
    llvm_nm = args.llvm_bin.resolve() / f"llvm-nm{suffix}"
    env = dict(os.environ, CARROT_AR=str(llvm_ar))
    profile = ("--release",) if args.release else ()
    with tempfile.TemporaryDirectory(prefix="carrot-mobile-compiler-") as directory:
        root = Path(directory)
        host = fixture(root)
        for triple, system, identity in TARGETS:
            source = root / "app" / f"{triple}.ct"
            source.write_text(
                FIXTURE.replace("SPEC", mobile_fact_check(triple, system)),
                encoding="utf-8",
            )
            run(carrot, "check", "--lib", source, "--target", triple, "-j", "1", *profile, cwd=root, env=env)
            output = root / f"lib{triple}.a"
            run(carrot, "build", "--lib", source, "--target", triple, "--emit", "obj", "-o", output,
                "-j", "1", *profile, cwd=root, env=env)
            members = run(llvm_ar, "t", output).splitlines()
            assert len(members) == 1, f"expected one relocatable object, got {members}"
            extracted = root / triple
            extracted.mkdir()
            run(llvm_ar, "x", output, cwd=extracted)
            check_object(extracted / members[0], system, identity)
            symbols = run(llvm_nm, "--defined-only", "--extern-only", output)
            names = {line.split()[-1].removeprefix("_") for line in symbols.splitlines() if " T " in line}
            assert {"carrot_mobile_value", "carrot_mobile_errno", "carrot_mobile_sample"} <= names, symbols
            assert "main" not in names, symbols
            imports = run(llvm_nm, "--undefined-only", output)
            if args.ndk and system == "android":
                assert "__errno" in imports and "__errno_location" not in imports, imports
                assert "getentropy" in imports, imports
                assert "backtrace" not in imports, imports
                clang = args.ndk.resolve() / f"clang{suffix}"
                run(clang, f"--target={triple}29", "-shared", "-fPIC",
                    "-Wl,--no-undefined,-z,max-page-size=16384", host, output,
                    "-lm", "-o", root / f"{triple}.so", cwd=root, env=env)
            if args.xcode and system == "ios":
                sim = triple.endswith("-sim")
                sdk = "iphonesimulator" if sim else "iphoneos"
                sdk_path = run("xcrun", "--sdk", sdk, "--show-sdk-path").strip()
                abi = "arm64-apple-ios15.0-simulator" if sim else "arm64-apple-ios15.0"
                run("xcrun", "--sdk", sdk, "clang", f"--target={abi}", "-isysroot", sdk_path,
                    host, output, "-o", root / f"{triple}-linked", cwd=root, env=env)
            print(f"{triple}: checked C exports, relative source inputs and native object ABI")
    print("Mobile compiler smoke passed. SDK linking was checked only for requested SDKs.")


if __name__ == "__main__":
    main()
