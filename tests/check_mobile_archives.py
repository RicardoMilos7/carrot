#!/usr/bin/env python3
"""Check real multi-member dependency archives under Android / iOS target ABIs (#2032).

Use --ndk-bin or --xcode for an actual SDK executable link. Without SDKs, an
ELF relocatable link or Mach-O dynamic link validates archive extraction and
Carrot symbol resolution, but deliberately does not claim an SDK or device run.
"""

import argparse
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

from check_mobile_compiler import TARGETS, check_object
from check_portable_archives import ROOT, run, write_fixture


def object_link(args):
    """Use the driver's actual object/archive inputs, not an always-successful linker stub."""
    out = args[args.index('-o') + 1]
    files = [a for a in args if a.endswith(('.o', '.a')) and Path(a).is_file()]
    if not any(a.endswith('.a') for a in files):
        raise ValueError(f'no archive passed to final link: {args}')
    os_name, bindir = os.environ['MOBILE_ARCHIVE_OS'], Path(os.environ['MOBILE_ARCHIVE_LLVM'])
    if os_name == 'android':
        prefix = [bindir / 'ld.lld', '-r']
    else:
        platform = 'ios-simulator' if os.environ['MOBILE_ARCHIVE_TARGET'].endswith('-sim') else 'ios'
        prefix = [bindir / 'ld64.lld', '-dylib', '-arch', 'arm64', '-platform_version', platform, '15.0', '15.0',
                  '-undefined', 'dynamic_lookup']
    subprocess.run([*prefix, '-o', out, *files], check=True)


def check(a, triple, os_name, identity, profile):
    bindir = a.llvm_bin.resolve()
    ar, nm = bindir / 'llvm-ar', bindir / 'llvm-nm'
    with tempfile.TemporaryDirectory(prefix='carrot-mobile-archive-') as tmp:
        root = Path(tmp)
        source, _ = write_fixture(root)
        source.write_text('use kernels.k0\nfn main() { assert_eq(k0(41), 41); println("mobile archive passed") }\n', encoding='utf-8')
        key = triple.replace('-', '_').upper()
        base = dict(os.environ, CARROT_AR=os.fspath(ar), CARROT_PACKAGES=os.fspath(ROOT / 'packages'), NO_COLOR='1')
        for name in ('CARROT_WHOLE_MODULE', 'CARROT_CODEGEN_UNITS', 'CARROT_NO_LIBRARY_CODE', 'CARROT_MAKE_BUNDLE',
                     'CARROT_NO_STD_CACHE', 'CARROT_STD_CACHE_DIR'):
            base.pop(name, None)
        if a.ndk_bin:
            base['CARROT_CC_' + key] = os.fspath(a.ndk_bin.resolve() / 'clang')
        elif a.xcode:
            sdk = 'iphonesimulator' if triple.endswith('-sim') else 'iphoneos'
            for k, flags in [(f'CARROT_SYSROOT_{key}', ['--show-sdk-path']), (f'CARROT_CC_{key}', ['--find', 'clang']),
                             ('CARROT_LD', ['--find', 'ld'])]:
                base[k] = run(['xcrun', '--sdk', sdk, *flags]).stdout.decode().strip()
        else:
            # This audit is POSIX-hosted and uses only LLVM, not a physical device or a fake C library.
            driver = root / 'relocatable-archive-link'
            py, script = shlex.quote(sys.executable), shlex.quote(str(Path(__file__).resolve()))
            driver.write_text(f'#!/bin/sh\nexec {py} {script} --object-link "$@"\n', encoding='utf-8')
            driver.chmod(0o700)
            base.update({f'CARROT_CC_{key}': str(driver), 'MOBILE_ARCHIVE_OS': os_name,
                         'MOBILE_ARCHIVE_LLVM': str(bindir), 'MOBILE_ARCHIVE_TARGET': triple})
        for direct in (False, True):
            d = root / ('direct' if direct else 'legacy')
            d.mkdir()
            output = d / 'program'
            env = dict(base, CARROT_HOME=str(d / 'home'), CARROT_TARGET_DIR=str(d / 'target'),
                       CARROT_EXPERIMENTAL_DIRECT_ARCHIVES=str(int(direct)))
            log = run([a.carrot.resolve(), 'build', '--offline', '--backend', 'llvm', '--profile', profile,
                       '-j1', '-v', '--target', triple, root / 'app', '-o', output], cwd=root, env=env).stderr.decode()
            if 'not kept' in log or ('direct archive `kernels`' in log) != direct:
                raise AssertionError(log)
            archives = sorted((d / 'home/cache/std/libraries').glob('*.a'))
            if len(archives) != 2 or not all(any(p.name.startswith(n + '-') for p in archives) for n in ('std', 'kernels')):
                raise AssertionError(f'missing actual archives: {archives}\n{log}')
            for archive in archives:
                with tempfile.TemporaryDirectory(dir=root) as members:
                    run([ar, 'x', archive], cwd=members)
                    objects = list(Path(members).iterdir())
                    if not objects or (direct and archive.name.startswith('kernels-') and len(objects) < 2):
                        raise AssertionError(f'invalid member count: {archive} {objects}')
                    for obj in objects:
                        check_object(obj, os_name, identity)
            symbols = run([nm, '--undefined-only', output]).stdout.decode()
            if any('carrot.' in line or '__carrot_' in line for line in symbols.splitlines()):
                raise AssertionError(f'unresolved Carrot symbols in linked output:\n{symbols}')
            print(f'{triple} {profile} {"direct" if direct else "legacy"}: actual member ABIs, '
                  f'{"SDK executable link" if a.xcode or a.ndk_bin else "relocatable/symbol link, no SDK"} passed', flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--carrot', required=True, type=Path)
    p.add_argument('--llvm-bin', required=True, type=Path)
    p.add_argument('--target', choices=[t[0] for t in TARGETS], action='append')
    p.add_argument('--profile', choices=('dev', 'release'), action='append')
    group = p.add_mutually_exclusive_group()
    group.add_argument('--ndk-bin', type=Path)
    group.add_argument('--xcode', action='store_true')
    a = p.parse_args()
    selected = [(t, system, identity) for t, system, identity in TARGETS
                if (not a.target or t in a.target) and (not a.ndk_bin or system == 'android')
                and (not a.xcode or system == 'ios')]
    if not selected:
        p.error('none of the requested targets matches the selected SDK')
    for t, system, identity in selected:
        for profile in a.profile or ('dev', 'release'):
            check(a, t, system, identity, profile)


if __name__ == '__main__':
    if sys.argv[1:2] == ['--object-link']:
        object_link(sys.argv[2:])
    else:
        main()
