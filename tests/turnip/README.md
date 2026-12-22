# Live Turnip acceptance tests

`bash .github/scripts/turnip-live-stores.sh target/ci/carrot` starts disposable PostgreSQL 16, MySQL 8.4, and Redis 7 containers bound to loopback; Docker and SQLite libraries are required. The fixture runs the same SQL assertions against SQLite, PostgreSQL and MySQL. It checks ordered pagination, placeholder binding, reversible migrations, rollback, and exclusive leasing, including stale-worker fencing. Redis additionally checks expiry using server time.

To run against your own **disposable test databases**, build `tests/turnip/live_stores.ct` with `carrot build`, then run the binary in a temporary directory. SQLite always runs; define `CARROT_TEST_POSTGRES`, `CARROT_TEST_MYSQL`, or `CARROT_TEST_REDIS` to opt in to each real server. Every configured service must pass, otherwise the program fails. The SQL account needs create, select, update, delete and drop privileges. Turnip infrastructure tables are retained; each run uses a distinct fixture table, migration history and queue. No credentials or URLs are printed by the harness. A failed run can leave test data.

`check_turnip cli` runs `supervision.py` against the real CLI and a compiled handler; it asserts that a panic loses the crashed worker's in-flight connections, records its request ID, and that new requests succeed after a restart.
