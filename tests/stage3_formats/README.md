# Structured official-format fixture suite

Run `carrot test --offline tests/stage3_formats` from the repository root. Add `--release` for the
optimized profile. The same seed bytes are used by the tests and the scheduled Linux package-fuzz job.

| Fixture | Exercises |
| --- | --- |
| `src/fixtures/empty-list.seed` | Empty lists and an empty title |
| `src/fixtures/signed-edges.seed` | Signed integer boundaries, booleans, Unicode |
| `src/fixtures/varied.seed` | Mixed integer widths, a full list, quotes and backslashes |
| `src/fixtures/equivalent.json`, `equivalent.toml`, and `equivalent.yaml` | Independently written equivalent nested records |
| `src/fixtures/quoted-metadata.csv` | Quoted Unicode and embedded newline in a flat row |

The bytes are little-endian choices for `Gen.from_bytes`, not raw parser input.
The text target compares compact and pretty JSON, TOML and YAML and round-trips the flat metadata with CSV; the binary target
checks CBOR and MessagePack. All serializers must preserve the typed record and
produce stable output on re-encoding where checked. No fixture needs files outside
this directory, a network connection, or native ASan when run as an ordinary test.

For the bounded Linux instrumentation path, use
`CARROT=/absolute/path/to/carrot CARROT_CC=clang bash .github/scripts/check-format-fuzz.sh`.
See [FZ3–FZ6](../../spec/fuzz.md) for instrumentation and replay behavior.
