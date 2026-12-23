#!/usr/bin/env python3
"""Build every Turnip example and drive it over a real loopback socket.

    CARROT=path/to/carrot python3 tests/turnip/examples_smoke.py [example ...]

Each example is built (debug), started on a free port in an empty directory, asked for its main path and one
failure, and stopped by its pid. Only the standard library is used.
"""
import base64
import http.client
import json
import os
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.parse

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
EXAMPLES = os.path.join(ROOT, "packages", "turnip", "examples")


HANDED_OUT = set()


def free_port():
    """A port nothing listens on, and not one handed out before: Windows may give the same one twice."""
    while True:
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        if port not in HANDED_OUT:
            HANDED_OUT.add(port)
            return port


def check(condition, message):
    if not condition:
        raise AssertionError(message)


class Client:
    """One request per connection, with a cookie jar (the `Secure` cookies too, as a browser does on localhost)."""

    def __init__(self, port):
        self.port = port
        self.cookies = {}

    def request(self, method, path, body=None, headers=None, port=None):
        headers = dict(headers or {})
        if self.cookies and port is None:
            headers["Cookie"] = "; ".join(f"{k}={v}" for k, v in self.cookies.items())
        conn = http.client.HTTPConnection("127.0.0.1", port or self.port, timeout=10)
        try:
            conn.request(method, path, body=body, headers=headers)
            response = conn.getresponse()
            data = response.read()
            if port is None:
                for name, value in response.getheaders():
                    if name.lower() == "set-cookie":
                        key, _, rest = value.partition("=")
                        self.cookies[key] = rest.split(";")[0]
            return response.status, {k.lower(): v for k, v in response.getheaders()}, data.decode("utf-8", "replace")
        finally:
            conn.close()

    def json(self, method, path, value, headers=None):
        headers = dict(headers or {}, **{"Content-Type": "application/json"})
        return self.request(method, path, json.dumps(value), headers)

    def form(self, path, fields):
        headers = {"Content-Type": "application/x-www-form-urlencoded"}
        return self.request("POST", path, urllib.parse.urlencode(fields), headers)


class WebSocket:
    def __init__(self, port, path, origin=None):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=10)
        key = base64.b64encode(os.urandom(16)).decode()
        lines = [
            f"GET {path} HTTP/1.1",
            f"Host: 127.0.0.1:{port}",
            "Upgrade: websocket",
            "Connection: Upgrade",
            f"Sec-WebSocket-Key: {key}",
            "Sec-WebSocket-Version: 13",
        ]
        if origin:
            lines.append(f"Origin: {origin}")
        self.sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        self.file = self.sock.makefile("rb")
        self.status = int(self.file.readline().split()[1])
        while self.file.readline() not in (b"\r\n", b""):
            pass

    def send(self, text):
        data = text.encode()
        check(len(data) < 126, "a short message")
        mask = os.urandom(4)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(data))
        self.sock.sendall(bytes([0x81, 0x80 | len(data)]) + mask + masked)

    def receive(self):
        while True:
            first, second = self.file.read(2)
            length = second & 0x7F
            if length == 126:
                length = struct.unpack(">H", self.file.read(2))[0]
            payload = self.file.read(length)
            if first & 0x0F == 1:
                return payload.decode()

    def close(self):
        self.file.close()
        self.sock.close()


def todo_api(port, _env, _log):
    c = Client(port)
    status, _, body = c.json("POST", "/api/todos", {"title": "smoke"})
    check(status == 201, f"create: {status} {body}")
    status, headers, _ = c.request("GET", "/api/todos/1")
    check(status == 200 and "etag" in headers, f"show: {status}")
    tag = headers["etag"]
    status, _, body = c.json("PUT", "/api/todos/1", {"title": "done", "done": True}, {"If-Match": tag})
    check(status == 200, f"replace: {status} {body}")
    status, _, _ = c.json("PUT", "/api/todos/1", {"title": "lost"}, {"If-Match": tag})
    check(status == 412, f"stale replace: {status}")
    status, _, body = c.json("POST", "/api/todos", {"title": " "})
    check(status == 422 and "/title" in body, f"blank title: {status} {body}")
    status, _, body = c.request("GET", "/openapi.json")
    check(status == 200 and "/api/todos/{id}" in body, f"openapi: {status}")


def csrf_token(page):
    found = re.search(r'name="_csrf" value="([^"]+)"', page)
    check(found, "the page has a form")
    return found.group(1)


def blog(port, _env, _log):
    c = Client(port)
    _, _, page = c.request("GET", "/signup")
    token = csrf_token(page)
    status, headers, body = c.form(
        "/signup", {"_csrf": token, "username": "ada", "password": "correct horse", "confirm": "correct horse"}
    )
    check(status == 303 and headers["location"] == "/", f"sign up: {status} {body}")
    _, _, page = c.request("GET", "/posts/new")
    status, headers, body = c.form("/posts", {"_csrf": csrf_token(page), "title": "Smoke", "body": "<b>x</b>"})
    check(status == 303, f"publish: {status} {body}")
    status, _, page = c.request("GET", headers["location"])
    check(status == 200 and "&lt;b&gt;x" in page, f"read: {status} {page}")
    status, _, _ = c.form("/posts", {"title": "forged", "body": "x"})
    check(status == 403, f"without the token: {status}")


def oauth_login(port, env, _log):
    c = Client(port)
    status, headers, body = c.request("GET", "/login")
    check(status == 303, f"login: {status} {body}")
    provider = urllib.parse.urlsplit(headers["location"])
    status, headers, body = c.request("GET", f"{provider.path}?{provider.query}", port=provider.port)
    check(status == 303, f"authorize: {status} {body}")
    back = urllib.parse.urlsplit(headers["location"])
    status, headers, body = c.request("GET", f"{back.path}?{back.query}")
    check(status == 303 and headers["location"] == "/me", f"callback: {status} {body}")
    status, _, body = c.request("GET", "/me")
    check(status == 200 and "Ada Lovelace" in body, f"me: {status} {body}")
    status, _, _ = c.request("GET", f"{back.path}?{back.query}")
    check(status == 401, f"a replayed callback: {status}")


def chat(port, _env, _log):
    c = Client(port)
    status, _, body = c.request("GET", "/")
    check(status == 200 and "chat.js" in body, f"page: {status}")
    feed = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    feed.request("GET", "/rooms/lobby/events")
    events = feed.getresponse()
    check(events.status == 200, f"events: {events.status}")
    ada = WebSocket(port, "/rooms/lobby/socket?name=ada")
    check(ada.status == 101, f"join: {ada.status}")
    check("joined" in ada.receive(), "the member hears the join")
    ada.send("hello")
    check("hello" in ada.receive(), "the member hears itself")
    seen = []
    while not any("hello" in line for line in seen):
        line = events.fp.readline().decode()
        check(line, "the event stream stays open")
        seen.append(line)
    ada.close()
    feed.close()
    foreign = WebSocket(port, "/rooms/lobby/socket?name=eve", origin="https://evil.example")
    check(foreign.status == 403, f"another site: {foreign.status}")
    foreign.close()


def multipart(name, content):
    boundary = "smokeboundary"
    body = (
        f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\n'
        f"Content-Type: application/octet-stream\r\n\r\n{content}\r\n--{boundary}--\r\n"
    )
    return body, {"Content-Type": f"multipart/form-data; boundary={boundary}"}


def uploads(port, _env, _log):
    c = Client(port)
    body, headers = multipart("../../notes.txt", "hello, upload")
    status, _, text = c.request("POST", "/files", body, headers)
    check(status == 201, f"upload: {status} {text}")
    info = json.loads(text)
    check(info["name"] == "notes.txt", f"the name is only a label: {info}")
    status, _, text = c.request("GET", f"/files/{info['id']}", headers={"Range": "bytes=7-12"})
    check(status == 206 and text == "upload", f"range: {status} {text}")
    body, headers = multipart("cat.png", "<html><script></script>")
    status, _, text = c.request("POST", "/files", body, headers)
    check(status == 415, f"html posing as png: {status} {text}")


def jobs_mail(port, _env, log):
    c = Client(port)
    signup = {"email": "ada@example.test", "name": "Ada"}
    status, _, body = c.json("POST", "/signups", signup)
    check(status == 202, f"sign up: {status} {body}")
    status, _, body = c.request("GET", "/stats")
    check(status == 200 and '"subscribers":1' in body, f"stats: {status} {body}")
    status, _, _ = c.json("POST", "/signups", signup)
    check(status == 409, f"a second sign-up: {status}")
    # The worker sends the mail; in the `dev` profile it is written to the log.
    deadline = time.time() + 10
    while time.time() < deadline:
        with open(log, encoding="utf-8", errors="replace") as f:
            if "Welcome" in f.read():
                return
        time.sleep(0.1)
    check(False, "the welcome mail was not written to the log")


def settings(name, port):
    env = {"TURNIP_SERVER__PORT": str(port)}
    if name == "todo_api":
        env["TURNIP_DATABASE__URL"] = "todos.db"
    elif name == "blog":
        env["TURNIP_DATABASE__URL"] = "blog.db"
    elif name == "oauth_login":
        env["TURNIP_OAUTH__ISSUER"] = f"http://127.0.0.1:{free_port()}"
        env["TURNIP_OAUTH__CLIENT_ID"] = "example"
        env["TURNIP_OAUTH__CLIENT_SECRET"] = "dev-only-client-secret"
        env["TURNIP_OAUTH__REDIRECT_URI"] = f"http://127.0.0.1:{port}/callback"
    elif name == "uploads":
        env["TURNIP_UPLOADS__DIR"] = "uploads"
        env["TURNIP_MULTIPART__MAX_PART_BYTES"] = "2097152"
    elif name == "jobs_mail":
        env["TURNIP_MAIL__FROM"] = "hello@example.test"
        env["TURNIP_DIGEST__TO"] = "owner@example.test"
    return env


def hello(port, _env, _log):
    c = Client(port)
    status, _, body = c.request("GET", "/users/0")
    check(status == 200 and "Ada" in body, f"show: {status} {body}")
    status, _, _ = c.request("GET", "/users/9")
    check(status == 404, f"missing: {status}")


SMOKE = {
    "hello": hello,
    "todo_api": todo_api,
    "blog": blog,
    "oauth_login": oauth_login,
    "chat": chat,
    "uploads": uploads,
    "jobs_mail": jobs_mail,
}


def wait_for(port, server, log):
    deadline = time.time() + 20
    while time.time() < deadline:
        check(server.poll() is None, f"the server stopped: {read(log)}")
        try:
            socket.create_connection(("127.0.0.1", port), timeout=1).close()
            return
        except OSError:
            time.sleep(0.05)
    check(False, f"the server never listened: {read(log)}")


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read()[-3000:]


def run(carrot, name, work):
    directory = os.path.join(work, name)
    os.makedirs(directory)
    # Not beside the server's files: `uploads` is also the folder that example stores in.
    binary = os.path.join(work, "bin", name + (".exe" if os.name == "nt" else ""))
    os.makedirs(os.path.dirname(binary), exist_ok=True)
    command = [carrot, "build", os.path.join(EXAMPLES, name), "-o", binary]
    built = subprocess.run(command, capture_output=True, text=True, timeout=600)
    check(built.returncode == 0, f"build failed:\n{built.stdout}{built.stderr}")
    port = free_port()
    extra = settings(name, port)
    env = {k: v for k, v in os.environ.items() if not k.startswith("TURNIP_")}
    env.update(extra)
    log = os.path.join(directory, "server.log")
    with open(log, "w") as out:
        server = subprocess.Popen([binary], cwd=directory, env=env, stdout=out, stderr=subprocess.STDOUT)
        try:
            wait_for(port, server, log)
            SMOKE[name](port, env, log)
        except Exception as error:
            raise AssertionError(f"{error}\n--- server log ---\n{read(log)}") from error
        finally:
            server.kill()
            server.wait(timeout=10)


def main():
    carrot = os.environ.get("CARROT")
    if not carrot:
        print("set CARROT to the compiler", file=sys.stderr)
        return 2
    carrot = os.path.abspath(carrot) if os.path.exists(carrot) else shutil.which(carrot) or carrot
    names = sys.argv[1:] or list(SMOKE)
    failed = []
    work = tempfile.mkdtemp(prefix="turnip-smoke-")
    try:
        for name in names:
            started = time.time()
            try:
                run(carrot, name, work)
                print(f"ok   {name} ({time.time() - started:.1f}s)", flush=True)
            except Exception as error:
                failed.append(name)
                print(f"FAIL {name}: {error}", flush=True)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    print(f"{len(names) - len(failed)} passed, {len(failed)} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
