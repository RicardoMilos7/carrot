# Borrowed JSON configuration input

`config_json_cursor.ct` passes 16,000,008 bytes (16,000,000 ASCII spaces followed by
`"Bilbao"`) to the official configuration parser, verifies the result is a string and
prints it. A large input with a tiny decoded tree isolates the scanner's redundant
input allocation; this is **not** a representative estimate for arbitrary JSON documents.
The measurement includes producing the input, parsing, and process teardown.

Linux x86-64, release. Each binary was warmed, then measured in 21 alternating-order
pairs. The runner verifies exactly `Bilbao\n` and exit 0 for every child. Medians:

| Pair | CPU, ms | Wall, ms | Peak RSS, KiB |
| --- | ---: | ---: | ---: |
| main compiler + main package | 49.432 | 75.821 | 32,280 |
| candidate compiler + borrowed cursor | 25.695 | 40.242 | 16,552 |
| candidate compiler + previous copying cursor | 47.448 | 56.321 | 32,280 |
| same candidate compiler + borrowed cursor | 27.057 | 33.977 | 16,548 |

The upper two rows compare baseline `e2687c6c` with the `37f58289` compiler and the
package in this change ([samples](config-main-linux-x64.csv)). The lower pair holds
that compiler fixed and switches only the package ([samples](config-owned-linux-x64.csv)):
peak RSS fell 48.7% and CPU time fell 43.0%. Other builds shared the host, so elapsed
times are noisy. Peak RSS is the child process high-water mark, not a counted allocator
total. Compiler build time is not included.

To reproduce, build the same fixture in release with each compiler and its matching
official package directory:

```sh
CARROT_PACKAGES="$PWD/packages" carrot build /path/to/config_json_cursor.ct --release -o /tmp/config-before
# Repeat in the candidate checkout with its compiler and package sources:
CARROT_PACKAGES="$PWD/packages" carrot build /path/to/config_json_cursor.ct --release -o /tmp/config-after
python3 benches/compiler/ini/measure_ini.py /tmp/config-before /tmp/config-after --pairs 21
```
