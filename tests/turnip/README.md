# Live Turnip acceptance tests

`bash .github/scripts/turnip-live-stores.sh target/ci/carrot` starts disposable PostgreSQL 16, MySQL 8.4, and Redis 7 containers bound to loopback; Docker and SQLite libraries are required. The fixture runs the same SQL assertions against SQLite, PostgreSQL and MySQL. It checks ordered pagination, placeholder binding, reversible migrations, rollback, and exclusive leasing, including stale-worker fencing. Redis additionally checks expiry using server time.

To run against your own **disposable test databases**, build `tests/turnip/live_stores.ct` with `carrot build`, then run the binary in a temporary directory. SQLite always runs; define `CARROT_TEST_POSTGRES`, `CARROT_TEST_MYSQL`, or `CARROT_TEST_REDIS` to opt in to each real server. Every configured service must pass, otherwise the program fails. The SQL account needs create, select, update, delete and drop privileges. Turnip infrastructure tables are retained; each run uses a distinct fixture table, migration history and queue. No credentials or URLs are printed by the harness. A failed run can leave test data.

`check_turnip cli` runs `supervision.py` against the real CLI and a compiled handler; it asserts that a panic loses the crashed worker's in-flight connections, records its request ID, and that new requests succeed after a restart.

## Validation record

On x86-64 Linux, the same native binary completed all four `PASS` rows against SQLite **3.46.1**, PostgreSQL **17.12**, MySQL Community **8.4.13.1**, and Redis **8.0.2**. The servers ran on disposable loopback ports (MySQL: TCP only). The regression for the first PostgreSQL placeholder is covered twice: a unit assertion for `$1`, then actual prepared inserts and paged queries in the service fixture. These versions are a recorded run, not the only supported versions. The CI command above reproduces the same assertions using its own service versions.

Focused commands from the repository root:

```sh
carrot test std "IPv6 " "tcp echo" "udp exchange" "lookup host parks" --lib
carrot test packages/http "IPv6 URL keeps" --lib
carrot test packages/dns --lib
carrot test packages/turnip --lib
carrot test tests/turnip/data_sql --lib
carrot build packages/turnip-cli -o /tmp/turnip
CARROT="$(command -v carrot)" python3 tests/turnip/supervision.py /tmp/turnip
```

The Linux run passed **5 socket tests**, the focused HTTP URL test, **14 DNS tests**, **246 Turnip tests**, and **11 transaction/pool tests** (including repeated 503 responses from silent sockets and exhausted pools, guard destruction, and immediately reusable pool capacity). The supervisor fixture checked in-flight request loss on a worker panic, correlated the panic to its request ID, observed service recovery and exponential backoff, and confirmed a clean shutdown. An IPv6 TCP/UDP/DNS probe also cross-compiled to Mach-O arm64 and Windows COFF x86-64/ARM64; only the Linux socket behavior was executed in that run.

## Rechecking Turnip with an integrated compiler

Run the package tests and documentation examples separately. Set `CARROT` to the compiler under test,
`CARROT_PACKAGES` to the corresponding checkout's `packages` directory, and use an empty disposable
`CARROT_HOME`. The tests need the native SQLite development library; on Linux the linker must be
able to find `libsqlite3.so`. No PostgreSQL/MySQL/Redis service is needed for these two commands;
the separate live-services fixture above is what tests those connections.

```sh
export CARROT_NO_VERDICT_CACHE=1 CARROT_JOBS=1
"$CARROT" test packages/turnip --offline --locked --lib -j1
"$CARROT" test packages/turnip --offline --locked --list --doc -j1
for shard in $(seq 1 32); do
    "$CARROT" test packages/turnip --offline --locked --doc --shard "$shard/32" -j1 || exit 1
done
```

The 32 round-robin shards partition the same discovered list: every example is selected exactly
once. Save the list before comparing compiler snapshots. Keep each shard's exit status and passed,
failed and ignored counts, not just its build result. This runs the actual examples (including
checking expected compile failures); it is not the website's static snippet check.

On Linux x86-64 at `5074f28d`, the integrated compiler and its matching source executed **247/247
native Turnip package tests** with the pass cache disabled (111.4 s, peak RSS 2,060,988 KiB). This is
one correctness run, not a before/after compiler benchmark.

The [32 Linux shard receipts](linux-doctest-shards.tsv) cover **1,083/1,083 Turnip documentation
examples**, with zero failures and zero ignored. Shards 1–7 ran with the debug-built compiler and
source `5074f28dfa28` (238 cases); shards 8–32 ran with the optimized Cargo `ci` compiler and source
`9e77200fd270` (845 cases). The complete ordered `--list --doc` output was byte-identical across
those snapshots (SHA-256 `cbaf9708709309a4d355e79a8e86cd9be323bf86a52aa5291c3d8dfd9526c3a8`).
The switch happened between shards, with no case counted twice. RSS in the receipt is the operating
system's cumulative child-process high-water mark, **not** per-shard allocation. Different build
profiles and concurrent verification make shard durations unsuitable for before/after speed claims.
