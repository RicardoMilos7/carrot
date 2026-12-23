# Borrowed TOML parser input

The fixture feeds 4,250,016 UTF-8 bytes (50,000 comment lines and one key) to TOML. Both release binaries must
produce the same owned document even after the input buffer is dropped. The old private parser copied its input once;
the new parser holds a `str` with inferred loans, and only the parsed tree owns its values. No public API change.

Linux x86-64, LLVM 23.1.9, one compile job, release binaries, main `e2687c6` vs combined compiler `2ea13e9c`
with TOML source at `9243c314`. After warming both executables, 21 alternating-order pairs gave these medians
([raw measurements](linux-x64.csv)):

| Measurement | Before | After | Change |
| --- | ---: | ---: | ---: |
| Peak process RSS | 9,660 KiB | 8,960 KiB | −7.2% |
| Process user + system CPU | 8.235 ms | 7.478 ms | −9.2% |
| Elapsed time | 8.361 ms | 7.582 ms | −9.3% |

This is one comment-heavy workload on the combined compiler, not a pure parser-only causal estimate, nor a general
TOML speedup. Other compilation ran on the same host; wall time and RSS can be noisy. Correctness is checked before
each measurement. The package's 29 tests passed, including the independent-lifetime regression.

Build the same fixture against each checkout's compiler and package sources with `--release`:

```sh
CARROT_PACKAGES="$PWD/packages" carrot build /path/to/borrowed_input.ct --release -o /tmp/toml-before
# Repeat in the candidate checkout with its compiler and -o /tmp/toml-after.
python3 benches/compiler/ini/measure_ini.py /tmp/toml-before /tmp/toml-after --pairs 21
```
