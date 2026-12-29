#!/usr/bin/env python3
"""Linux workflow regression through an installed Radish binary and a deterministic compiler double."""
import http.client
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile


def until(label, probe, timeout=20):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = probe()
        if value:
            return value
        time.sleep(0.05)
    raise AssertionError(f"timed out: {label}")


def request(port, path, *, host=None):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        connection.request("GET", path, headers={"Host": host} if host else {})
        response = connection.getresponse()
        return response.status, response.read()
    finally:
        connection.close()


def run():
    cli = Path(sys.argv[1]).resolve()
    packages = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="radish-cli-dev-") as raw:
        root = Path(raw)
        output = root / "radish.log"
        fake = root / "carrot"
        fake.write_text(r"""#!/usr/bin/env python3
from pathlib import Path
import shutil
import sys
if Path('fail-compiler').exists(): raise SystemExit(24)
p = Path(sys.argv[sys.argv.index('-o') + 1])
if p.suffix == '.wasm':
    p.write_bytes(bytes.fromhex('0061736d01000000'))
    p.with_suffix('.mjs').write_text('export const version=' + Path('assets/info.txt').read_text() + ';')
elif '--release' in sys.argv:
    shutil.copyfile(shutil.which('true'), p)
else:
    p.write_text('#!/bin/sh\nprintf "%s\\n" "$$" >> app-pids\nexec sleep 30\n')
    p.chmod(0o755)
""")
        fake.chmod(0o755)
        env = dict(os.environ, CARROT=str(fake), CARROT_PACKAGES=str(packages))
        manifest = root / "radish.toml"
        manifest.write_text(
            '[app]\nname="smoke"\nversion="1.0.0"\n'
            '[build]\nentry="."\ntarget="wasm32-browser"\n'
            '[assets]\npaths=["assets"]\n'
            '[dev]\nwatch=["fail-compiler"]\ndebounce-ms=40\n'
        )
        (root / "carrot.toml").write_text('[package]\nname="smoke"\nversion="1.0.0"\n')
        (root / "assets").mkdir()
        asset = root / "assets/info.txt"
        asset.write_text("1")
        (root / "secret.txt").write_text("never served")
        cmd = [str(cli), "serve", "--project", str(root), "--port", "0"]
        with output.open("wb") as stream:
            child = subprocess.Popen(cmd, cwd=root, env=env, stdout=stream, stderr=stream)
        try:
            def port_from_log():
                if child.poll() is not None:
                    raise AssertionError(f"preview exited: {output.read_text()}")
                match = re.search(r"http://127\.0\.0\.1:(\d+)/", output.read_text())
                return int(match[1]) if match else None

            port = until("loopback bind", port_from_log)
            rev = lambda: request(port, "/__radish/revision")
            until("first browser build", lambda: rev() == (200, b"1"))
            assert request(port, "/__radish/build/1/app.mjs") == (200, b"export const version=1;")
            assert request(port, "/", host="not-loopback.invalid")[0] == 403
            for path in ("/secret.txt", "/%2e%2e/secret.txt", "/carrot.toml", "/radish.toml"):
                assert request(port, path)[0] == 404, path
            assert b"__radish/revision" in request(port, "/")[1]
            (root / "fail-compiler").touch()
            until("failed rebuild", lambda: "rebuild failed" in output.read_text())
            assert rev() == (200, b"1")
            assert request(port, "/assets/info.txt") == (200, b"1")
            (root / "fail-compiler").unlink()
            replacement = root / "assets/.editor-temp"
            replacement.write_text("2")
            replacement.replace(asset)
            def current_revision():
                code, revision = rev()
                if code == 200 and revision.isdigit() and int(revision) > 1:
                    if request(port, f"/__radish/build/{int(revision)}/app.mjs") == (200, b"export const version=2;"):
                        return int(revision)
                return None

            until("successful replacement", current_revision)
            assert request(port, "/__radish/build/1/app.mjs")[0] == 404
        finally:
            child.send_signal(signal.SIGTERM)
            try:
                code = child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
            assert code == 0, output.read_text()
        def starts():
            pid_file = root / "app-pids"
            return [int(value) for value in pid_file.read_text().split()] if pid_file.exists() else []

        def alive(pid):
            try:
                os.kill(pid, 0)
                return True
            except ProcessLookupError:
                return False

        cmd = [str(cli), "dev", "--project", str(root), "--target", "native"]
        with output.open("wb") as stream:
            child = subprocess.Popen(cmd, cwd=root, env=env, stdout=stream, stderr=stream)
        try:
            old = until("native start", starts)[0]
            assert alive(old)
            (root / "fail-compiler").touch()
            until("native failed rebuild", lambda: "rebuild failed" in output.read_text())
            assert starts() == [old] and alive(old)
            (root / "fail-compiler").unlink()
            newest = until("native restart", lambda: starts()[-1] if len(starts()) > 1 else None)
            assert newest != old
            until("previous native process stopped", lambda: not alive(old))
            assert alive(newest)
        finally:
            child.send_signal(signal.SIGTERM)
            try:
                code = child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
            assert code == 0, output.read_text()
        assert all(not alive(pid) for pid in starts())
        cmd = [str(cli), "bundle", "--project", str(root), "--target", "wasm32-browser"]
        first = subprocess.run(cmd, cwd=root, env=env, capture_output=True, check=True, text=True)
        archives = list(root.rglob("smoke-1.0.0-wasm32-browser.zip"))
        assert len(archives) == 1, first.stdout
        archive = archives[0]
        with zipfile.ZipFile(archive) as site:
            assert site.testzip() is None
            assert site.read("assets/info.txt") == b"2"
            assert site.read("app.wasm") == bytes.fromhex("0061736d01000000")
            assert site.read("app.mjs") == b"export const version=2;"
            assert b"__radish/revision" not in site.read("index.html")
            assert "packages/radish/browser/host.mjs" in site.namelist()
            assert "packages/radish/browser/announcements.mjs" in site.namelist()
            assert "secret.txt" not in site.namelist()
        initial = archive.read_bytes()
        second = subprocess.run(cmd, cwd=root, env=env, capture_output=True, text=True)
        assert second.returncode != 0, second.stdout
        assert archive.read_bytes() == initial
        cmd = [str(cli), "bundle", "--project", str(root), "--target", "native"]
        subprocess.run(cmd, cwd=root, env=env, capture_output=True, check=True, text=True)
        native = list(root.rglob("smoke-1.0.0-linux-*.tar.gz"))
        assert len(native) == 1
        with tarfile.open(native[0]) as bundle:
            names = bundle.getnames()
            assert any(n.endswith("/bundle.json") for n in names)
            assert any(n.endswith("/bin/smoke") for n in names)
            resources = next(n for n in names if n.endswith("/resources/assets/assets/info.txt"))
            assert bundle.extractfile(resources).read() == b"2"
    print("Radish native restart, browser reload, failed builds, loopback restrictions and bundle no-clobber passed.")


if __name__ == "__main__":
    run()
