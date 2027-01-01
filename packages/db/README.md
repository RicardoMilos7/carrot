# db

The database driver interface and connection pool (stage 3, issue #269; the exact behavior is `spec/databases.md`).
`use db` loads it; no `carrot.toml` entry is needed. The drivers are their own packages: `sqlite`, `postgres`,
`mysql`, `mssql`, `redis`, and `mongodb`.

```carrot
use db.{Connection, Pool, PoolConfig, Value}
use postgres

fn main(): Result<()> {
    let pool = Pool.new(postgres.Config.parse("postgres://app:secret@localhost/shop")?, PoolConfig.new())
    let mut conn = pool.get()?
    let rows = conn.query("SELECT name FROM people WHERE age > $1", [Value.Int(30)].to_list().as_slice())?
    for row in rows.rows.iter() {
        println(row.text_named("name")?)
    }
    db.transaction(conn.conn(), |c| {
        let _ = c.execute("UPDATE people SET visits = visits + 1", List<Value>.new().as_slice())?
        db.ok(())
    })?
    Result.Ok(())
}
```

What it has:

- `Value`: `Null`, `Bool`, `Int`, `Float`, `Text`, `Bytes`, and `Value.from` for the common types.
- `Rows`, `Row` (by index or column name), and `ExecResult` (rows affected, last insert id).
- `DbError`, one error type for every driver, with `code()`, `is_connection_failure()`, and `is_unique_violation()`.
- `transaction` runs the callback once and rolls back a still-active transaction after a callback or commit error.
  If cleanup fails or the result is uncertain, `DbError.TransactionUncertain` retains both the initial error and the
  optional rollback error. Do not retry an uncertain commit automatically; use manual transaction calls when commit
  retry is needed.
- `Session`, `Connection`, and `Connector`: what a pool needs, the SQL interface, and how to open a connection.
- `Pool` and `PoolConfig`: a generic pool with a size limit, an acquire timeout, idle and lifetime limits, a ping before
  reusing an idle connection, and `reset` (a rollback) when a connection comes back.
- `StatementCache`: the per-connection LRU cache of prepared statements each SQL driver uses.
- `DbUrl`: the `scheme://user:password@host:port/database?options` parser the drivers share.
- `Dialect` (`Sqlite`, `Postgres`, `Mysql`): placeholders, safe identifier quoting, `RETURNING` support, and
  migrations-table DDL.
- `select`, `select_for<T>`, `insert`, `update`, `delete_from`, and `Expr`: parameterized query builders using bound
  parameters only.
- `FromValue`, `FromRow`, `#[Table]`, `#[Column]`: reflection-based row decoding into structs.
- `Migration`, `Migrator`, `load_migrations`, `create_migration_files`, and `run_migrate_cli`: versioned up/down SQL
  migrations with normalized SHA-256 checksums, a tracking table, and a CLI runner.
- `capture_schema` and the migration CLI's `schema` command capture sorted table and column names from the
  active schema. Save the versioned text next to migrations; regenerate it after a migration changes names.

## Query builder, `FromRow`, and migrations example

```carrot
use db.{Column, Dialect, FromRow, Migration, Migrator, Table, Value, insert, select_for}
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
    let migrations = [
        Migration.new(
            1,
            "create_notes",
            "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL, tag TEXT)",
            "DROP TABLE notes",
        ),
    ]
    let migrator = Migrator.new(Dialect.Sqlite)
    let _ = migrator.up(&mut conn, migrations.to_list().as_slice())?

    let _ = insert("notes")
        .set("body", Value.from("Harvest at dawn"))
        .set_null("tag")
        .run(&mut conn, Dialect.Sqlite)?

    let notes = select_for<Note>()
        .order_asc("id")
        .all<sqlite.Database, Note>(&mut conn, Dialect.Sqlite)?
    println("notes: {} ({})", notes.len(), notes[0].text)
    Result.Ok(())
}
```


## Compile-time SQL name checking

Capture the schema after applying migrations (the migration CLI's `schema` command prints it to stdout).
Check the snapshot into your application and embed it into each query module:

```carrot
use db.{Dialect, check_sql}

const SCHEMA: str = "carrot-schema-v1\tsqlite\nnotes\tbody\nnotes\tid\n"
const FIND_NOTE: str = check_sql(SCHEMA, "SELECT body FROM notes WHERE id = ?", Dialect.Sqlite)

fn main() {
    assert_eq(FIND_NOTE, "SELECT body FROM notes WHERE id = ?")
}
```

Replace the inline schema with `embed("schema.snapshot")` in an application. Names that do not exist in the
snapshot produce an error while compiling the constant. `validate_sql` exposes the same check as an ordinary
fallible runtime function. Continue binding values through the driver. This name check is not a validator for
arbitrary SQL or a substitute for database tests: it rejects out-of-subset forms such as subqueries, CTEs,
and cross-schema statements, and does not infer column types, grants, or result nullability.
