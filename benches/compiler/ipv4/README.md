# IPv4 compatibility and performance

Use this comparison to check that adding IPv6 and cooperative wait budgets does not hide a change
to the existing IPv4 path. The exact same standalone source builds against both versions. It uses
real ephemeral loopback sockets, without DNS, external services, disk I/O, HTTP, or TLS. No result
from this benchmark is an IPv6, Internet throughput, or whole-compiler performance measurement.

* **TCP**: make 512 sequential connections, accept each one, check the loopback peer, and exchange
  the byte `q` both ways. Sum of returned bytes: `57,856`.
* **UDP**: send 4,096 datagrams over one pair of reused sockets, check the sender's IP and port on each
  receive, and sum the byte `u` (`479,232`). Unlike the TCP measurement, binding the two sockets is not timed.

Build once on the same host, then run with otherwise idle CPUs:

```sh
BASE=/path/to/main/carrot
NEW=/path/to/candidate/carrot
"$BASE" build --release benches/compiler/ipv4/ipv4_loopback.ct -o /tmp/carrot-ipv4-baseline
"$NEW" build --release benches/compiler/ipv4/ipv4_loopback.ct -o /tmp/carrot-ipv4-candidate
python3 benches/compiler/ipv4/measure_ipv4.py /tmp/carrot-ipv4-baseline /tmp/carrot-ipv4-candidate --pairs 15 > ipv4.csv
```

On Windows use two distinct output paths ending in `.exe`. The script requires only Python 3,
fails on any wrong byte count or checksum, performs one warmup per binary, and alternates the order
in each pair. The elapsed time is measured inside the process, excludes process startup and stdout
formatting, and includes correctness checks equally on both versions. Keep raw paired samples and
compare TCP and UDP separately; these are local-address regressions to look for, not a blanket speedup.

## Recorded run: IPv4 after adding IPv6 and cooperative deadlines

The [21 alternating release-binary pairs](linux-x86_64-sample.csv) on Linux x86-64 compare main
`e2687c6c04ce` with `9e77200fd270` using the identical fixture above, default release options,
LLVM 23.1.9, and one logical CPU on an AMD EPYC 9V45. The harness and both binaries were pinned
to the same CPU. Unrelated compiler tests were running on the host. This measures the generated
program, not the time it took either compiler to build it.

| Cost per checked round-trip | Main median (middle 50%) | Candidate median (middle 50%) | Change in median |
| --- | ---: | ---: | ---: |
| TCP, fresh connection plus one byte each way | 19.720 µs (19.065–20.657) | 23.150 µs (22.287–24.017) | +17.4% |
| UDP, bound sockets reused | 1.256 µs (1.240–1.339) | 1.391 µs (1.337–1.477) | +10.8% |

All byte counts and peer assertions passed. The candidate took longer in **19/21 TCP pairs** and
**20/21 UDP pairs**. This records a numeric IPv4 regression on this fixture, not a speedup or an
IPv6 throughput result. The compared revisions differ in the networking library, runtime and compiler:
the measurements alone do not attribute the regression to any single change.

## Isolated UDP mitigation

A follow-up reuses the already validated address family in `UdpSocket.send_to` and reads the
port's one to five ASCII digits as bytes. The socket behavior and native ABI are unchanged.
The patch passes six focused real socket/parser tests (IPv4/IPv6, scope and family selection,
localhost, malformed and non-ASCII ports), with the verdict cache disabled.

To isolate this change from the compiler, **both** release binaries used `9e77200fd270` on
Linux x86-64, building the same fixture as `src/main.ct` in a temporary Carrot application
with `[dependencies]` `std = { path = "../std" }`. Build first with the original local `std`
(`std/src/net.ct` Git blob `7cf2051c`), then with only that file changed (`aaa8e348`), using
`carrot build <app> --release --offline -j1 -o <out>`. Run `measure_ipv4.py` for 51 pairs,
then swap the binary arguments and run another 51 pairs. The [normalized 102 pairs](udp-mitigation-linux-x86_64.csv)
label the actual source (`original` / `patched`) in both passes. Each pass already alternates execution order.

| Pass, UDP | Original median | Patched median | Change in median |
| --- | ---: | ---: | ---: |
| Original first in first pair | 1.167 µs | 1.076 µs | −7.8% |
| Patched first in first pair | 1.344 µs | 1.271 µs | −5.5% |

Across both passes the median **paired** UDP change was −3.9% (patched was faster in 64/102 pairs).
TCP was faster in exactly 51/102 pairs, with a median paired change of +0.1%; **there is no measured
TCP improvement**. A broader TCP rewrite was not retained. The local-stdlib A/B is not an embedded
main-versus-final comparison: do not subtract these percentages from the main comparison above, or
claim that the original IPv4 regression is eliminated.
