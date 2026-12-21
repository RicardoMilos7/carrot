# Structured official-format fixture suite

Run `carrot test --offline tests/stage3_formats` from the repository root. Add `--release` for the
optimized profile, or use `carrot_test_driver stage3_formats` with the built conformance driver.
Normal tests run 64 deterministic typed property cases in addition to the committed seeds and fixed byte corpus;
the scheduled Linux job uses only the typed-generator seeds as inputs for instrumentation.

| Fixture | Exercises |
| --- | --- |
| `src/fixtures/empty-list.seed` | Empty lists and an empty title |
| `src/fixtures/signed-edges.seed` | Signed integer boundaries, booleans, Unicode |
| `src/fixtures/varied.seed` | Mixed integer widths, a full list, quotes and backslashes |
| `src/fixtures/equivalent.json`, `equivalent.toml`, `equivalent.yaml`, and `equivalent.xml` | Independently written equivalent nested records |
| `src/fixtures/quoted-metadata.csv` and `quoted-metadata.ini` | Quoted Unicode and embedded newline in a flat row |
| `src/fixtures/corpus.*.hex` | Independently encoded CBOR, MessagePack, and Bincode (both profiles) documents; stores known bytes without line-ending conversions |
| `src/fixtures/release-notes.md` | Markdown rendering, HTML tree extraction, Unicode, and preservation of repeated URL query values |
| `src/fixtures/release.env` | Dotenv quotation and local substitution feeding SemVer version and requirement parsing |

The `.seed` bytes are little-endian choices for `Gen.from_bytes`. The text target compares compact and pretty JSON
and XML, round-trips TOML and YAML, and checks flat metadata with CSV and INI.
The same typed cases exercise a Markdown–HTML–URL release note, dotenv expansion
and SemVer precedence, and quoted MIME parameters. The binary target checks
CBOR, MessagePack, both Bincode profiles, and Protobuf string, boolean and
signed-varint fields. All serializers preserve the typed record, with stable re-encoding
where checked.

The separate `src/corpus.ct` test adapter passes fixed document bytes directly to the real parser after enforcing a
4 KiB input limit and validating UTF-8 for text formats. The binary documents describe
`{ meta: { title: "café", enabled: true }, values: [-1, 42] }`. The Protobuf fixture uses field 1 for the
string, field 2 for the boolean, and repeated field 3 for zigzag integers. CBOR and MessagePack encode named maps;
Bincode encodes positional fields with little-endian lengths, with zigzag variable integers in the standard profile
and fixed-width integers in the legacy profile. These bytes were authored independently of the Carrot encoders.
The tests also check ordinary incomplete-document rejection and invalid text encoding. Corpus replay does not
mutate inputs, require files outside this directory, access the network, or use instrumentation.

The two release-document workflows stay offline. One parses Markdown, reads
the rendered HTML tree, and checks URL normalization and decoded query pairs.
The other expands defined dotenv fields and checks pre-release and range
precedence through the public SemVer API. Neither reads a host-specific
configuration file or fetches a URL.

For the bounded Linux instrumentation path, use
`CARROT=/absolute/path/to/carrot CARROT_CC=clang bash .github/scripts/check-format-fuzz.sh`.
See [FZ3–FZ6](../../spec/fuzz.md) for instrumentation and replay behavior.
