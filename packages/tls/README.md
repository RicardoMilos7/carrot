# tls

TLS using the platform's own stack by default (SChannel on Windows, OpenSSL 3 on Linux and macOS), or an optional pure-Carrot
TLS 1.3 backend (issues #262, #322, #878, #884; the behavior is `spec/tls.md`). Use it with `use tls`; no dependency declaration is needed.

> **This is an experiment, not a security claim.** The package has had no audit. Use a reviewed stack for anything you
> care about.

## Surface

```
Certificate, PrivateKey, TrustStore          loaded from PEM text, DER bytes, or files; freed when dropped
ClientConfig, ServerConfig, TlsVersion       verification on by default; TLS 1.2+ platform / TLS 1.3 native
TlsStream                                    a Read and Write over a TcpStream; runs the handshake
TlsError                                     every failure is a value, never a panic
backend()                                    the TLS stack of this build, as text
```

| Type | Functions |
| --- | --- |
| `Certificate` | `from_pem(str)`, `chain_from_pem(str)`, `from_der([u8])`, `load_pem_file(path)`, `load_chain_file(path)`; `to_der`, `subject`, `issuer`, `not_before`, `not_after`, `fingerprint` (SHA-256 hex), `duplicate` |
| `PrivateKey` | `from_pem(str)`, `from_der([u8])`, `load_pem_file(path)`: RSA, ECDSA, Ed25519 (not usable by a server on Windows, `spec/tls.md`, TLS1a), unencrypted |
| `TrustStore` | `system()`, `empty()`, `add(cert)`, `add_pem(str)`, `add_pem_file(path)`, `len()` |
| `ClientConfig` | `new()` (system roots), `with_trust(store)`; `min_version`, `max_version`, `alpn`, `client_certificate(chain, key)`, `insecure_skip_verify()` |
| `ServerConfig` | `new(chain, key)`, `from_pem(chain_pem, key_pem)`; `min_version`, `max_version`, `require_client_certificate(roots)` |
| `TlsStream` | `connect(tcp, server_name, config)`, `accept(tcp, config)`; `recv(buf, max)`, `send(data)`, `send_all(data)`, `close()`, `abort()`; `tls_version`, `cipher`, `alpn_protocol`, `peer_certificate`, `server_name`; `set_read_timeout`, `set_write_timeout`; `Read` and `Write` |

`tls.backend()` returns a `String` naming the stack the build uses: `SChannel` on Windows, and on Linux and macOS the
text of the linked OpenSSL (it starts with `OpenSSL 3`, for example `OpenSSL 3.0.13 30 Jan 2024`). A build of the
package with `native_tls13` alone reports `Carrot TLS 1.3`. With both provider features off it reports `none`.

Verification is on by default and cannot be turned off by accident: a client checks the server's chain against its trust
store and the certificate's names against the `server_name` it passes to `connect` (a DNS name, or an IP address matched
against the certificate's IP entries). An expired, self-signed, untrusted, or wrongly named certificate is a `TlsError`
(`CertificateInvalid` or `HostnameMismatch`). The one switch that turns it off is `insecure_skip_verify()`, which is
named for what it does.

`recv` returns `Result.Ok(0)` only after the peer's `close_notify`. A transport that ends without one is
`TlsError.UnexpectedEof`, so a connection cut by someone else does not look like a complete message. `Read.read` and
`Write.write` report the same failures as `IoError` (`UnexpectedEof` for a truncation, `InvalidData` for the rest);
use `recv` and `send` to see the `TlsError`.

A TCP read timeout set with `TcpStream.set_read_timeout` before `connect`, or `TlsStream.set_read_timeout` after it,
applies to every wait for the peer and surfaces as `TlsError.Io` with `IoErrorKind.TimedOut`
(`TlsError.is_timeout()`); the stream stays usable. No OpenSSL call blocks: waiting for the peer parks the task on the
reactor like any socket read.

### A client

```carrot
// example: client
use tls.{ClientConfig, TlsStream, TrustStore}

fn fetch(addr: str, host: str, ca_pem: str): Result<String> {
    let mut trust = TrustStore.system()
    trust.add_pem(ca_pem)?
    let config = ClientConfig.with_trust(&trust)?
    let tcp = TcpStream.connect(addr)?
    let mut stream = TlsStream.connect(tcp, host, &config)?
    stream.send_all("ping".as_bytes())?
    let mut reply = List<u8>.new()
    stream.recv(&mut reply, 1024)?
    stream.close()?
    Result.Ok(String.from_utf8_lossy(reply[0..reply.len()]))
}

fn main(): Result<()> {
    println("{}", fetch("127.0.0.1:8443", "example.test", "")?)
    Result.Ok(())
}
```

### A server

```carrot
// example: server
use tls.{Certificate, PrivateKey, ServerConfig, TlsStream}

fn serve(tcp: TcpStream, config: &ServerConfig): Result<()> {
    let mut stream = TlsStream.accept(tcp, config)?
    let mut request = List<u8>.new()
    let n = stream.recv(&mut request, 4096)?
    stream.send_all(request[0..n])?
    stream.close()?
    Result.Ok(())
}

fn main(): Result<()> {
    let chain = Certificate.load_chain_file("chain.pem")?
    let key = PrivateKey.load_pem_file("key.pem")?
    let config = ServerConfig.new(&chain, &key)?
    let listener = net.TcpListener.bind("127.0.0.1:8443")?
    let (tcp, _) = listener.accept()?
    serve(tcp, &config)
}
```

## Not provided

SNI-based certificate selection, encrypted private keys, session resumption, 0-RTT, revocation checking, DTLS, and QUIC.
See `spec/tls.md` for current protocol capabilities and backend-specific limits.

## Installing OpenSSL

Only the default Linux and macOS provider needs OpenSSL. On Windows the default provider links SChannel and nothing has to be installed.

| Platform | Stack | Install | Build setting |
| --- | --- | --- | --- |
| Windows | SChannel | nothing | nothing |
| Linux | OpenSSL 3 | `apt install libssl-dev` | none |
| macOS | OpenSSL 3 | `brew install openssl@3` | `export LIBRARY_PATH="$(brew --prefix openssl@3)/lib"` |

A library in another place is found with the linker's own variable (`LIBRARY_PATH` on Linux and macOS) or `CARROT_CC`
flags.

## OpenSSL

On Linux and macOS, `tls` links OpenSSL 3 through its `openssl` default feature, so a program that uses the package
needs the OpenSSL libraries at link time. On Windows it links SChannel instead (`spec/tls.md`, TLS1a). A program that
uses `tls` defaults to its platform provider unless explicitly configured otherwise. See `spec/tls.md`, TLS7, for details.

## Select the pure-Carrot provider

Carrot's ordinary bundled TLS package defaults to the existing platform provider:
OpenSSL on Unix and SChannel on Windows. The opt-in Carrot implementation is TLS
1.3 only. Select it for the whole application graph, including implicit `http`
dependencies, in the application's `carrot.toml`:

```toml
[official-features.tls]
default-features = false
features = ["native_tls13"]
```

Then use the normal API (`use tls`). Native TLS does not silently fall back to the
platform provider, and requesting both providers is an unsupported configuration.
TLS 1.2 version requests are rejected by the native provider, not negotiated down.
The default provider continues to support TLS 1.2 and TLS 1.3.

### Trust and credentials

The native backend uses Carrot's own X.509 and cryptographic primitives. Peer
verification is enabled by default. Clients must supply a server name (DNS or IP)
matched against the authenticated leaf certificate, and require a verified chain
to an explicit trust root. The peer must also prove possession of its certificate
key. Do not disable verification in production.

On Linux, the default trust store is a bounded PEM certificate bundle from a
known distribution path, or the explicitly selected `SSL_CERT_FILE`. If
`SSL_CERT_FILE` is set, its content is authoritative: a missing, invalid, or empty
file is an error rather than a fallback to broader trust. Directory-based
`SSL_CERT_DIR` is unsupported. On other platforms, provide a PEM bundle explicitly
or configure a `TrustStore`. The native backend does not claim to reproduce macOS
Keychain or Windows certificate trust semantics; it fails closed in the absence of
a configured trust store there.

Certificate and key parsing supports bounded DER/PEM X.509 and unencrypted
PKCS#8, PKCS#1 RSA, and SEC1 EC private keys. Only TLS 1.3 signature algorithms
compatible with the actual key are accepted (ECDSA on supported named curves,
Ed25519, RSAE-PSS); weak signature algorithms, unsupported key types and invalid
certificate chains fail verification.

The feature tests for this package can be run with:

```sh
carrot test packages/tls --no-default-features --features=native_tls13
```

See the TLS specification for backend protocol capabilities and verification limits.
