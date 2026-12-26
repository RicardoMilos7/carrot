# crypto

Hashing and the common cryptographic algorithms, written in pure Carrot (issue #266; the behavior is
`spec/crypto.md`). Use it with `use crypto`; no `carrot.toml` entry is needed.

```carrot
use crypto.{sha256, hmac, HashAlg, chacha20_poly1305_seal, chacha20_poly1305_open, random_bytes}

let digest = sha256("hello".as_bytes())                       // List<u8>
println("{}", digest.to_hex())

let key = random_bytes(32)
let nonce = random_bytes(12)
let sealed = chacha20_poly1305_seal(key.as_slice(), nonce.as_slice(), "header".as_bytes(), "secret".as_bytes())?
let plain = chacha20_poly1305_open(key.as_slice(), nonce.as_slice(), "header".as_bytes(), sealed.as_slice())?
```

> **This is an experiment, not a security claim.** Carrot is a personal, AI-assisted language experiment. This
> package has had no audit, no formal verification, and no side-channel testing on real hardware. It is checked
> against published test vectors and against OpenSSL, which proves it computes the right answers, not that it is safe
> to protect anything you care about. Use a reviewed library for real secrets.

## Decision: native, not a C library

The issue asked to decide native versus a C library. Every algorithm here is written in Carrot. Reasons: the package
then works on every platform the compiler does with no system library to find or link (OpenSSL is not on Windows
by default); it needs no `unsafe` and no FFI; the code is ordinary Carrot that the checker, the formatter, and the
test runner see; and a known-answer test against OpenSSL (through Python, in `carrot_test_driver regen_crypto`) gives an
independent oracle. The price is speed (see Performance). SHA-256 uses the CPU's own instructions when it has them
(`spec/cpu.md`, CPU6), but there is no AES-NI or vectorized ChaCha20. A program that needs those can bind OpenSSL or
libsodium through `carrot bindgen`.

## Surface

Byte inputs are `[u8]` views (`list.as_slice()`, `"text".as_bytes()`); byte outputs are `List<u8>`. `List<u8>` has
`to_hex()` and `to_base64()`, and `hex_decode` / `base64_decode` are in the standard library. A function that can fail
returns `Result<T, CryptoError>`.

### Hashes

```
sha256, sha224, sha512, sha384, sha3_224, sha3_256, sha3_384, sha3_512, sha1, md5   fn(data: [u8]): List<u8>
shake128, shake256                                                                   fn(data: [u8], out_len: usize): List<u8>

Sha256.new() / Sha256.new224() / Sha512.new() / Sha512.new384() / Sha3.new256() ...  an incremental hasher
hasher.update(data: [u8])        hasher.finish(): List<u8>        hasher.block_len()      hasher.output_len()

enum HashAlg { Md5, Sha1, Sha224, Sha256, Sha384, Sha512, Sha3_224, Sha3_256, Sha3_384, Sha3_512 }
blake3(data): List<u8>                      blake3_xof(data, out_len): List<u8>
blake3_keyed(key32, data): Result<List<u8>, CryptoError>
blake3_derive_key(context, material, out_len): List<u8>
Blake3.new() / Blake3.keyed(key32)? / Blake3.derive_key(context)   .update(data)   .finish()   .finish_xof(out_len)

alg.digest(data)    alg.block_len()    alg.output_len()    alg.name()
```

`md5` and `sha1` are **broken for collision resistance**. They are here for old protocols and formats (Git, legacy
HMAC-SHA1) and are named so in the code; do not use them to fingerprint input an attacker controls. A hasher must not
be used after `finish`, except `Blake3`, which can be read and then updated again.

`blake3` has no known weakness and is the fastest hash here without SHA-256 instructions, so it suits file fingerprints and content addresses. It is not a password hash.

### MACs and key derivation

```
hmac(alg, key, data): List<u8>                  hmac_verify(alg, key, data, tag): bool     // constant-time compare
Hmac.new(alg, key)   .update(data)   .finish()  // incremental
hkdf(alg, salt, ikm, info, length): Result<List<u8>, CryptoError>      // also hkdf_extract and hkdf_expand
pbkdf2(alg, password, salt, iterations, length): Result<List<u8>, CryptoError>
```

`pbkdf2` is a password-stretching function, not a memory-hard one. To store passwords, use `password` below, which
defaults to Argon2id.

### Passwords

```
password.hash(password, params): Result<String>          // the text to store, with a fresh salt
password.verify(password, encoded): Result<bool>         // constant-time comparison
password.verify_with(password, encoded, limits)          // your own PasswordLimits
password.needs_rehash(encoded, params): bool
PasswordParams.recommended() / .scrypt() / .bcrypt() / .pbkdf2()
argon2(variant, password, salt, params)    argon2_keyed(..., secret, data, params)     // RFC 9106: d, i, id
scrypt(password, salt, params)             bcrypt(password, salt16, cost)              blake2b(data, out_len)
Blake2b.new(out_len) / Blake2b.keyed(out_len, key)   .update(data)   .finish()
```

```carrot
use crypto.password
use crypto.password.{PasswordParams}

let stored = password.hash("correct horse".as_bytes(), PasswordParams.recommended())?
let ok = password.verify("correct horse".as_bytes(), stored.as_str())?
```

`recommended()` follows the OWASP password storage cheat sheet: Argon2id with 19 MiB, two passes, one lane.
`verify` reads Argon2 (`$argon2id$v=19$...`), scrypt (`$scrypt$ln=..`), bcrypt (`$2a$`, `$2b$`, `$2y$`), and PBKDF2
(`$pbkdf2-sha256$i=..`) strings. Decoding is strict, and a stored string that asks for more than `PasswordLimits`
(256 MiB, bcrypt cost 15, ...) is refused before anything is allocated, so a hostile database row cannot exhaust the
server. bcrypt reads 72 bytes at most: a longer password, or one with a NUL byte, is an error here, never silently
truncated. Build with `--release`: a debug build is many times slower.

### Ciphers and authenticated encryption

```
chacha20_poly1305_seal(key, nonce, aad, plaintext): Result<List<u8>, CryptoError>    // ciphertext || 16-byte tag
chacha20_poly1305_open(key, nonce, aad, sealed):    Result<List<u8>, CryptoError>
xchacha20_poly1305_seal / _open                                                       // 24-byte nonce
aes_gcm_seal(key, nonce, aad, plaintext) / aes_gcm_open(key, nonce, aad, sealed)      // 16/24/32-byte key, 12-byte nonce
chacha20_xor(key, nonce, counter, data)      xchacha20_xor(...)      hchacha20(key, nonce16)
aes_ctr_xor(key, iv, data)                   aes_cbc_encrypt(key, iv, plaintext)      aes_cbc_decrypt(key, iv, ciphertext)
Aes.new(key)  .encrypt_block(block)  .decrypt_block(block)                            // one 16-byte block
Poly1305.new(key)  .update(data)  .finish()      poly1305(key, data)
```

Prefer the AEADs (`*_seal` / `*_open`): they encrypt and authenticate together, and `open` returns
`CryptoError.AuthenticationFailed` and releases no plaintext when anything was changed. Never reuse a (key, nonce)
pair with ChaCha20-Poly1305 or AES-GCM. A random 24-byte nonce is safe with XChaCha20-Poly1305; a random 12-byte
nonce is only safe for about 2^32 messages per key. `aes_ctr_xor` and `aes_cbc_*` do **not** authenticate; CBC
decryption that reveals padding errors is a padding oracle, so MAC the ciphertext (encrypt-then-MAC) or use GCM.
There is no ECB mode beyond the single-block `Aes` methods.

### Key agreement and signatures

```
x25519(secret, peer_public): Result<List<u8>, CryptoError>       x25519_public_key(secret)     x25519_generate_secret()
ed25519_public_key(seed): Result<List<u8>, CryptoError>          ed25519_sign(seed, message)   // 64 bytes
ed25519_verify(public_key, message, signature): bool             ed25519_generate(): (seed, public_key)
```

`x25519` reports an all-zero result (the peer sent a low-order point) as `CryptoError.InvalidPoint`; pass the shared
secret through `hkdf` before using it as a key. `ed25519_verify` returns `false` for anything malformed (a wrong
length, a point off the curve, a scalar at or above the group order) and never panics. Ed25519 signing is
deterministic.

### Helpers

```
constant_time_eq(a, b): bool        wipe(&mut buf)        xor_bytes(a, b)        random_bytes(count): List<u8>
```

`random_bytes` takes 64 bits at a time from the operating system (`getentropy` on Unix, `rand_s` on Windows) through
`random_seed`; there is no user-space generator to seed badly.

## Constant time, and what is not

* **Passwords:** Argon2d, scrypt, and bcrypt index memory with secret-derived values by design; Argon2id does so
  only after its first half pass.
* **Constant time in the secret:** the ChaCha20, Poly1305, X25519, and Ed25519 arithmetic (add, rotate, xor, and
  multiplications of fixed width, with mask-based selection), the GHASH multiplication in GCM, `constant_time_eq`, and
  tag comparison in every `open`.
* **Not constant time:** AES looks up the S-box with a secret-dependent index, so a local attacker who shares the CPU
  cache can recover a key (the classic cache-timing attack). The package says so in the code; use ChaCha20-Poly1305
  where that attacker matters. The hashes branch only on the message length, which is not secret in any use here.
* **The compiler may not preserve it.** Constant-time code in a language whose optimizer is free to reorder is a
  best effort, and `wipe` can be optimized away. Nothing in Carrot promises either.
* **Panics.** Wrong lengths, bad tags, and malformed signatures are `Result.Err` or `false`, never panics. Integer overflow
  would panic in a checked build, so the arithmetic uses `wrapping_*` throughout.

## Performance

Measured on one machine (WSL on an ordinary x86-64 desktop; yours will differ), release build, one thread:

| operation | time |
| --- | --- |
| SHA-256, portable code | about 180 MB/s |
| SHA-256 with the CPU's instructions (Windows, Ryzen 7 5800X3D) | about 1,850 MB/s |
| BLAKE3 (Windows, one thread, portable code) | about 300 MB/s |
| SHA-512 of 1 MB | 14 ms |
| HMAC-SHA-256 of 1 KB messages | about 140 MB/s |
| ChaCha20-Poly1305 of 1 KB messages | about 150 MB/s |
| AES-256-GCM of 1 KB messages | about 70 MB/s |
| Argon2id, 19 MiB, 2 passes (Windows) | 36 to 50 ms |
| X25519 | 0.8 ms |
| Ed25519 sign / verify | 3.0 ms / 2.6 ms |
| PBKDF2-HMAC-SHA-256, 10,000 iterations | 33 ms |

A debug build is 5 to 15 times slower. Apart from SHA-256 this is well below OpenSSL, which uses AES-NI and vectorized
ChaCha20. The HMAC-SHA-256 and PBKDF2 rows were measured with the portable SHA-256, where a new password hash at the
recommended 600,000 PBKDF2 rounds takes about two seconds in a release build, so run it off the request path.

## Not here

RSA, ECDSA, P-256, TLS, X.509, and any 128-bit-nonce-misuse-resistant mode (AES-GCM-SIV). TLS and
auth protocols build on this package and belong in a later one.

## Tests

`tests/crypto/` holds about 500 known-answer vectors, each either published (RFC 4231, 5869, 6070, 7748, 8032, 8439,
FIPS 180, 197, and 202, NIST SP 800-38A and 800-38D) or produced by OpenSSL; `carrot_test_driver regen_crypto` writes them
and asserts the published ones. The password hashes have RFC 9106 and RFC 7914 vectors in their source files and
`packages/crypto/src/password_vectors.txt`, made with argon2-cffi, bcrypt, and Python's `hashlib` by
`tests/crypto/password/generate.py`. `carrot_test_driver check_crypto` runs the `tests/crypto` vectors through the package, and the `test` items in
`src/` run the calls a program makes (`carrot_test_driver check_source_tests`).
