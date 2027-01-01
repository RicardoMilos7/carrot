# P-256 ECDH component vectors (#884)

The `packages/x509/src/p256_vectors.txt` fixture contains all 25 P-256 records (COUNTS 0–24) from the
NIST [ECC CDH Primitive Test Vectors](https://csrc.nist.gov/projects/cryptographic-algorithm-validation-program/component-testing),
file `KAS_ECC_CDH_PrimitiveTest.txt` (2012-11-19), in the order
`COUNT|dIUT|04+QCAVSx+QCAVSy|04+QIUTx+QIUTy|ZIUT`. The official
[ZIP](https://csrc.nist.gov/CSRC/media/Projects/Cryptographic-Algorithm-Validation-Program/documents/components/ecccdhtestvectors.zip)
SHA-256 is `5fff092551f2d72e89a3d9362711878708f9a14b502f0dfae819649105b0ea39`.
The fixture SHA-256 is `aa4950b4b0571ad0c77e8237d14a5b968e85b1d31723dded3118b166e506c939`.
This only reformats the published numeric test data; it is not NIST validation or certification.

The package tests also check [RFC 5903 §8.1](https://www.rfc-editor.org/rfc/rfc5903.html#section-8.1),
strict scalar and SEC 1 point validation, entropy-generated keys and the shared coordinate's fixed width. A separate OpenSSL witness using scalar 379 and the standard generator starts with a whole zero byte in the shared
coordinate, so dropping leading zeroes would fail the tests.

The independent `check_p256.py` witness checks all 25 NIST records with the system OpenSSL command-line tools,
then adds deterministic scalar and peer-key pairs including scalar endpoints and a leading-zero encoded scalar.
It invokes the two Carrot builds under test (LLVM, debug and release), not a copy of the Carrot algorithm. Run:

```sh
python3 tests/x509/check_p256.py --carrot target/debug/carrot
```

OpenSSL is a test oracle only; the ECDH implementation itself uses x509's existing pure-Carrot fixed-width
Montgomery arithmetic and complete projective point ladder. Correct results do not prove constant time or constitute
an external security audit.
