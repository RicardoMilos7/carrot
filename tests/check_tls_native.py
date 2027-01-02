#!/usr/bin/env python3
"""Exercise the native-only TLS 1.3 public API with actual local OpenSSL peers (#884).

Python's ssl module provides the OpenSSL socket peer with no subprocess protocol
assumptions. OpenSSL s_client separately pins groups and TLS 1.3 cipher suites,
including an independently observed HelloRetryRequest. The native binary's
import table is checked before any connection. No public network is used.
"""

import argparse
import concurrent.futures
import contextlib
import hashlib
import os
from pathlib import Path
import re
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SIZE = 70000
PAYLOAD = bytes((i * 13 + 19) % 251 for i in range(SIZE))
TIMEOUT = 90
HRR_RANDOM = bytes.fromhex("cf21ad74e59a6111be1d8c021e65b891c2a211167abb8c5e079e09e2c8a8339c")


def require(condition, reason):
    if not condition:
        raise AssertionError(reason)


def transcript(output, errors):
    return f"stdout:\n{output}\nstderr:\n{errors}"


def run_tool(command, **kwargs):
    return subprocess.run(command, timeout=TIMEOUT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kwargs)


def stage_certificates(root, directory):
    source = root / "tests/s3_tls/conformance/src/certs"
    shutil.copyfile(source / "root.pem", directory / "root.pem")
    shutil.copyfile(source / "inter.pem", directory / "inter.pem")
    for name in ("server", "rsa", "ed25519", "client", "wrong_host", "expired", "self_signed"):
        leaf = (source / f"{name}.pem").read_bytes()
        chain = leaf + ((source / "inter.pem").read_bytes() if name == "server" else b"")
        (directory / f"{name}.chain.pem").write_bytes(chain)
        (directory / f"{name}.pem").write_bytes(leaf)
        shutil.copyfile(source / f"{name}.key", directory / f"{name}.key")
    # The intermediate is needed for the ordinary server's chain, but deliberately absent here.
    shutil.copyfile(source / "server.pem", directory / "missing_intermediate.chain.pem")
    shutil.copyfile(source / "server.key", directory / "missing_intermediate.key")


def fingerprint(directory, identity):
    pem = (directory / f"{identity}.pem").read_text(encoding="ascii")
    return hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem)).hexdigest()


def base_context(server):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER if server else ssl.PROTOCOL_TLS_CLIENT)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.maximum_version = ssl.TLSVersion.TLSv1_3
    return context


def server_context(directory, identity, group, auth):
    context = base_context(True)
    context.load_cert_chain(directory / f"{identity}.chain.pem", directory / f"{identity}.key")
    context.set_alpn_protocols(["h2", "http/1.1"])
    context.set_ecdh_curve(group)
    if auth:
        context.verify_mode = ssl.CERT_REQUIRED
        context.load_verify_locations(cafile=directory / "root.pem")
    observed = {"sni": None, "hrr": False}
    context.set_servername_callback(lambda sock, server_name, ctx: observed.update(sni=server_name))
    # CPython exposes OpenSSL's handshake-message callback when available. It
    # observes the actual ServerHello random, not a local engine state flag.
    if hasattr(context, "_msg_callback"):
        def message(sock, direction, version, content_type, msg_type, data):
            if direction == "write" and int(msg_type) == 2 and data[6:38] == HRR_RANDOM:
                observed["hrr"] = True
        context._msg_callback = message
        observed["trace_available"] = True
    else:
        observed["trace_available"] = False
    return context, observed


def client_context(directory, group, identity):
    context = base_context(False)
    context.load_verify_locations(cafile=directory / "root.pem")
    context.set_alpn_protocols(["http/1.1", "h2"])
    context.set_ecdh_curve(group)
    if identity != "none":
        context.load_cert_chain(directory / f"{identity}.chain.pem", directory / f"{identity}.key")
    return context


def receive_exact(connection, expected):
    result = bytearray()
    while len(result) < len(expected):
        data = connection.recv(min(4093, len(expected) - len(result)))
        require(data, f"unexpected EOF at byte {len(result)} of {len(expected)}")
        result.extend(data)
    require(bytes(result) == expected, "peer transfer differs from the exact binary payload")


def negotiation(output, expected_alpn="h2"):
    match = re.search(r"^NEGOTIATED version=(\S+) cipher=(\S+) alpn=(\S+) sni=(\S+) peer=(\S+)$", output, re.MULTILINE)
    require(match is not None, f"missing native negotiation receipt: {output}")
    version, cipher, alpn, sni, peer = match.groups()
    require(version == "TLSv1.3" and alpn == expected_alpn, f"unexpected native TLS/ALPN: {match.group()}")
    return cipher, sni, peer


def native_client(binary, directory, identity="server", group="X25519", host="localhost", client_id="none", trust="root", ending="clean", rejection=None):
    context, observed = server_context(directory, identity, group, client_id != "none")
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(30)
        port = listener.getsockname()[1]

        def peer():
            try:
                accepted, _ = listener.accept()
                with accepted:
                    accepted.settimeout(TIMEOUT)
                    with context.wrap_socket(accepted, server_side=True) as tls:
                        if rejection:
                            # TLS 1.3 verification failure may follow the peer's
                            # Finished. It must not reach the application protocol.
                            data = tls.recv(1)
                            require(not data, "native client emitted application data despite failed verification")
                            return
                        observed["cipher"] = tls.cipher()[0]
                        require(tls.version() == "TLSv1.3" and tls.selected_alpn_protocol() == "h2", "OpenSSL server negotiation mismatch")
                        if client_id != "none":
                            observed["peer"] = hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest()
                            require(observed["peer"] == fingerprint(directory, client_id), "OpenSSL server received wrong client certificate")
                        receive_exact(tls, PAYLOAD)
                        for at in range(0, len(PAYLOAD), 4093):
                            tls.sendall(PAYLOAD[at:at + 4093])
                        if ending == "truncate":
                            socket.close(tls.detach())
                        else:
                            tls.unwrap().close()
            except (ssl.SSLError, ConnectionError) as error:
                if not rejection:
                    raise
                observed["rejection"] = str(error)

        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            task = pool.submit(peer)
            result = run_tool([str(binary), "client", f"127.0.0.1:{port}", str(directory), host, client_id, trust, ending], text=True)
            if rejection:
                require(result.returncode != 0 and rejection in result.stderr, transcript(result.stdout, result.stderr))
                require("PAYLOAD OK" not in result.stdout, transcript(result.stdout, result.stderr))
            else:
                require(result.returncode == 0, transcript(result.stdout, result.stderr))
            task.result(timeout=TIMEOUT)
    if rejection:
        return
    cipher, _, fingerprint_received = negotiation(result.stdout)
    expect_name = None if host == "127.0.0.1" else host
    expect_identity = "server" if identity == "missing_intermediate" else identity
    require(observed["sni"] == expect_name, f"OpenSSL received wrong SNI: {observed}")
    require(cipher == observed["cipher"] and fingerprint_received == fingerprint(directory, expect_identity), f"peer certificate or cipher mismatch: {observed} {result.stdout}")
    require(f"PAYLOAD OK {SIZE}" in result.stdout and ("TRUNCATED" if ending == "truncate" else "CLEAN EOF") in result.stdout, result.stdout)
    if group == "prime256v1" and observed["trace_available"]:
        require(observed["hrr"], "P-256-only OpenSSL server did not observe a real HelloRetryRequest")


@contextlib.contextmanager
def native_server(binary, directory, identity, auth):
    # Files (not pipes) allow bounded readiness polling on Windows and POSIX and
    # prevent the server from deadlocking if it emits a diagnostic.
    out = directory / "native-server.stdout"
    err = directory / "native-server.stderr"
    with out.open("wb") as stdout, err.open("wb") as stderr:
        process = subprocess.Popen([str(binary), "server", str(directory), identity, auth], stdout=stdout, stderr=stderr)
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                match = re.search(r"^READY (\d+)$", out.read_text(encoding="utf-8"), re.MULTILINE)
                if match:
                    yield process, int(match.group(1)), out, err
                    return
                if process.poll() is not None:
                    break
                time.sleep(0.02)
            raise AssertionError("native server failed to announce readiness: " + transcript(out.read_text(), err.read_text()))
        except Exception as error:
            # Include the native peer's diagnostic even when OpenSSL fails first.
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)
            raise AssertionError(f"{error}\n{transcript(out.read_text(), err.read_text())}") from error
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)


def finish_server(process, output, errors, expected_peer, cipher=None):
    status = process.wait(timeout=TIMEOUT)
    stdout, stderr = output.read_text(), errors.read_text()
    require(status == 0, transcript(stdout, stderr))
    actual_cipher, sni, peer = negotiation(stdout)
    require(sni == "localhost" and peer == expected_peer and (cipher is None or actual_cipher == cipher), transcript(stdout, stderr))
    require(f"PAYLOAD OK {SIZE}" in stdout, transcript(stdout, stderr))


def openssl_python_client(binary, directory, identity="server", group="X25519", client_id="none", auth="none", rejection=False):
    context = client_context(directory, group, client_id)
    with native_server(binary, directory, identity, auth) as (process, port, out, err):
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=TIMEOUT) as connection:
                with context.wrap_socket(connection, server_hostname="localhost") as tls:
                    tls.settimeout(TIMEOUT)
                    if not rejection:
                        require(tls.version() == "TLSv1.3" and tls.selected_alpn_protocol() == "h2", "OpenSSL client negotiation mismatch")
                        require(hashlib.sha256(tls.getpeercert(binary_form=True)).hexdigest() == fingerprint(directory, identity), "OpenSSL client saw wrong certificate")
                    cipher = tls.cipher()[0]
                    tls.sendall(PAYLOAD)
                    if rejection:
                        # A TLS1.3 client may report handshake completion before
                        # the server judges its client certificate. No app data can pass.
                        require(not tls.recv(1), "native server accepted unauthenticated application data")
                    else:
                        receive_exact(tls, PAYLOAD)
                        require(tls.recv(1) == b"", "native server omitted clean close_notify")
                        tls.unwrap().close()
        except (ssl.SSLError, ConnectionError):
            if not rejection:
                raise
        if rejection:
            status = process.wait(timeout=TIMEOUT)
            stdout, stderr = out.read_text(), err.read_text()
            require(status != 0 and "NEGOTIATED" not in stdout and "PAYLOAD OK" not in stdout, transcript(stdout, stderr))
            require("certificate" in stderr.lower(), transcript(stdout, stderr))
        else:
            peer = fingerprint(directory, client_id) if client_id != "none" else "-"
            finish_server(process, out, err, peer, cipher)


def openssl_cli_client(binary, directory, openssl, group, suite, hrr=False):
    with native_server(binary, directory, "server", "none") as (process, port, out, err):
        trace = directory / "openssl-messages.txt"
        command = [
            openssl, "s_client", "-connect", f"127.0.0.1:{port}", "-tls1_3", "-quiet", "-verify_return_error",
            "-CAfile", str(directory / "root.pem"), "-verify_hostname", "localhost", "-servername", "localhost",
            "-alpn", "http/1.1,h2", "-groups", group, "-ciphersuites", suite, "-msg", "-msgfile", str(trace),
        ]
        result = run_tool(command, input=PAYLOAD)
        require(result.returncode == 0, result.stderr.decode(errors="replace"))
        require(result.stdout == PAYLOAD, f"OpenSSL CLI transfer differs: {len(result.stdout)} bytes, stderr={result.stderr!r}")
        finish_server(process, out, err, "-", suite)
        if hrr:
            hex_trace = re.sub(r"\s+", "", trace.read_text(encoding="utf-8").lower())
            require(HRR_RANDOM.hex() in hex_trace, "OpenSSL CLI trace did not contain the TLS 1.3 HRR random")


def openssl_cli_server(binary, directory, openssl, group, suite, hrr=False):
    out = directory / "openssl-server.stdout"
    err = directory / "openssl-server.stderr"
    trace = directory / "openssl-server-messages.txt"
    command = [
        openssl, "s_server", "-accept", "127.0.0.1:0", "-naccept", "1", "-www", "-tls1_3",
        "-cert", str(directory / "server.pem"), "-cert_chain", str(directory / "inter.pem"), "-key", str(directory / "server.key"),
        "-alpn", "http/1.1", "-groups", group, "-ciphersuites", suite, "-msg", "-msgfile", str(trace),
    ]
    with out.open("wb") as stdout, err.open("wb") as stderr:
        process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr)
        try:
            port = None
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                match = re.search(r"^ACCEPT 127\.0\.0\.1:(\d+)$", out.read_text(errors="replace") + err.read_text(errors="replace"), re.MULTILINE)
                if match:
                    port = int(match.group(1))
                    break
                if process.poll() is not None:
                    break
                time.sleep(0.02)
            require(port is not None, "OpenSSL server did not announce its bound port: " + transcript(out.read_text(), err.read_text()))
            result = run_tool([str(binary), "client", f"127.0.0.1:{port}", str(directory), "localhost", "none", "root", "http"], text=True)
            require(result.returncode == 0 and "HTTP PAYLOAD OK" in result.stdout, transcript(result.stdout, result.stderr))
            cipher, _, peer = negotiation(result.stdout, expected_alpn="http/1.1")
            require(cipher == suite and peer == fingerprint(directory, "server"), transcript(result.stdout, result.stderr))
            require(process.wait(timeout=TIMEOUT) == 0, transcript(out.read_text(), err.read_text()))
            if hrr:
                hex_trace = re.sub(r"\s+", "", trace.read_text(encoding="utf-8").lower())
                require(HRR_RANDOM.hex() in hex_trace, "OpenSSL server trace did not contain the TLS 1.3 HRR random")
        finally:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=10)


def locate_openssl(override):
    if override:
        choices = [override]
    else:
        choices = [os.environ.get("OPENSSL"), "/opt/homebrew/opt/openssl@3/bin/openssl", "/usr/local/opt/openssl@3/bin/openssl", shutil.which("openssl")]
    for choice in filter(None, choices):
        try:
            result = run_tool([str(choice), "version"], text=True)
            if result.returncode == 0 and result.stdout.startswith("OpenSSL 3."):
                return str(choice), result.stdout.strip()
        except OSError:
            pass
    raise AssertionError("OpenSSL 3 command-line tool is required for the native interop matrix; pass --openssl")


def audit_imports(binary):
    if sys.platform == "win32":
        tool = shutil.which("llvm-readobj") or shutil.which("dumpbin")
        require(tool, "llvm-readobj or dumpbin is required for the native-only import check")
        command = [tool, "--coff-imports", str(binary)] if "llvm-readobj" in tool else [tool, "/DEPENDENTS", str(binary)]
    elif sys.platform == "darwin":
        command = ["otool", "-L", str(binary)]
    else:
        command = ["readelf", "-d", str(binary)]
    result = run_tool(command, text=True)
    require(result.returncode == 0, result.stderr)
    imports = result.stdout.lower()
    for forbidden in ("libssl", "libcrypto", "secur32.dll", "security.framework", "libtls"):
        require(forbidden not in imports, f"native-only binary imports {forbidden}: {imports}")
    print("IMPORTS OK (no system TLS library)", flush=True)


def rsa_issuer_peer(binary, directory, openssl):
    # The static RSA leaf has an ECDSA issuer. Generate a short-lived independent
    # RSA-issued certificate to exercise PKCS#1 SHA256 certificate signatures
    # while the TLS 1.3 CertificateVerify itself still uses RSA-PSS.
    case = Path(tempfile.mkdtemp(prefix="rsa-issuer-", dir=directory))
    commands = [
        ["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-sha256", "-days", "2",
         "-subj", "/CN=Carrot TLS practice root", "-addext", "basicConstraints=critical,CA:TRUE",
         "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", str(case / "root.key"),
         "-out", str(case / "root.pem")],
        ["req", "-new", "-newkey", "rsa:2048", "-nodes", "-sha256", "-subj", "/CN=localhost",
         "-keyout", str(case / "server.key"), "-out", str(case / "server.csr")],
        ["x509", "-req", "-in", str(case / "server.csr"), "-CA", str(case / "root.pem"),
         "-CAkey", str(case / "root.key"), "-CAcreateserial", "-days", "1", "-sha256",
         "-extfile", str(case / "extensions.cnf"), "-out", str(case / "server.pem")],
    ]
    (case / "extensions.cnf").write_text(
        "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
        "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n", encoding="ascii")
    for command in commands:
        result = run_tool([openssl, *command], text=True)
        require(result.returncode == 0, transcript(result.stdout, result.stderr))
    result = run_tool([openssl, "x509", "-in", str(case / "server.pem"), "-noout", "-text"], text=True)
    require(result.returncode == 0 and "sha256WithRSAEncryption" in result.stdout, transcript(result.stdout, result.stderr))
    shutil.copyfile(case / "server.pem", case / "server.chain.pem")
    native_client(binary, case)
    openssl_python_client(binary, case)


def exercise(binary, directory, openssl, selected=None):
    cases = [
        ("client-x25519-ecdsa", lambda: native_client(binary, directory)),
        ("client-p256-hrr-rsa", lambda: native_client(binary, directory, identity="rsa", group="prime256v1")),
        ("client-ed25519-ip", lambda: native_client(binary, directory, identity="ed25519", host="127.0.0.1")),
        ("client-mtls", lambda: native_client(binary, directory, client_id="client")),
        ("rsa-issuer-pkcs1", lambda: rsa_issuer_peer(binary, directory, openssl)),
        ("client-truncation", lambda: native_client(binary, directory, ending="truncate")),
        ("client-untrusted", lambda: native_client(binary, directory, trust="empty", rejection="certificate verification failed")),
        ("client-wrong-host", lambda: native_client(binary, directory, host="other.example", rejection="does not match the host")),
        ("client-expired", lambda: native_client(binary, directory, identity="expired", rejection="certificate verification failed")),
        ("client-missing-intermediate", lambda: native_client(binary, directory, identity="missing_intermediate", rejection="certificate verification failed")),
        ("client-aes128", lambda: openssl_cli_server(binary, directory, openssl, "X25519", "TLS_AES_128_GCM_SHA256")),
        ("client-aes256", lambda: openssl_cli_server(binary, directory, openssl, "P-256", "TLS_AES_256_GCM_SHA384", hrr=True)),
        ("client-chacha", lambda: openssl_cli_server(binary, directory, openssl, "X25519", "TLS_CHACHA20_POLY1305_SHA256")),
        ("server-x25519-ecdsa", lambda: openssl_python_client(binary, directory)),
        ("server-p256-rsa", lambda: openssl_python_client(binary, directory, identity="rsa", group="prime256v1")),
        ("server-ed25519", lambda: openssl_python_client(binary, directory, identity="ed25519")),
        ("server-mtls", lambda: openssl_python_client(binary, directory, client_id="client", auth="require")),
        ("server-mtls-missing", lambda: openssl_python_client(binary, directory, auth="require", rejection=True)),
        ("server-aes128", lambda: openssl_cli_client(binary, directory, openssl, "X25519", "TLS_AES_128_GCM_SHA256")),
        ("server-aes256", lambda: openssl_cli_client(binary, directory, openssl, "P-256", "TLS_AES_256_GCM_SHA384")),
        ("server-chacha", lambda: openssl_cli_client(binary, directory, openssl, "X25519", "TLS_CHACHA20_POLY1305_SHA256")),
        ("server-hrr", lambda: openssl_cli_client(binary, directory, openssl, "ffdhe2048:P-256", "TLS_AES_128_GCM_SHA256", hrr=True)),
    ]
    audit_imports(binary)
    count = 0
    for name, run in cases:
        if selected and name not in selected:
            continue
        start = time.monotonic()
        try:
            run()
        except Exception as error:
            raise RuntimeError(f"{name} failed: {error}") from error
        print(f"PASS {name} ({time.monotonic() - start:.2f}s)", flush=True)
        count += 1
    require(count > 0, "no interoperability cases selected")
    print(f"Native TLS 1.3 interoperability passed {count} cases", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, help="compiler binary; required unless --binary is set")
    parser.add_argument("--binary", type=Path, help="an already-built native fixture (local diagnostics)")
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--openssl", help="OpenSSL 3 command-line path")
    parser.add_argument("--profile", choices=("debug", "release", "both"), default="both")
    parser.add_argument("--case", action="append", help="run a particular named case (repeatable)")
    args = parser.parse_args()
    require(ssl.OPENSSL_VERSION.startswith("OpenSSL ") and ssl.HAS_TLSv1_3, f"Python must use OpenSSL with TLS 1.3: {ssl.OPENSSL_VERSION}")
    openssl, version = locate_openssl(args.openssl)
    print(f"Peers: Python {ssl.OPENSSL_VERSION}; CLI {version}", flush=True)
    with tempfile.TemporaryDirectory(prefix="carrot-native-tls-") as temporary:
        directory = Path(temporary)
        stage_certificates(args.root.resolve(), directory)
        if args.binary:
            exercise(args.binary.resolve(), directory, openssl, args.case)
        else:
            require(args.carrot, "--carrot is required unless --binary is set")
            root = args.root.resolve()
            carrot = args.carrot.resolve()
            if sys.platform == "win32" and not carrot.exists() and carrot.suffix != ".exe":
                carrot = carrot.with_suffix(".exe")
            for profile in ("debug", "release") if args.profile == "both" else (args.profile,):
                binary = directory / f"native-interop-{profile}{'.exe' if sys.platform == 'win32' else ''}"
                command = [str(carrot), "build", str(root / "tests/tls_native/interop"), "-j", "1", "--locked", "-o", str(binary)]
                if profile == "release":
                    command.append("--release")
                subprocess.run(command, env={**os.environ, "CARROT_PACKAGES": str(root / "packages"), "CARROT_JOBS": "1"}, check=True, timeout=600)
                print(f"PROFILE {profile}", flush=True)
                exercise(binary, directory, openssl, args.case)


if __name__ == "__main__":
    main()
