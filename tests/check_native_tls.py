#!/usr/bin/env python3
"""TLS9-11: run existing TLS/HTTPS sources against the opt-in provider.

Only provider-specific diagnostic text has a separate oracle. The original
source and expected output are untouched, and all compatible sections run.
The TLS1.2 cases are intentionally excluded: native config tests prove that
both version setters reject it instead of silently falling back.
"""
import argparse
import difflib
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TLS = ROOT / "tests/s3_tls/conformance"
HTTP = ROOT / "tests/s3_http/tls"
OVERRIDE = '\n[official-features.tls]\ndefault-features = false\nfeatures = ["native_tls13"]\n'


def run(cmd, cwd, env, timeout=300):
    result = subprocess.run(
        list(map(str, cmd)), cwd=cwd, env=env, text=True,
        encoding="utf-8", stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
    )
    if result.returncode:
        raise AssertionError(f"{cmd}: {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result.stdout.splitlines()


def expected(source):
    return [line.removeprefix("//> ").removeprefix("//>") for line in
            (source / "src/main.ct").read_text(encoding="utf-8").splitlines()
            if line.startswith("//>")]


def compare(name, got, want):
    if got != want:
        diff = "\n".join(difflib.unified_diff(want, got, fromfile="expected", tofile="actual", lineterm=""))
        raise AssertionError(f"{name}: mismatched output\n{diff}")
    print(f"{name}: {len(got)} exact lines")


def native_tls_expected():
    lines = expected(TLS)
    # Checked alternatives, each attached to the exact original output line.
    replacements = {
        "garbage der: BadCertificate (bad certificate: the bytes are not a DER certificate)":
            "garbage der: BadCertificate (bad certificate: malformed DER at byte 0: expected tag 0x30, found 0x6e)",
        "empty der: BadCertificate (bad certificate: the DER input is empty)":
            "empty der: BadCertificate (bad certificate: malformed DER at byte 0: expected tag 0x30, found the end of the input)",
        "encrypted key: BadKey (bad private key: encrypted private keys are not supported)":
            "encrypted key: BadKey (bad private key: private key exceeds the byte limit or is encrypted)",
        "empty key: BadKey (bad private key: no private key found in the PEM text)":
            "empty key: BadKey (bad private key: malformed PEM: no private key block)",
        "plain text key: BadKey (bad private key: no private key found in the PEM text)":
            "plain text key: BadKey (bad private key: malformed PEM: no private key block)",
        "certificate as key: BadKey (bad private key: no private key found in the PEM text)":
            "certificate as key: BadKey (bad private key: malformed PEM: no private key block)",
        "garbage der key: BadKey (bad private key: the bytes are not a DER private key)":
            "garbage der key: BadKey (bad private key: the bytes are not a supported DER private key)",
        "empty der key: BadKey (bad private key: the DER input is empty)":
            "empty der key: BadKey (bad private key: the bytes are not a supported DER private key)",
        "expired: CertificateInvalid (certificate verification failed: certificate has expired)":
            "expired: CertificateInvalid (certificate verification failed: certificate has expired: CN=localhost)",
        "self-signed: CertificateInvalid (certificate verification failed: self-signed certificate)":
            "self-signed: CertificateInvalid (certificate verification failed: no trusted issuer found for: CN=localhost)",
    }
    for case in ("unknown authority", "system trust store", "intermediate missing from the chain"):
        replacements[f"{case}: CertificateInvalid (certificate verification failed: unable to get local issuer certificate)"] = (
            f"{case}: CertificateInvalid (certificate verification failed: no trusted issuer found for: CN=localhost)"
        )
    for original in replacements:
        assert lines.count(original) == 1, original
    begin = lines.index("== versions (TLS3)")
    end = lines.index("== mutual TLS (TLS3)")
    del lines[begin:end]
    return [replacements.get(line, line) for line in lines]


def native_http_expected():
    lines = expected(HTTP)
    replacements = {
        "unknown authority: https connection failed: certificate verification failed: unable to get local issuer certificate tls=true verification=true kind=CertificateInvalid":
            "unknown authority: https connection failed: certificate verification failed: no trusted issuer found for: CN=localhost tls=true verification=true kind=CertificateInvalid",
        "expired: https connection failed: certificate verification failed: certificate has expired tls=true verification=true kind=CertificateInvalid":
            "expired: https connection failed: certificate verification failed: certificate has expired: CN=localhost tls=true verification=true kind=CertificateInvalid",
        "self-signed: https connection failed: certificate verification failed: self-signed certificate tls=true verification=true kind=CertificateInvalid":
            "self-signed: https connection failed: certificate verification failed: no trusted issuer found for: CN=localhost tls=true verification=true kind=CertificateInvalid",
    }
    for original in replacements:
        assert lines.count(original) == 1, original
    return [replacements.get(line, line) for line in lines]


def imports(binary, env):
    if sys.platform == "darwin":
        command = ["otool", "-L", binary]
    elif sys.platform == "win32":
        command = ["llvm-readobj", "--coff-imports", binary]
    else:
        command = ["readelf", "-d", binary]
    linked = "\n".join(run(command, ROOT, env)).lower()
    for forbidden in ("libssl", "libcrypto", "secur32.dll", "security.framework"):
        if forbidden in linked:
            raise AssertionError(f"{binary} links system TLS provider {forbidden}:\n{linked}")
    # Also inspect symbols: a dynamic-library-name-only check could miss a
    # statically resolved provider. Windows COFF imports already include names.
    if sys.platform == "darwin":
        symbols = "\n".join(run(["nm", "-g", binary], ROOT, env))
    elif sys.platform == "win32":
        symbols = linked
    else:
        symbols = "\n".join(run(["readelf", "--wide", "-Ws", binary], ROOT, env))
    forbidden_symbol = re.compile(
        r"(?<![A-Za-z0-9_])_?(?:SSL_[A-Za-z0-9_]+|BIO_[A-Za-z0-9_]+|EVP_[A-Za-z0-9_]+|"
        r"OpenSSL_version(?:_num)?|InitializeSecurityContext[A-Z]?|AcquireCredentialsHandle[A-Z]?|"
        r"AcceptSecurityContext|SecTrustEvaluate(?:WithError)?|SSLHandshake)(?:@\S+)?(?![A-Za-z0-9_])",
        re.IGNORECASE,
    )
    hit = forbidden_symbol.search(symbols)
    if hit:
        raise AssertionError(f"{binary} references a system TLS provider symbol: {hit.group()}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", type=Path, default=ROOT / "target/ci/carrot")
    parser.add_argument("--profile", choices=["debug", "release", "both"], default="both")
    args = parser.parse_args()
    carrot = args.carrot.resolve()
    if sys.platform == "win32" and carrot.suffix != ".exe" and not carrot.exists():
        carrot = carrot.with_suffix(".exe")
    env = os.environ.copy()
    env["CARROT_PACKAGES"] = str(ROOT / "packages")
    env["CARROT_NO_VERDICT_CACHE"] = "1"
    env.pop("SSL_CERT_DIR", None)
    # Explicit, unrelated CA bundle avoids relying on the host's trust policy.
    env["SSL_CERT_FILE"] = str(TLS / "src/certs/self_signed.pem")
    with tempfile.TemporaryDirectory(prefix="carrot-native-tls-") as temp:
        temp = Path(temp)
        for folder, source in (("tls", TLS), ("http", HTTP)):
            dest = temp / folder
            shutil.copytree(source, dest, ignore=shutil.ignore_patterns("target", "carrot.lock"))
            manifest = dest / "carrot.toml"
            with manifest.open("a", encoding="utf-8") as f:
                f.write(OVERRIDE)
        for profile in (("debug", "release") if args.profile == "both" else (args.profile,)):
            flags = ["--release"] if profile == "release" else []
            run([carrot, "test", ROOT / "packages/tls", "--lib", "--no-default-features", "--features=native_tls13", *flags],
                ROOT, env, timeout=900)
            for folder in ("tls", "http"):
                project = temp / folder
                exe = temp / f"{folder}-{profile}"
                if sys.platform == "win32":
                    exe = exe.with_suffix(".exe")
                run([carrot, "build", project, "-o", exe, *flags], ROOT, env, timeout=900)
                imports(exe, env)
                if folder == "tls":
                    got = run([exe, "loading"], project, env)
                    for section in ("data", "names", "verify", "mutual", "endings", "bad"):
                        got += run([exe, "handshake", section], project, env)
                    compare(f"native TLS {profile}", got, native_tls_expected())
                else:
                    compare(f"native HTTPS {profile}", run([exe], project, env), native_http_expected())
    print(f"{args.profile}: provider-free TLS + HTTPS conformance and native tests passed.")


if __name__ == "__main__":
    main()
