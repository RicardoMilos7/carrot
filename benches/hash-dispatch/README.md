# SHA-256, CRC-32, and CRC-32C (#2033)

`hash.ct` times the **public** `crypto.sha256`, `checksum.crc32`, and `checksum.crc32c` calls at six lengths; each
result is the median of 21 samples. A SHA-256 call includes allocation of the returned digest. The checked-in
[answers](answers.csv) are independent full SHA-256 digests and IEEE/Castagnoli CRCs for 11 boundary lengths up to
1 MiB. `answers.ct` also checks the compression package's CRCs and split streaming update. Check answers *before*
interpreting timings:

```sh
carrot build --release benches/hash-dispatch/answers.ct -o answers
./answers > actual.csv
diff -u benches/hash-dispatch/answers.csv actual.csv
carrot build --release benches/hash-dispatch/hash.ct -o hash
./hash
```

## Linux x86-64: portable fallback vs. a known-capable fleet

On generic Linux x86-64, CPUID on the current core is not an OS guarantee about every core the thread may run on
later. The new generic executable therefore contains **no optional SHA/PCLMUL/CRC32 instructions**. It still uses
the x86-64 SSE2 baseline for eligible text operations. Do not copy the following deployment profile to binaries
intended for unknown machines. For a known fleet, put the program in `src/main.ct` and add this to its `carrot.toml`:

```toml
[profile.fleet]
inherits = "release"
target-features = "+sse4.2,+pclmul,+sha"
```

Build the project with `carrot build --profile fleet . -o hash-fleet`. The wrapper still checks supported CPU/OS
state; the profile itself also allows LLVM to use those instructions throughout the binary. See the
[platform-by-platform contract](../../spec/cpu.md#cpu6-guarded-hash-kernels).

**Measured native Linux x86-64, AMD EPYC 9V74 guest, LLVM 23.1.8, release, OS thread pinned to logical CPU 8.**
Four compiled copies of the same benchmark were launched in alternating orders across three runs. All used a
9-vCPU shared guest (other builds were active; timing variance is visible in the receipts). At 1 MiB, median of
three per-process medians in **ms/call**, lower is better:

| Algorithm | Old auto | Old scalar | New portable | New fleet | New portable vs. old scalar |
| --- | ---: | ---: | ---: | ---: | ---: |
| SHA-256 | 2.104 | 26.784 | 8.319 | 0.744 | 3.22× |
| CRC-32 | 0.141 | 1.289 | 0.724 | 0.148 | 1.78× |
| CRC-32C | 0.162 | 1.391 | 0.726 | 0.126 | 1.92× |

The new portable code was 3.22×, 1.78× and 1.92× faster respectively than the prior forced
scalar path here. On this machine it is **still 3.95×, 5.12× and 4.48× slower** than the old
single-core auto-detected hardware path. This is a real tradeoff for distributable binaries, not a generic speedup
over the previous default. The known-fleet path was 11.18×, 4.90× and 5.76× faster than new
portable at 1 MiB. Ratios describe this workload and CPU, not small buffers or other platforms. In particular,
CRC-32 improved in only one of the three run-matched wall-time comparisons with old scalar; its median ratio is not
a consistent per-run speedup.

[All 216 timing results](results/linux-epyc9v74.csv) include six input sizes, four configurations and all three
process medians. Reproduction details:

- **Old auto**: compiler and unmodified packages at `5b62af03`, normal release build. It selected the hardware path
  on this guest despite having no process-wide Linux feature guarantee. **Old scalar**: identical compiler and
  sources except the last allowance argument is zero at the three public wrapper call sites (`__sha256_blocks` in
  `crypto/src/sha256.ct`, `__crc32_blocks` and `__crc32c_blocks` in `checksum/src/crc.ct`). No checksum table or
  hash rounds changed. Use a separate `CARROT_HOME`, `CARROT_PACKAGES` and `CARROT_TARGET_DIR` for old/new builds.
- **New portable/fleet**: identical benchmark and optimized portable algorithms from `62264093`; release baseline
  vs. the explicit profile above. The portable SHA rounds keep their working words in the loop rather than making
  a tuple-returning call per round. Slice-by-eight CRC proves each complete chunk once. The tails retain bounds
  checks; the empty input and incremental split cases stay valid.
- Pin each launch with `taskset -c 8 ./hash`. The orders were auto/scalar/portable/fleet,
  fleet/portable/scalar/auto, and scalar/fleet/auto/portable. `llvm-objdump -d` counted respectively
  85/0/0/85 SHA, PCLMUL and CRC32 opcode sites in the four executables (not dynamic invocation counts).
  Whole ELF sizes in that same order: 130,040 / 126,544 / 124,480 / 128,296 bytes. No ARM hardware timing is claimed.

## Portable batch CPU time

To distinguish executed work from a wall-clock stall, [throughput.ct](throughput.ct) changes one input byte before
every hash. On the same shared Linux guest, **seven matched old-scalar/new-portable process pairs** per algorithm
were pinned to the same CPU. The order flipped every pair. The table shows median **total user-mode CPU time per
process** (`getrusage(RUSAGE_CHILDREN).ru_utime`, including startup and constructing the buffer). All 42 runs
produced matching per-algorithm checksums. CPU time still varies with shared cache, frequency and virtualization.

| Algorithm | 1 MiB calls/batch | Old scalar (ms CPU) | New portable (ms CPU) | Faster new runs |
| --- | ---: | ---: | ---: | ---: |
| SHA-256 | 64 | 968.3 | 852.0 | 6/7 |
| CRC-32 | 512 | 747.5 | 568.8 | 4/7 |
| CRC-32C | 512 | 1,053.3 | 792.1 | 4/7 |

See the [raw CPU times, run order indices, and folded results](results/linux-epyc9v74-cpu.csv). Build the batch
with each release compiler/package configuration as above, then e.g. `taskset -c 8 /usr/bin/time -f "%U user seconds"
./batch crc32`. Compare CPU medians and the paired counts, not one wall-clock or CPU sample. These shared-host
CRC timings are not a portable performance guarantee.

## Historical Windows measurement

The Windows table below was collected **before** the process-wide dispatch policy changed. It compares then-portable
code against the earlier hardware kernels; it is **not** evidence that today's generic Windows build selects SHA
or PCLMUL. Recheck a given deployment using the OS policy and named profile above.

**Measured on Windows 11, AMD Ryzen 7 5800X3D, LLVM 23, release, generic CPU baseline; one run of each program, on a
machine that was not otherwise busy. [The numbers](results/windows-5800x3d.csv).** Both kernels' instructions were found.
Arm64 has not been measured.

| hash | bytes | portable (ns) | kernels (ns) | times faster |
| --- | ---: | ---: | ---: | ---: |
| SHA-256 | 16 | 583.5 | 161.6 | 3.6 |
| SHA-256 | 64 | 1,014.9 | 158.4 | 6.4 |
| SHA-256 | 256 | 2,617.1 | 254.3 | 10.3 |
| SHA-256 | 1,024 | 9,110.5 | 637.2 | 14.3 |
| SHA-256 | 4,096 | 32,353.1 | 2,319.2 | 14.0 |
| SHA-256 | 1,048,576 | 6,632,842.9 | 566,528.6 | 11.7 |
| CRC-32 | 16 | 14.5 | 12.6 | 1.2 |
| CRC-32 | 64 | 52.4 | 17.6 | 3.0 |
| CRC-32 | 256 | 127.1 | 29.5 | 4.3 |
| CRC-32 | 1,024 | 572.1 | 88.1 | 6.5 |
| CRC-32 | 4,096 | 2,119.7 | 352.3 | 6.0 |
| CRC-32 | 1,048,576 | 501,771.4 | 85,428.6 | 5.9 |
| CRC-32C | 16 | 14.6 | 11.8 | 1.2 |
| CRC-32C | 64 | 49.9 | 15.5 | 3.2 |
| CRC-32C | 256 | 136.4 | 25.5 | 5.3 |
| CRC-32C | 1,024 | 622.8 | 91.0 | 6.8 |
| CRC-32C | 4,096 | 2,027.6 | 369.4 | 5.5 |
| CRC-32C | 1,048,576 | 569,857.1 | 93,214.3 | 6.1 |

A SHA-256 call includes the allocation of the digest it returns. Data below a kernel's smallest length (64 bytes for
SHA-256 and CRC-32, 16 for CRC-32C) runs the portable code after one comparison.
