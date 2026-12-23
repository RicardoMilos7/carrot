# SHA-256, CRC-32, and CRC-32C (#2033)

`hash.ct` prints the median time of one call to `crypto.sha256`, `checksum.crc32`, and `checksum.crc32c` at six lengths:
21 samples each, of enough calls that a sample is much longer than the clock's resolution. It takes about 10 seconds.

```sh
carrot build --release benches/hash-dispatch/hash.ct -o hash && ./hash
```

To compare with the portable code, build the same file with a compiler from before the kernels, and set
`CARROT_PACKAGES` to the `packages` directory of the same commit.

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
