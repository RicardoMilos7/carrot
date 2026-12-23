# Reparse of built-in derives after a declaration edit (#2027)

```sh
python3 benches/compiler/derive_cache/measure.py /path/to/main/carrot /path/to/candidate/carrot --parent /path/to/pre-derive/carrot
```

This creates a temporary package with 63 four-field records, each deriving `Serialize` and
`Deserialize`. Alternately add/remove an unrelated function and run a new `carrot check -v .`
process per compiler with one job and isolated target directories. Discard iterations 0 and 1;
use the median of the seven measured entries per compiler. The `parse` timing is the file parsing
phase, not the whole type checker. The driver reports 126 derive replays and zero fresh generated
impl parses on this fixture. Ordinary source syntax, attributes, and semantic checking still run.

Linux x86-64 development binaries, same machine and toolchain (Rust 1.100 / LLVM 23.1.9):

| compiler | median file-parse phase | median total wall |
| --- | ---: | ---: |
| main `e2687c6` | 42.58 ms | 261.73 ms |
| feature-branch checkpoint before derive memo `213e3538` | 38.31 ms | 237.73 ms |
| branch with derive memo | 27.00 ms | 243.62 ms |

See `linux-x86_64-sample.csv` for every process. This demonstrates a reduction in reparsing
cost on a derive-heavy declaration edit, **not** a general end-to-end speedup. Whole-command
timings vary with other compiler phases and host load. In particular, the pre-derive checkpoint's
median total was slightly faster than the candidate in this sample. The cache increases the size
of the incremental file (bounded to 1 MiB of source keys and encoded results); cold and oversized
inputs still parse normally.
