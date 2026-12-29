"""Probe a real >4 GiB sparse CDF-2 with a native Carrot executable (POSIX)."""
import json
import os
import sys
from pathlib import Path
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def main():
    if os.name != 'posix':
        raise SystemExit('Use a POSIX host with sparse-file support for this 64-bit-offset probe.')
    with tempfile.TemporaryDirectory() as tmp:
        app = Path(tmp)
        (app / 'src').mkdir()
        (app / 'src/main.ct').write_bytes((ROOT / 'packages/netcdf/examples/first_sample.ct').read_bytes())
        pkg = json.dumps(str(ROOT / 'packages/netcdf'))
        (app / 'carrot.toml').write_text(
            '[package]\nname = "slab_probe"\nversion = "0.1.0"\n'
            f'[dependencies]\nnetcdf = {{ path = {pkg} }}\n'
        )
        exe = app / 'probe'
        subprocess.run([os.environ.get('CARROT_BIN', 'carrot'), 'build', '--release', '-o', str(exe)], cwd=app, check=True)
        reference = (ROOT / 'packages/netcdf/src/fixtures/record-byte-cdf2.nc').read_bytes()
        header, data = reference[:-12], reference[-4:]
        for offset in [88, (1 << 24) + 32, (1 << 32) + 32]:
            dest = app / 'probe.nc'
            with dest.open('wb') as f:
                # The last CDF-2 header field is the variable's big-endian
                # 64-bit offset. Everything before it is from Unidata's writer.
                f.write(header + struct.pack('>Q', offset))
                f.seek(offset)
                f.write(data)
            assert dest.stat().st_size == offset + 4
            output = app / 'sample.txt'
            with output.open('wb') as out:
                def launch():
                    return os.posix_spawn(str(exe), [str(exe), str(dest)], os.environ,
                                          file_actions=[(os.POSIX_SPAWN_DUP2, out.fileno(), 1)])
                if sys.platform.startswith("linux"):
                    # A regression to reading the entire sparse file must fail
                    # under a bounded allocation, not exhaust the developer's host.
                    import resource
                    soft, hard = resource.getrlimit(resource.RLIMIT_AS)
                    ceiling = min(512 << 20, soft) if soft >= 0 else 512 << 20
                    resource.setrlimit(resource.RLIMIT_AS, (ceiling, hard))
                    try:
                        pid = launch()
                    finally:
                        resource.setrlimit(resource.RLIMIT_AS, (soft, hard))
                else:
                    pid = launch()
                _, status, usage = os.wait4(pid, 0)
            assert os.waitstatus_to_exitcode(status) == 0
            assert float(output.read_text().strip()) == data[0] == 11
            print(f'{dest.stat().st_size} bytes: sample=11, maxrss={usage.ru_maxrss}')
            # ru_maxrss is KiB on Linux and bytes on macOS. Leave ample headroom
            # for runtime startup without letting a large file copy go unnoticed.
            peak_kib = usage.ru_maxrss / 1024 if sys.platform == 'darwin' else usage.ru_maxrss
            assert peak_kib < 128 * 1024


if __name__ == '__main__':
    main()
