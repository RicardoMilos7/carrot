# Runnable database migration CLI

This example wraps the official `db` package's migration command parser and
versioned up/down executor. Choose SQLite, PostgreSQL, or MySQL. SQLite takes
a database path in `CARROT_DATABASE_URL`; the network drivers take their
respective URLs there. Using an environment variable keeps URLs and credentials
out of the command line. The example never prints the URL.

From the repository root, against a **disposable local database**:

```sh
export CARROT_DATABASE_URL=/tmp/carrot-migration-demo.db
carrot run examples/db-migrate -- sqlite status --dir tests/s3_db/migrations
carrot run examples/db-migrate -- sqlite up --dir tests/s3_db/migrations
carrot run examples/db-migrate -- sqlite verify --dir tests/s3_db/migrations
carrot run examples/db-migrate -- sqlite schema > schema.snapshot
carrot run examples/db-migrate -- sqlite down --steps 1 --dir tests/s3_db/migrations
```

With a fresh SQLite database the status first reports three pending migrations,
then three are applied, verification succeeds, and the last is rolled back.
`new <name> --dir <path>` creates the next two migration scripts without
opening a database. `help` prints all options. On Linux and macOS the example
needs a linkable SQLite system library.

Query builder, reflection decoding, SQL dialects, and migration fixtures are
also covered by `carrot test --offline --lib packages/db` and
`carrot run --offline tests/s3_db/drivers`. Commit the generated
`schema.snapshot` and use `const QUERY: str = db.check_sql(embed("schema.snapshot"), sql, db.Dialect.Sqlite)`
with a SQL literal for name checking at compile time. See the [database package](../../packages/db/README.md)
for the supported SQL subset.
