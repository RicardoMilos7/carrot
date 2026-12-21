# probabilistic

Three mergeable sketches for ordinary, non-adversarial byte keys. Spare
metadata and allocation headers are not included in the reported payload
size. Identically configured sketches merge deterministically.

- **Bloom:** configured by item count and idealized false-positive rate, or
  explicit bit and probe counts. No false negatives and no removal. The
  reported expected rate is `(1 - exp(-k*n/m))^k` for uniform independent
  probes; configured and measured rates can differ. The two fixed xxHash64
  seeds are 0 and `0x9e3779b97f4a7c15`; the latter gives a coprime stride.
- **HyperLogLog:** precision 4–18, a byte per register, fixed xxHash64 seed 0,
  max-register merge, and small-range linear counting. The asymptotic
  standard error is about `1.04/sqrt(registers)`, not a worst-case bound.
- **CountMin:** frequency estimates never undercount inserted nonnegative
  weights. Ideally the additive error is at most `e*total/width` except
  with probability `exp(-depth)`, under independent uniform hashing.
  Each row uses xxHash64 seeded by the wrapping product of its index and
  the constant above. Counter overflow refuses the whole operation.

Explicit array/register access is provided for inspection. No serialized
wire format is promised; the hashes are reproducible, not keyed or
designed for hostile inputs.

Verification: `carrot test packages/probabilistic` exercises the standard
xxHash64 empty-string vector, exact bit/register/counter payloads for a
mixed UTF-8/embedded-NUL/long-key corpus generated with the reference
libxxhash XXH64 implementation, merge compatibility/rollback, and
empirical error across three seeded corpora. Count-min compares exact
weighted frequencies for both seen and unseen keys under two different
error configurations, including after merges.
