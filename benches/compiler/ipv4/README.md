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
