#!/usr/bin/env python3
"""POSIX PTY oracle for the real gallery executable; --live relays a real terminal, not simulated replies."""
import argparse
import base64
import errno
import fcntl
import os
import pty
import re
import select
import struct
import subprocess
import termios
import time
import tty

ESC = b'\x1b'
QUERY = b'i=4312681;AAAAAA=='
OK = ESC + b'_Gi=4312681;OK' + ESC + b'\\'
SIZE = ESC + b'[6;4;3t'  # height=4, width=3
KITTY = ESC + b'_Ga=t,'
SIXEL = ESC + b'P0;1q'
DELETE = ESC + b'_Ga=d,d=I,i=73,q=2' + ESC + b'\\'
UNPLACE = ESC + b'_Ga=d,d=i,i=73,q=2' + ESC + b'\\'
PLACE = ESC + b'_Ga=p,i=73,'
GUARD = b'Pictures: m move | c cover | q quit'
# The renderer can change foreground/background inside a single word, e.g.
# `cov` followed by SGR and `er`. Ignore only SGR when looking for visible text;
# retain cursor moves, erase operations and image protocol bytes for other checks.
SGR = re.compile(rb'\x1b\[[0-9;:]*m')
DA = re.compile(rb'\x1b\[\?[0-9;]+c')

def contains_text(raw, text):
    return text in SGR.sub(b'', raw)


def require(condition, why):
    if not condition:
        raise AssertionError(why)


def write_all(fd, data):
    # Blocking PTYs usually write the whole block, but a short write must not truncate an APC or a Sixel image.
    data = memoryview(data)
    while data:
        count = os.write(fd, data)
        require(count > 0, 'short PTY write')
        data = data[count:]


def terminal_ready(terminal):
    # A new Kitty software GL process may launch its child before the window and parser finish initialization.
    # Wait for a real primary device-attributes reply and a usable text viewport before starting Beet's deadline.
    # Do NOT forward this preflight response to the gallery, which must negotiate its own actual capabilities.
    write_all(terminal, ESC + b'[c')
    reply = bytearray()
    until = time.monotonic() + 6
    rows = cols = 0
    while time.monotonic() < until:
        size = fcntl.ioctl(terminal, termios.TIOCGWINSZ, bytes(8))
        rows, cols, _, _ = struct.unpack('HHHH', size)
        if DA.search(reply) and rows >= 5 and cols >= len(GUARD):
            return size
        if select.select([terminal], [], [], .03)[0]:
            reply.extend(os.read(terminal, 4096))
            require(len(reply) <= 8192, 'oversized DA readiness response')
    raise AssertionError(f'actual terminal never became ready: viewport={rows}x{cols}; reply={bytes(reply)!r}')


def exercise(binary, mode, live=False, display_pixels=False, slow=False):
    master, slave = pty.openpty()
    terminal = None
    original = None
    proc = None
    log = bytearray()  # only child output; never save/read other session contents
    # Captured during this test's own active terminal session, with bounded diagnostic storage.
    replies = []
    reply_bytes = 0
    began = time.monotonic()
    probe_sent = None
    try:
        # Keep ioctl cell-pixel fallback out of the simulated tests: dimensions must come from the reply.
        ws = struct.pack('HHHH', 24, 80, 0, 0)
        if live:
            terminal = os.open('/dev/tty', os.O_RDWR | os.O_NOCTTY)
            original = termios.tcgetattr(terminal)
            tty.setraw(terminal)
            ws = terminal_ready(terminal)
        fcntl.ioctl(slave, termios.TIOCSWINSZ, ws)
        saved = termios.tcgetattr(slave)
        flags = ['--cells'] if mode == 'cells' else []
        if live or slow:
            flags.append('--slow-probe')
        env = os.environ.copy()
        if not live:
            for k in ('TMUX', 'STY', 'KITTY_WINDOW_ID', 'TERM_PROGRAM'):
                env.pop(k, None)
            env['TERM'] = 'xterm-256color'
            if mode == 'mux':
                env['TMUX'] = 'mock'
        proc = subprocess.Popen([binary, *flags], stdin=slave, stdout=slave, stderr=slave, env=env)

        def pump(wait):
            nonlocal ws, probe_sent, reply_bytes
            if live:
                current = fcntl.ioctl(terminal, termios.TIOCGWINSZ, bytes(8))
                if current != ws:
                    fcntl.ioctl(slave, termios.TIOCSWINSZ, current)
                    ws = current
            fds = [master] if not live else [master, terminal]
            ready = select.select(fds, [], [], max(0, wait))[0]
            for fd in ready:
                try:
                    block = os.read(fd, 65536)
                except OSError as exc:
                    if exc.errno == errno.EIO:
                        continue
                    raise
                if fd == master:
                    log.extend(block)
                    if probe_sent is None and QUERY in log:
                        probe_sent = time.monotonic()
                    if live:
                        write_all(terminal, block)
                else:
                    # Only relay real input/replies, never synthesize capability responses in live mode.
                    if reply_bytes < 4096 and KITTY not in log and SIXEL not in log:
                        recorded = block[:4096 - reply_bytes]
                        replies.append((round((time.monotonic() - (probe_sent or began)) * 1000), recorded))
                        reply_bytes += len(recorded)
                    write_all(master, block)

        def wait_until(predicate, label, timeout=6):
            until = time.monotonic() + timeout
            while not predicate() and time.monotonic() < until:
                pump(min(.03, until - time.monotonic()))
            require(predicate(), f'{mode}: timed out waiting for {label}; observed {bytes(log[-450:])!r}; '
                    f'viewport={struct.unpack("HHHH", ws)}; actual replies (ms from query)={replies!r}')

        def assert_display(previous=None, disappeared=False):
            # Only enabled on a dedicated virtual display. Standalone live tests do not capture the user's desktop.
            if not display_pixels:
                return None
            from PIL import Image, ImageChops
            from io import BytesIO

            def bounds(im, rgb):
                delta = ImageChops.difference(im, Image.new('RGB', im.size, rgb))
                r, g, b = delta.split()
                mask = ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: 255 if v <= 3 else 0)
                return mask.getbbox()

            last = None
            until = time.monotonic() + 5
            while time.monotonic() < until:
                pump(.03)
                raster = subprocess.check_output(['import', '-window', 'root', '-depth', '8', 'ppm:-'], timeout=3)
                with Image.open(BytesIO(raster)) as image:
                    im = image.convert('RGB')
                red, blue = bounds(im, (255,0,0)), bounds(im, (0,0,255))
                last = (red, blue)
                if disappeared:
                    if red is None and blue is None: return None
                elif red and blue and red[0] < red[2] <= blue[0] + 1 and abs(red[1] - blue[1]) <= 1:
                    if previous is None or red[0] >= previous[1][2] - 1:
                        return last
            raise AssertionError(f'{mode}: displayed pixels did not match; bounds={last}, previous={previous}')

        skip = mode in ('cells', 'mux')
        if not skip:
            wait_until(lambda: QUERY in log, 'capability query')
            if not live:
                if mode == 'kitty':
                    if slow:
                        # Longer than the ordinary 150ms deadline. The app must already draw its fallback while
                        # negotiating under the explicitly longer budget, then accept the genuine-format reply.
                        wait_until(lambda: contains_text(log, GUARD), 'first frame during slow probe')
                        until = time.monotonic() + .30
                        while time.monotonic() < until:
                            pump(.02)
                        require(KITTY not in log, 'graphics appeared before the delayed capability reply')
                    os.write(master, b'z' + OK[:9])
                    os.write(master, OK[9:] + SIZE + ESC + b'[?62;4c')
                elif mode == 'sixel':
                    os.write(master, ESC + b'[?62;4;6c' + SIZE)
                elif mode == 'rejected':
                    os.write(master, ESC + b'_Gi=4312681;EINVAL' + ESC + b'\\' + ESC + b'[?62;14c' + SIZE)
        wait_until(lambda: contains_text(log, GUARD), 'first frame (not waiting for the probe)')
        if mode in ('kitty', 'sixel'):
            marker = KITTY if mode == 'kitty' else SIXEL
            wait_until(lambda: marker in log, 'first native image')
            if mode == 'kitty':
                wait_until(lambda: PLACE in log, 'initial Kitty placement')
            if not live and mode == 'kitty':
                # Decode the actual emitted transmission independently and check every RGBA pixel.
                match = re.search(rb'_Ga=t,t=d,f=32,s=(\d+),v=(\d+),i=73,q=2,m=0;([A-Za-z0-9+/=]+)\x1b\\', log)
                require(match is not None, 'small Kitty transfer never finished')
                w, h = map(int, match.group(1, 2))
                require((w, h) == (18, 12), f'wrong negotiated geometry: {w}x{h}')
                pixels = base64.b64decode(match[3], validate=True)
                red, blue = bytes([255,0,0,255]), bytes([0,0,255,255])
                require(pixels == (red*9 + blue*9)*12, 'Kitty full raster differs')
            if not live and mode == 'sixel':
                wait_until(lambda: b'#4' + b'~'*9 in log, 'Sixel red plane')
                require(b'0;1q"1;1;18;12' in log, 'wrong Sixel cell geometry')
                require(b'#1' + b'?'*9 + b'~'*9 + b'$#4' + b'~'*9 + b'?'*9 in log, 'wrong Sixel planes')
            position = assert_display()
            first = len(log)
            os.write(master, b'm')
            target = ESC + b'[3;11H'
            wait_until(lambda: target + (PLACE if mode == 'kitty' else SIXEL) in log[first:], 'move')
            moved = bytes(log[first:])
            if mode == 'kitty':
                require(UNPLACE in moved and KITTY not in moved, 'move resent source or did not erase old placement')
            else:
                require(ESC + b'[3;3H' + ESC + b'[6X' in moved, 'Sixel move missed scoped erase')
            assert_display(previous=position)
            start = len(log)
            os.write(master, b'c')
            wait_until(lambda: contains_text(log[start:], b'cover'), 'covering text')
            require((DELETE if mode == 'kitty' else ESC + b'[3;11H' + ESC + b'[6X') in log[start:],
                    'old bitmap still covers the new text')
            assert_display(disappeared=True)
            start = len(log)
            os.write(master, b'c')
            wait_until(lambda: marker in log[start:], 'restored picture')
        else:
            if skip:
                require(QUERY not in log, 'explicit cells / blocked multiplexer should not probe')
            until = time.monotonic() + .24
            while time.monotonic() < until:
                pump(.02)
            if mode == 'late':
                os.write(master, OK + SIZE + ESC + b'[?62;4c')
            # Input after a timeout still reaches the app.
            start = len(log)
            os.write(master, b'c')
            wait_until(lambda: contains_text(log[start:], b'cover'), 'fallback input')
            require(KITTY not in log and SIXEL not in log, 'fallback unexpectedly emitted graphics')
        start = len(log)
        os.write(master, b'q')
        wait_until(lambda: ESC + b'[?1049l' in log[start:], 'clean session exit')
        require(proc.wait(timeout=4) == 0, f'gallery exit code {proc.returncode}')
        end = bytes(log[start:])
        if mode == 'kitty':
            require(DELETE in end, 'interrupted lifetime: missing scoped Kitty delete on exit')
        if mode == 'sixel':
            require(ESC + b'[3;11H' + ESC + b'[6X' in end, 'missing bounded Sixel erase on exit')
        require(ESC+b'[2J' not in log and ESC+b'_Ga=d,d=a' not in log, 'unscoped erase')
        require(termios.tcgetattr(slave) == saved, 'PTY modes not restored')
    finally:
        if proc and proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(slave)
        os.close(master)
        if terminal is not None:
            if original is not None:
                termios.tcsetattr(terminal, termios.TCSANOW, original)
            os.close(terminal)
    print(f'PASS {"live terminal" if live else "simulated PTY"}: {mode}{" (delayed reply)" if slow else ""}')


def error_cleanup(binary, panic):
    master, slave = pty.openpty()
    proc = None
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 80, 0, 0))
        modes = termios.tcgetattr(slave)
        proc = subprocess.Popen([binary] + (['--panic'] if panic else []), stdin=slave, stdout=slave, stderr=slave)
        log = bytearray()
        until = time.monotonic() + 8
        while time.monotonic() < until:
            if select.select([master], [], [], .05)[0]:
                log.extend(os.read(master, 65536))
            elif proc.poll() is not None:
                break
        require(proc.poll() not in (0, None), 'expected a failing child (not timeout)')
        fragments = [ESC+b'_Ga=p,i=74,', ESC+b'_Ga=d,d=I,i=74,', ESC+b'8'+ESC+b'[?25h']
        offsets = [log.find(f) for f in fragments]
        require(0 <= offsets[0] < offsets[1] < offsets[2], f'missing ordered placement, scoped deletion or restore: {log!r}')
        require(termios.tcgetattr(slave) == modes, 'terminal modes changed after failure')
        print('PASS simulated PTY: scoped cleanup on', 'panic' if panic else 'returned error')
    finally:
        if proc and proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(slave)
        os.close(master)


if __name__ == '__main__':
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('binary', help='native packages/beet/examples/native_pictures.ct executable')
    p.add_argument('--failure-fixture', help='also run the separately compiled tests/beet/native_error.ct')
    p.add_argument('--live', choices=['kitty', 'sixel'], help='run inside an actual terminal of this type')
    p.add_argument('--check-display', action='store_true', help='also sample pixels; ONLY on a dedicated virtual X11 display')
    args = p.parse_args()
    if args.check_display and not args.live: p.error('--check-display needs --live on an isolated X display')
    modes = [args.live] if args.live else ['kitty', 'sixel', 'silent', 'rejected', 'late', 'cells', 'mux']
    for name in modes:
        exercise(os.path.abspath(args.binary), name, bool(args.live), args.check_display)

    if not args.live:
        exercise(os.path.abspath(args.binary), 'kitty', slow=True)

    if args.failure_fixture:
        for panic in (False, True): error_cleanup(os.path.abspath(args.failure_fixture), panic)
