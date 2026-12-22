#!/usr/bin/env python3
"""Check a signed Radish test APK without implying device/runtime verification."""

import argparse
from pathlib import Path
import struct
import subprocess
import sys
import zipfile


ELF_HEADER = struct.Struct("<16sHHIQQQIHHHHHH")
PROGRAM_HEADER = struct.Struct("<IIQQQQQQ")
ANDROID_MACHINES = {"arm64-v8a": 183, "x86_64": 62}
PAGE = 16 * 1024
MAX_NATIVE_BYTES = 192 * 1024 * 1024


def check_elf(archive, lib, abi):
    with archive.open(lib) as stream:
        header = stream.read(ELF_HEADER.size)
        if len(header) != ELF_HEADER.size:
            raise ValueError(f"{lib.filename}: truncated ELF header")
        ident, kind, machine, _, _, offset, _, _, _, entry_size, count, *_ = ELF_HEADER.unpack(header)
        if ident[:7] != b"\x7fELF\x02\x01\x01" or kind != 3 or machine != ANDROID_MACHINES[abi]:
            raise ValueError(f"{lib.filename}: not a matching little-endian 64-bit ELF shared object")
        extent = offset + count * entry_size
        if not (
            entry_size == PROGRAM_HEADER.size
            and 0 < count <= 128
            and ELF_HEADER.size <= offset <= 65536
            and extent <= lib.file_size <= MAX_NATIVE_BYTES
        ):
            raise ValueError(f"{lib.filename}: invalid ELF program header table")
        stream.seek(offset)
        loads = 0
        for _ in range(count):
            data = stream.read(entry_size)
            if len(data) != entry_size:
                raise ValueError(f"{lib.filename}: truncated ELF program header")
            typ, _, file_offset, address, _, file_size, memory_size, alignment = PROGRAM_HEADER.unpack(data)
            if typ != 1:  # PT_LOAD
                continue
            loads += 1
            if (
                alignment < PAGE
                or alignment & (alignment - 1)
                or file_offset % PAGE != address % PAGE
                or file_offset + file_size > lib.file_size
                or file_size > memory_size
            ):
                raise ValueError(f"{lib.filename}: PT_LOAD is not 16 KiB page compatible")
        if not loads:
            raise ValueError(f"{lib.filename}: no loadable segments")


def verify(apk, tools, application_id, expected_abis, library):
    def run(name, *args):
        return subprocess.check_output((tools / name, *args), text=True, encoding="utf-8")

    run("apksigner", "verify", "--min-sdk-version", "26", str(apk))
    run("zipalign", "-c", "-P", "16", "4", str(apk))
    badging = run("aapt2", "dump", "badging", str(apk)).splitlines()
    if not any(row.startswith(f"package: name='{application_id}' ") for row in badging):
        raise ValueError("unexpected application ID")
    for scalar in (
        "minSdkVersion:'26'",
        "targetSdkVersion:'35'",
    ):
        if scalar not in badging:
            raise ValueError(f"missing Android APK metadata: {scalar}")
    if not any(row.startswith("launchable-activity: name='org.radish.host.RadishActivity' ") for row in badging):
        raise ValueError("RadishActivity is not the launcher")
    with zipfile.ZipFile(apk) as archive:
        files = archive.infolist()
        names = {info.filename for info in files}
        if len(names) != len(files):
            raise ValueError("duplicate APK entries")
        for entry in ("AndroidManifest.xml", "classes.dex"):
            if entry not in names:
                raise ValueError(f"missing {entry}")
        with archive.open("classes.dex") as dex:
            if dex.read(4) != b"dex\n":
                raise ValueError("invalid DEX magic")
        candidates = [
            (info, info.filename.split("/")[1])
            for info in files
            if info.filename.startswith("lib/") and info.filename.count("/") == 2
            and info.filename.endswith(f"/{library}")
        ]
        if {abi for _, abi in candidates} != set(expected_abis):
            raise ValueError(f"unexpected {library} ABI set: {sorted(abi for _, abi in candidates)}")
        for info, abi in candidates:
            check_elf(archive, info, abi)
    print(f"Verified signed APK {application_id}: {', '.join(expected_abis)}; 16 KiB ELF/ZIP checks passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk", type=Path)
    parser.add_argument("--build-tools", type=Path, required=True)
    parser.add_argument("--application-id", required=True)
    parser.add_argument("--abi", choices=ANDROID_MACHINES, action="append", required=True)
    parser.add_argument("--library", required=True, help="host .so basename inside lib/<ABI>/")
    args = parser.parse_args()
    try:
        verify(args.apk, args.build_tools, args.application_id, args.abi, args.library)
    except (OSError, ValueError, zipfile.BadZipFile, subprocess.CalledProcessError) as exc:
        print(f"Radish APK check: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
