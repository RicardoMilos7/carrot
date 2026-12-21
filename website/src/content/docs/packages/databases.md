---
title: Databases
description: Choose an official database driver, use an embedded SQLite database, and understand when to use a shared connection pool.
---

Start with [`sqlite`](/api/sqlite/index.html) when the database should live with the application and you don't need
a server. For an existing service, pick its matching driver. The SQL drivers share parts of the
[`db`](/api/db/index.html) interface, but connection options and SQL dialects still belong to each database.

## Write to an in-memory SQLite database

This program creates an empty database for the current process, inserts a row with an explicit bind parameter,
and prints the generated ID. It creates no database file.

```carrot
use db.{Connection, Value}
use sqlite

fn main(): Result<()> {
    let mut connection = sqlite.open(":memory:")?
    connection.batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")?
    let args = [Value.from("Harvest at dawn")].to_list()
    let inserted = connection.execute("INSERT INTO notes (body) VALUES (?)", args.as_slice())?
    println("note {:?}", inserted.last_insert_id)
    Result.Ok(())
}
```

SQLite links the platform library. On Debian or Ubuntu, install the SQLite development library before building.
Check the [SQLite API](/api/sqlite/index.html) for options such as read-only mode and busy timeouts.

## Choose a driver

- [`sqlite`](/api/sqlite/index.html) — embed a relational database, in memory or backed by a file.
- [`postgres`](/api/postgres/index.html) — connect to PostgreSQL for client/server SQL.
- [`mysql`](/api/mysql/index.html) — connect to MySQL or MariaDB.
- [`mssql`](/api/mssql/index.html) — connect to Microsoft SQL Server.
- [`mongodb`](/api/mongodb/index.html) — work with documents in a MongoDB service.
- [`redis`](/api/redis/index.html) — send Redis or Valkey commands for caches, queues, and other key-based data.

## Shared building blocks

- [`db`](/api/db/index.html) — use common connection, value, and pooling abstractions where the driver implements
  them. Start without a pool for one local connection; a pool is useful when multiple requests need to borrow
  connections.
- [`dbnet`](/api/dbnet/index.html) — shared network-driver infrastructure. Most applications should import
  their database's driver instead of using this directly.

Use bind parameters for values rather than concatenating input into a query. Check the driver's own API for
transaction, pooling, authentication, and TLS options before deploying a connection to a remote database.

## Query builder and row decoding

The `db` package includes a parameterized query builder (`select`, `select_for`, `insert`, `update`, `delete_from`)
with dialects for `Dialect.Sqlite`, `Dialect.Postgres`, and `Dialect.Mysql`. Values are always bound as parameters
(`?` or `$1`, `$2`, ...), never concatenated into SQL. Derive `FromRow` on a struct to decode query results through
reflection, using `#[Table(name: "...")]` and `#[Column(name: "...", skip: true)]` to customize names:

```carrot
use db.{Column, Dialect, FromRow, Table, Value, insert, select_for}
use sqlite

#[Table(name: "notes")]
struct Note : FromRow {
    id: i64,
    #[Column(name: "body")]
    text: String,
    tag: Option<String>,
}

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    conn.batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL, tag TEXT)")?
    let _ = insert("notes")
        .set("body", Value.from("Harvest at dawn"))
        .set_null("tag")
        .run(&mut conn, Dialect.Sqlite)?
    let notes = select_for<Note>()
        .order_asc("id")
        .all<sqlite.Database, Note>(&mut conn, Dialect.Sqlite)?
    println("notes: {}", notes.len())
    Result.Ok(())
}
```

### Join with more than a column equality

Use `join_on` for several matching conditions or a bound filter. Put the filter in
`ON` rather than `WHERE` when a left join should keep unmatched rows. Use
`alias` on the base table and `alias:` on the join to refer to the same table twice.

```carrot
use db.{Dialect, Expr, JoinKind, Value, select}

fn main(): Result<()> {
    let on = Expr.and(
        Expr.eq_col("e.manager_id", "m.id"),
        Expr.eq("m.active", Value.Bool(true)),
    )
    let query = select("employees")
        .alias("e")
        .column("e.id")
        .column_as("m.name", "manager")
        .join_on(JoinKind.Left, "employees", on, alias: "m")
        .where_gt("e.id", Value.Int(100))
        .build(Dialect.Postgres)?
    assert_eq(query.params, [Value.Bool(true), Value.Int(100)].to_list())
    Result.Ok(())
}
```

## Schema migrations

Use `load_migrations`, `Migrator`, and `run_migrate_cli` in `db` to manage versioned `<version>_<name>.up.sql` and
`<version>_<name>.down.sql` scripts with SHA-256 checksums and a `schema_migrations` tracking table:

```carrot
use db.{Dialect, Migration, Migrator}
use sqlite

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    let migrations = [
        Migration.new(1, "create_items", "CREATE TABLE items (id INTEGER PRIMARY KEY)", "DROP TABLE items"),
    ]
    let migrator = Migrator.new(Dialect.Sqlite)
    let applied = migrator.up(&mut conn, migrations.to_list().as_slice())?
    println("applied: {}", applied.len())
    let reverted = migrator.down(&mut conn, migrations.to_list().as_slice(), 1)?
    println("reverted: {}", reverted.len())
    Result.Ok(())
}
```

`run_migrate_cli` supports `up`, `down`, `reset`, `status`, `verify`, `new`, `schema`, and `help` against any `db.Connection`.
The `schema` command and `db.capture_schema` capture a stable list of the current schema's table and column names
without copying row data. Refresh and commit the snapshot after migrations that change names.
See the [database examples](/examples/databases/) for joins, `RETURNING`, PostgreSQL/MySQL dialect output, and the
migration CLI runner.

### Check raw SQL during compilation

After running migrations on a development or CI database, save `migrate schema` output into your project.
For the repository's example CLI, use `carrot run examples/db-migrate -- sqlite schema > schema.snapshot`
with `CARROT_DATABASE_URL` set to the database path. Use `embed("schema.snapshot")` for the first constant below; this example inlines a small snapshot so it also
runs on its own. A renamed or removed column now causes a compiler error at the query definition. Checked filters can use
`[NOT] BETWEEN`, `[NOT] IN`, and `[NOT] LIKE`; their referenced names must
also be present in the snapshot.

```carrot
use db.{Dialect, Value, check_sql}
use sqlite

const SCHEMA: str = "carrot-schema-v1\tsqlite\nnotes\tbody\nnotes\tid\n"
const NOTE: str = check_sql(SCHEMA, "SELECT body FROM notes WHERE id = ?", Dialect.Sqlite)

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    conn.batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")?
    let _ = conn.execute("INSERT INTO notes (id, body) VALUES (?, ?)", [Value.Int(1), Value.from("Harvest")][0..2])?
    let row = conn.query_one(NOTE, [Value.Int(1)][0..1])?
    assert_eq(row.text(0)?.as_str(), "Harvest")
    Result.Ok(())
}
```

The check covers table and column names in a bounded SELECT/INSERT/UPDATE/DELETE subset for SQLite, PostgreSQL,
and MySQL. Unquoted PostgreSQL names fold to lowercase; otherwise use the exact catalog names. For unsupported
syntax, use the normal driver with bound parameters and database-side tests. The snapshot does not contain types
or permissions and does not replace preparing statements on the actual database.
