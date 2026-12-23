# Borrowed-line INI workload

`ini_borrowed_lines.ct` parses 4,250,012 UTF-8 bytes (50,000 retained comments and one key).
The producer and the parser execute in the same process, including allocation, validation,
and document destruction. Both release binaries must print exactly `Bilbao` and exit 0.
The former parser built a `List<String>` copy of every line before parsing; the candidate
keeps one `str` and a byte offset. The returned document's ownership did not change.

Linux x86-64, release, same host, main 3fd0df83 compiler + packages vs a 349e5e37 compiler
with std/INI at 4a1d03f4. Each binary was warmed, then measured in 21 alternating-order
pairs. [Raw child measurements](ini-linux-x64.csv). Medians:

| Measurement | Before | After | Change |
| --- | ---: | ---: | ---: |
| Process peak RSS | 24,732 KiB | 19,100 KiB | −22.8% |
| Process user + system CPU | 13.610 ms | 12.393 ms | −8.9% |
| Elapsed time | 13.864 ms | 12.621 ms | −9.0% |

These numbers describe this large comment-heavy input, not general compiler or INI speed.
Other compilation ran concurrently on the host; elapsed times in particular are noisy.
RSS is the Linux per-child high-water mark, not a counted number of allocations.

To reproduce, build the same fixture in release with each compiler and its matching
official package directory (run in the corresponding checkout; pass an absolute path
to this fixture if running against an older checkout):

```sh
CARROT_PACKAGES="$PWD/packages" carrot build /path/to/ini_borrowed_lines.ct --release -o /tmp/ini-before
# Repeat in the candidate checkout with its compiler, using -o /tmp/ini-after.
python3 benches/compiler/ini/measure_ini.py /tmp/ini-before /tmp/ini-after --pairs 21
```
