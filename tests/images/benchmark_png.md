# PNG interactive export

From a checkout with the native compiler and official packages available:

```sh
carrot build --release tests/images/benchmark_png.ct -o /tmp/png-export
mkdir -p /tmp/png-presets
/tmp/png-export /tmp/png-presets
```

The program encodes a 1200×750 RGBA report with 16 alternating tile colors,
a subtle gradient, and one-pixel borders. It warms each mode, checks a full
round trip, then alternates forward and reverse order across seven measured
samples. Timings exclude image construction, verification and file writes.

| Setting | Median encode, ms | PNG bytes |
| --- | ---: | ---: |
| Default (6, None) | 32.93 | 81,123 |
| Fast (1, None) | 13.41 | 170,078 |
| 1, Sub | 14.21 | 94,040 |
| Stored (0, None) | 14.20 | 3,601,088 |

One shared Linux x86-64 AMD EPYC 9V74 host, Carrot 0.13.1 (5b62af03),
native release build. All four outputs were independently decoded with Pillow;
all 900,000 pixels matched the source, all chunk CRCs validated, and every
scanline used the requested filter. These are measurements of this image and
host, not a speed or size guarantee. For another workload, compare both metrics.
