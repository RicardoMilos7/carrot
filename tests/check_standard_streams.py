#!/usr/bin/env python3
"""Exercise stdout/stderr via real files, pipes, and a private Windows console."""
import argparse
import contextlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def windows_console(exe):
    """This process has its own new console: never change the user's code page."""
    import ctypes as c
    from ctypes import wintypes as w
    import msvcrt

    k = c.WinDLL("kernel32", use_last_error=True)

    def api(name, restype, *args):
        f = getattr(k, name)
        f.argtypes, f.restype = args, restype
        return f

    cp = api("GetConsoleOutputCP", w.UINT)
    set_cp = api("SetConsoleOutputCP", w.BOOL, w.UINT)
    create = api("CreateConsoleScreenBuffer", w.HANDLE, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.LPVOID)
    read = api("ReadConsoleOutputCharacterW", w.BOOL, w.HANDLE, w.LPWSTR, w.DWORD, w.DWORD, c.POINTER(w.DWORD))
    if not set_cp(437):
        raise c.WinError(c.get_last_error())
    with contextlib.ExitStack() as stack:
        def make_screen():
            # GENERIC_READ|WRITE, share READ|WRITE, CONSOLE_TEXTMODE_BUFFER.
            h = create(0xC0000000, 3, None, 1, None)
            if h == c.c_void_p(-1).value:
                raise c.WinError(c.get_last_error())
            fd = msvcrt.open_osfhandle(h, os.O_WRONLY | os.O_BINARY)
            return h, stack.enter_context(os.fdopen(fd, "wb", buffering=0))

        out, stdout = make_screen()
        err, stderr = make_screen()
        subprocess.run([exe, "console"], stdout=stdout, stderr=stderr, check=True, timeout=30)
        for h, expected in ((out, "éΩ"), (err, "ßñ")):
            buf, n = c.create_unicode_buffer(2), w.DWORD()
            if not read(h, buf, 2, 0, c.byref(n)):
                raise c.WinError(c.get_last_error())
            assert (n.value, buf[:2]) == (2, expected), (n.value, repr(buf[:2]), expected)
        assert cp() == 437, "a writer changed the console-wide output code page"


def check_short_write(exe, mode):
    """Linux pipes guarantee PIPE_BUF=4096. Coordinate the retry, don't race a drain."""
    import fcntl
    import select

    r, w = os.pipe()
    with os.fdopen(r, "rb", buffering=0) as reader, os.fdopen(w, "wb", buffering=0) as writer:
        os.set_blocking(w, False)
        os.set_blocking(r, False)
        capacity = fcntl.fcntl(w, fcntl.F_GETPIPE_SZ)
        filler = b"." * (capacity - 4096)
        assert writer.write(filler) == len(filler)
        streams = ({"stdout": writer, "stderr": subprocess.PIPE} if mode == "retry"
                   else {"stderr": writer, "stdout": subprocess.PIPE})
        with subprocess.Popen([exe, mode], stdin=subprocess.PIPE, **streams) as proc:
            try:
                control = proc.stderr if mode == "retry" else proc.stdout
                assert select.select([control], [], [], 30)[0] and control.readline() == b"drain\n"
                assert reader.read(capacity) == filler + b"a" * 4096
                proc.stdin.write(b"drained\n")
                proc.stdin.flush()
                assert proc.wait(timeout=30) == 0
                assert reader.read(4096) == b"b" * 4096
            finally:
                proc.kill()


def exercise(exe):
    # NUL/FF prove there was no lossy text decoding; LF proves no CRT CRLF translation.
    suffix = b"\x00\xff\n"
    expected = ("é日本🦀".encode() + suffix, "Ω".encode() + suffix)
    captured = subprocess.run([exe, "raw"], capture_output=True, check=True, timeout=30)
    assert (captured.stdout, captured.stderr) == expected
    with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
        subprocess.run([exe, "raw"], stdout=out, stderr=err, check=True, timeout=30)
        out.seek(0)
        err.seek(0)
        assert (out.read(), err.read()) == expected

    # Close the only reader *before* starting the child: no sleeps or pipe-fill race.
    # Python restores SIGPIPE's default disposition on Unix; the Carrot child must
    # produce BrokenPipe, not get killed, including for the best-effort print calls.
    for mode, stream in (("flush", "stdout"), ("full", "stdout"), ("stderr", "stderr")):
        r, w = os.pipe()
        os.close(r)
        with os.fdopen(w, "wb", buffering=0) as writer:
            subprocess.run([exe, mode], **{stream: writer}, restore_signals=True, timeout=30, check=True)
    if sys.platform.startswith("linux"):
        check_short_write(exe, "retry")
        check_short_write(exe, "short")
    if os.name == "nt":
        subprocess.run([sys.executable, __file__, "--console-child", exe], creationflags=subprocess.CREATE_NEW_CONSOLE,
                       stdout=sys.stdout, stderr=sys.stderr, check=True, timeout=45)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target" / "ci" / ("carrot.exe" if os.name == "nt" else "carrot"))
    parser.add_argument("--console-child", type=Path, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.console_child is not None:
        windows_console(args.console_child)
        return
    with tempfile.TemporaryDirectory(prefix="carrot-stdio-") as raw_dir:
        tmp = Path(raw_dir)
        for opt in ([], ["--release"]):
            exe = tmp / ("output.exe" if os.name == "nt" else "output")
            subprocess.run([args.carrot.resolve(), "build", *opt, ROOT / "tests/stdio/output.ct", "-o", exe],
                           env=os.environ | {"CARROT_TARGET_DIR": str(tmp / "target")}, check=True, timeout=180)
            exercise(exe)
            print("PASS stdio ({}): Unicode, file/pipe byte identity, checked errors{}".format(
                "release" if opt else "debug", ", native Windows console" if os.name == "nt" else ""))


if __name__ == "__main__":
    main()
