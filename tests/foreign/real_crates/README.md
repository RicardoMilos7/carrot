# Published Rust crate acceptance

These native integration programs import actual crates.io releases directly.
No substitute Rust library, handwritten facade, or test-only binding is linked.
They cover binary byte slices and fallible decoding, owned/mutable trait and
struct methods, URL parsing and IDNA, deterministic seeded random state, and
Unicode scalar arguments.

| Crate | Pinned release | Verified reference output |
| --- | --- | --- |
| base64 | 0.22.1 | `base64: Q2Fycm90AP8=` |
| hex | 0.4.3 | `hex: 436172726f7400ff` |
| url | 2.5.4 | `url: example.com /a` |
| fastrand | 2.3.0 | `fastrand: false c65f085215a65b7e` |
| unicode-ident | 1.0.24 | `unicode-ident: PASS` |
| serde_json | 1.0.145 | `serde_json typed native PASS` |
| uuid | 1.18.1 | `uuid typed native PASS` |
| semver | 1.0.27 | `semver typed native PASS` |
| regex-lite | 0.1.9 | `regex-lite: 7` |
| bytes | 1.12.2 | `bytes: 0:255` |
| chrono (std) | 0.4.42 | `chrono: 2024-3-1` |
| time | 0.3.44 | `time: 2024-1` |

The first four and last four outputs were independently generated using the same public
versions with Rust 1.100.0. Each Carrot program also checks error cases and
additional invariants. serde_json exercises type aliases, typed generic serde entry points,
nested Unicode, object maps and transferred values; UUID tests variant tags, fixed-array fields,
formatting and weak-feature portable pinning without enabling Wasm Rust code on native targets;
semver checks version requirements and errors, plus Display formatting. The lockfiles pin the graph on Linux and Windows
(x86-64/ARM64) and Apple Silicon macOS. Target pins are not proof that the
program has run on every target.

Run with a native Carrot compiler, curl, Cargo, Rust 1.100.0 and your native
linker:

```sh
python3 tests/foreign/check_public_crates.py --carrot target/ci/carrot
```

By default the matrix fetches the checked-in crate graph, explicitly adds
the same Rust dependency offline, and asserts that its completion, hover,
signature and real Rust source definition work before any app build.
It also type-checks immediately, verifies the add has not linked the native
shim, executes the native app, compares exact output, and checks that the
lock did not change. Use `--case base64` to run a single case; repeat the flag
to select several. Use `--fresh` to resolve a new manifest with no existing
pins. To prohibit downloads entirely, supply `--offline-cache` with the
`target/carrot/foreign/v1/crates-artifacts` directory from an earlier fetch.

The ordinary fetch is still metadata/archive-only. Explicit add is the trust
boundary for these crates: Cargo rustdoc may execute build scripts and
procedural macros during generation. The app itself executes only after the
explicit native run.


The regex test exercises explicit borrowed observer chains such as
`re.find_then_as_str(haystack)` and
`captures.captures_then_get_then_as_str(haystack, index)`. These call only the named
upstream operations within one Rust lifetime scope, flatten absent Option values,
and return owned strings without transferring a Match or Captures reference.
The bytes test exercises Buf/BufMut trait methods, endianness and insufficient
data errors. Chrono and time cover leap-year validity, weekday calculations,
and date arithmetic.
