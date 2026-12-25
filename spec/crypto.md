# Crypto

The cryptography package (stage 3, issue #266; `packages/crypto`). It is an ordinary official package
(`spec/packages.md`, PKG15-PKG18) written entirely in Carrot, so this page says which algorithms it provides, what each
function accepts and reports, and which tests witness each rule. The rule IDs are CR1-CR20. The package documentation,
`packages/crypto/README.md`, repeats the decisions for users.

**This is an experiment, not a security claim.** The package is checked against published vectors and against OpenSSL.
That shows it computes the right answers; it does not show that it resists a side channel, a fault, or a mistake in
how a program uses it. It has had no audit. (CR14)

Failures are values: a `CryptoError` in a `Result`, or `false` from a verifier, never a panic and never a compiler
diagnostic, so no registry code is involved (`tests/README.md`). The accepted behavior is pinned by the known-answer
fixtures under `tests/crypto/` and by the `test` items of `packages/crypto/src/` (run by `carrot_test_driver check_source_tests`).

## CR1. Native, not a C library (decision)

Every algorithm is Carrot. The issue asked to decide native versus a C library, and this is the decision: no system
library to find or link on any platform, no `unsafe`, no FFI, code that the checker and the test runner see, and an
independent oracle (OpenSSL through Python) to test against. The cost is speed. SHA-256 uses the CPU's own instructions
through the compiler when it has them (`spec/cpu.md`, CPU6); nothing else here does. A program that needs more binds
OpenSSL or libsodium with `carrot bindgen` (`spec/bindgen.md`).
Witnessed by `packages/crypto` having no `extern` declaration.

## CR2. Types

Inputs are `[u8]` views and outputs are `List<u8>`; a fixed-size output (a digest, a tag, a key) is a list of exactly
that many bytes. Every fallible function returns `Result<T, CryptoError>`. `CryptoError` is an error enum with the
variants `InvalidKeyLength { expected, got }`, `InvalidNonceLength { expected, got }`, `InvalidLength { what }`,
`InvalidPadding`, `InvalidInput { what }`, `AuthenticationFailed`, `InvalidSignature`, and `InvalidPoint`; its
messages are pinned by `tests/crypto/errors/scenarios.kat`.

## CR3. Hashes

`sha256`, `sha224`, `sha512`, `sha384` (FIPS 180-4), `sha3_224`, `sha3_256`, `sha3_384`, `sha3_512`, `shake128`, and
`shake256` (FIPS 202), plus `sha1` and `md5`. Every hash has a one-shot function and an incremental hasher (`Sha256`,
`Sha512`, `Sha3`, `Sha1`, `Md5`) with `update(data)` and `finish()`, and feeding a message in any chunking gives the
digest of the whole message. `finish` ends the hasher. `md5` and `sha1` are documented as broken for collision
resistance and exist only for interoperability. `HashAlg` names the ten fixed-output hashes and offers `digest`,
`block_len`, `output_len`, and `name`. Witnessed by `tests/crypto/hash/*.kat` (the empty message, `abc`, the FIPS two-block
message, every length around each block and rate boundary, one million `a`, and one-byte and seven-byte chunking).

## CR4. HMAC

`hmac(alg, key, data)` is RFC 2104 over any `HashAlg`: a key longer than the block is hashed first, a shorter key is
padded with zeros. `hmac_verify` compares in constant time. `Hmac` is the incremental form. Witnessed by
`tests/crypto/hmac/*.kat` (RFC 4231 cases 1-4, 6, and 7, empty and block-sized keys, for all ten hashes).

## CR5. HKDF and PBKDF2

`hkdf_extract`, `hkdf_expand`, and `hkdf` are RFC 5869; an empty salt is a string of zeros as long as the digest;
`hkdf_expand` with a length above 255 times the digest size is `InvalidLength`, and exactly that maximum succeeds.
`pbkdf2` is RFC 8018 with HMAC; zero iterations is `InvalidInput`. Witnessed by `tests/crypto/hkdf/*.kat` (RFC 5869
cases 1 and 3), `tests/crypto/pbkdf2/*.kat` (RFC 6070), and the `hkdf_too_long`, `hkdf_longest`, and `pbkdf2_zero`
scenarios.

## CR6. ChaCha20 and Poly1305

`chacha20_xor` is RFC 8439 (a 32-byte key, a 12-byte nonce, a 32-bit starting block counter), `hchacha20` and
`xchacha20_xor` extend the nonce to 24 bytes, and `Poly1305` / `poly1305` is the one-time authenticator (a 32-byte key
that must never authenticate two messages). A wrong key or nonce length is `InvalidKeyLength` or
`InvalidNonceLength`. Witnessed by `tests/crypto/chacha20/*.kat`, `tests/crypto/poly1305/*.kat` (RFC 8439 sections
2.4.2 and 2.5.2, the XChaCha draft's HChaCha20 vector, and every length around the 16-byte block).

## CR7. Authenticated encryption

`chacha20_poly1305_seal` / `_open` (RFC 8439 section 2.8), `xchacha20_poly1305_seal` / `_open` (a 24-byte nonce), and
`aes_gcm_seal` / `_open` (a 12-byte nonce, a 16-byte tag, a 16-, 24-, or 32-byte key). `seal` returns the ciphertext
followed by the tag. `open` checks the tag in constant time **before** it decrypts, returns `AuthenticationFailed` for
any change to the ciphertext, the tag, the nonce, or the associated data, and `InvalidLength` for input shorter than a
tag, and releases no plaintext on failure. Witnessed by `tests/crypto/aead/*.kat` (RFC 8439 section 2.8.2, the GCM
specification's test cases 1 and 2, and every block boundary), where the runner also flips a ciphertext bit, a tag bit,
and the associated data, and truncates the message, for every vector.

## CR8. AES

`Aes` is FIPS 197 for 128-, 192-, and 256-bit keys with `encrypt_block` and `decrypt_block`; any other key length is
`InvalidLength`. `aes_ctr_xor` is SP 800-38A counter mode with a 16-byte initial counter block incremented as a
big-endian 128-bit number. `aes_cbc_encrypt` and `aes_cbc_decrypt` are CBC with PKCS#7 padding: decryption of a length
that is not a non-empty multiple of 16 is `InvalidLength` and bad padding is `InvalidPadding`. CTR and CBC do not
authenticate, and the documentation says to use GCM or to MAC the ciphertext. There is no ECB mode beyond the single
block. Witnessed by `tests/crypto/aes/*.kat` (FIPS 197 appendix C, SP 800-38A F.2.1 and F.5.1, all three key sizes,
and a counter that carries out of its low byte).

## CR9. X25519

`x25519(secret, point)` is RFC 7748 (the secret is clamped, the top bit of the point is ignored). An all-zero output,
which a low-order peer point produces, is `InvalidPoint`. `x25519_public_key` multiplies the base point (u = 9), and
`x25519_generate_secret` is 32 random bytes. Witnessed by `tests/crypto/x25519/*.kat` (RFC 7748 sections 5.2 and 6.1,
and a point with the high bit set) and the `x25519_*` scenarios.

## CR10. Ed25519

`ed25519_public_key(seed)`, `ed25519_sign(seed, message)` (64 bytes, deterministic), and
`ed25519_verify(public_key, message, signature)` are RFC 8032 (the pure variant, no context, no prehash). `verify`
returns `false`, not an error, for a wrong length, a public key that is not on the curve, and a scalar at or above the
group order (so a signature has one encoding). Witnessed by `tests/crypto/ed25519/sign.kat` (RFC 8032 section 7.1 tests
1 and 2), where the runner also checks a changed signature, a changed message, and a non-canonical scalar, and by the
`ed25519_*` scenarios.

## CR11. Random bytes

`random_bytes(count)` returns `count` bytes taken from the operating system's entropy source, 64 bits at a time,
through `random_seed()` (`spec/stdlib.md`). It keeps no state, so there is nothing to seed. It is not available at
compile time (`random_seed` is E0224 there). Witnessed by the `usage` test in `packages/crypto/src/crypto.ct` and the `random_bytes` test in
`packages/crypto/src/util.ct` (the length only: random output has no fixed answer).

## CR12. Constant time

The ChaCha20, Poly1305, X25519, Ed25519, and GHASH (integer multiplications, no tables) arithmetic uses fixed-width operations and masks, with no branch and
no table index that depends on a secret; tag comparison is `constant_time_eq`. The AES S-box and round tables are indexed by secret data
and are **not** constant time against a cache-timing attacker, and the documentation says so. The hashes branch only on
the message length. These are properties of the source; Carrot does not promise that the compiler preserves them, and
nothing here tests timing.

## CR13. No panics

Integer arithmetic that can wrap uses `wrapping_*` and fixed-width masks, and every length is checked before it is
used, so no input makes a function panic. Witnessed by the error scenarios, and by the runner decoding and verifying
corrupted input for every vector without a crash.

## CR14. Not a security claim

See the top of this page. The README repeats it, and `carrot_test_driver check_crypto` fails if the README stops saying so.

## CR15. BLAKE2b

`blake2b(data, out_len)` and the incremental `Blake2b` (`new`, `keyed`, `update`, `finish`) are RFC 7693. A digest
length outside 1..=64 is `InvalidLength`, a key longer than 64 bytes `InvalidKeyLength`. Witnessed by the tests of
`packages/crypto/src/blake2b.ct` and the vectors of CR19.

## CR16. Argon2

`argon2` is RFC 9106 (version 0x13) in its three variants, and `argon2_keyed` adds the secret and the associated data.
`Argon2Params` is the memory in KiB, the passes, the lanes, and the output length; the lanes are computed one after
another, so parallelism changes the answer and not the time. Parameters outside the RFC's bounds (no pass, no lane,
memory under 8 KiB a lane, output under 4 bytes, a salt under 8) are errors. The memory is wiped before it is freed.
Witnessed by the RFC 9106 section 5 vectors (`argon2.ct`) and CR19.

## CR17. scrypt and bcrypt

`scrypt` is RFC 7914 with `N = 2^log_n`. `bcrypt(password, salt, cost)` is the `2b` computation: a 16-byte salt, a
cost of 4..=31, 23 bytes of output. The algorithm reads 72 bytes and C implementations stop at a NUL, so a longer
password or one holding a NUL is `InvalidInput`; nothing is truncated silently. Witnessed by the RFC 7914 vectors
(`scrypt.ct`, the first two) and CR19.

## CR18. Stored passwords

`password.hash` draws a fresh salt and writes `$argon2id$v=19$m=..,t=..,p=..$salt$hash` (also `argon2i`, `argon2d`),
`$scrypt$ln=..,r=..,p=..$salt$hash`, `$pbkdf2-sha256$i=..$salt$hash` (also `-sha512` and `-sha1`), or bcrypt's
`$2b$cc$..`. `recommended()` is Argon2id with m=19456, t=2, p=1 (OWASP). `verify` returns `Ok(false)` for a wrong
password, compares in constant time, and returns an error for a string it cannot read. Decoding is strict: at most 512
characters, `v=19`, the parameters in that order without leading zeros, canonical unpadded base64, a salt of 8 to 64
bytes and a digest of 16 to 128; bcrypt also accepts `$2a$` and `$2y$`. Before it computes anything, `verify` refuses
parameters above `PasswordLimits` (`standard()`: 256 MiB, 1 GiB of memory times passes, 16 lanes, bcrypt cost 15,
ten million PBKDF2 iterations); `verify_with` takes other limits. `needs_rehash` is true when the stored string is not
what `hash` would write with those parameters, including a `2a` or `2y` prefix and a string it cannot read. Witnessed
by the tests of `packages/crypto/src/password.ct` and CR19.

## CR19. Fixtures from other implementations

`packages/crypto/src/password_vectors.txt` holds BLAKE2b, Argon2, scrypt, bcrypt, and stored-string vectors made by
`tests/crypto/password/generate.py` with argon2-cffi, bcrypt, and Python's `hashlib`; `password_vectors.ct` checks all
of them and their number, with small costs so that a debug build stays fast.

## CR20. BLAKE3

`blake3(data)` is the 32-byte hash, `blake3_xof(data, out_len)` the first `out_len` bytes of the output,
`blake3_keyed(key, data)` the MAC, and `blake3_derive_key(context, material, out_len)` a derived key. The incremental
`Blake3` (`new`, `keyed`, `derive_key`, `update`, `finish`, `finish_xof`) gives the same results however the input is
split. `finish` does not consume or change the hasher: it can be read, updated, and read again. Any output length works,
0 included. A key that is not 32 bytes long is `InvalidKeyLength`. The code runs on one
thread. Input longer than a few chunks is hashed four chunks at a time, and so are their parents, with the `simd`
package's `Simd<u32, 4>` (`spec/simd.md`), which every target has; it needs no CPU detection and gives the digest of the
one-chunk code. Witnessed by the tests of `packages/crypto/src/blake3.ct`, whose vectors come from the reference
implementation.

## Tests

| Rule | Tests |
| --- | --- |
| CR1-CR14 | `tests/crypto/` (about 500 known-answer vectors and the error scenarios), run by `carrot_test_driver check_crypto` through `tests/crypto/runner`; CI runs the check |
| CR15-CR19 | the `test` items of `blake2b.ct`, `argon2.ct`, `scrypt.ct`, `password.ct`, and `password_vectors.ct` |
| CR20 | the `test` items of `blake3.ct`: hash, MAC, derived key, and extended output at 23 lengths around the block, chunk, and subtree edges, split updates, groups of chunks against single chunks for 1 to 70 chunks, and key lengths |
| CR2-CR11 | the `test` items of `packages/crypto/src/`, run by `carrot_test_driver check_source_tests` |
| provenance | `carrot_test_driver regen_crypto`: published vectors asserted against OpenSSL before any fixture is written |
