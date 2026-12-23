"""Integration test for turnip serve: simultaneous requests, crash recovery, clean shutdown and backoff."""
import concurrent.futures
import http.client
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time

APP = """use std.fs
use turnip.App
fn fail(): String { panic("supervision fixture panic") }
fn held(): String {
    fs.write("started", "1".as_bytes()).unwrap()
    sleep(Duration.from_secs(30))
    "unfinished".to_string()
}
fn main(): Result<()> {
    if env.get("EXIT_AT_START").is_some() { process.exit(17) }
    App.new().get("/", || { "healthy".to_string() }).get("/held", held).get("/fail", fail).run()
}
"""


def until(fn, timeout):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if fn():
            return
        time.sleep(0.03)
    raise AssertionError(f"condition not met within {timeout}s")


def probe(port, path, timeout=1):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        conn.request("GET", path)
        return conn.getresponse().read()
    except (OSError, http.client.HTTPException):
        return None
    finally:
        conn.close()


def main():
    cli = Path(sys.argv[1]).resolve()
    carrot = Path(os.environ["CARROT"]).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        app = base / ("server.exe" if os.name == "nt" else "server")
        source = base / "server.ct"
        source.write_text(APP, encoding="utf-8")
        subprocess.run([carrot, "build", source, "-o", app], check=True, cwd=base)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        for crash_at_start in (False, True):
            log = base / "supervisor.log"
            env = dict(os.environ, TURNIP_SERVER__PORT=str(port), TURNIP_SERVER__HOST="127.0.0.1")
            if crash_at_start:
                env["EXIT_AT_START"] = "1"
            with log.open("wb") as stream:
                proc = subprocess.Popen([cli, "serve", "--exit-on-stdin-close", app], cwd=base,
                                        env=env, stdin=subprocess.PIPE, stdout=stream, stderr=stream)
                try:
                    if crash_at_start:
                        until(lambda: b"restarting in 400 ms" in log.read_bytes(), 10)
                        assert log.read_bytes().count(b"restarting in 100 ms") == 1
                    else:
                        until(lambda: probe(port, "/") == b"healthy", 30)
                        with concurrent.futures.ThreadPoolExecutor(1) as pool:
                            held = pool.submit(probe, port, "/held", 15)
                            until((base / "started").exists, 10)
                            assert probe(port, "/fail") is None
                            assert held.result(timeout=3) is None, "the running request failed with its process"
                        until(lambda: probe(port, "/") == b"healthy", 20)
                        assert re.search(rb"request_id=[A-Za-z0-9._-]+ [^\r\n]*panic: supervision fixture panic", log.read_bytes()), log.read_bytes()
                finally:
                    proc.stdin.close()
                    try:
                        assert proc.wait(timeout=10) == 0
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        proc.wait()
                        raise
            assert probe(port, "/") is None, "worker remained after supervisor exit"


if __name__ == "__main__":
    main()
