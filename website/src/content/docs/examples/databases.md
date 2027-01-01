---
title: Databases
description: One interface for SQLite, PostgreSQL, MySQL, and SQL Server, a connection pool, and clients for Redis and MongoDB.
---

The compiler ships database drivers as official packages. A `use` line loads one; nothing goes in `carrot.toml`.

| Package | Database | How it connects |
| --- | --- | --- |
| `sqlite` | SQLite | the system's SQLite library, through the C bridge |
| `postgres` | PostgreSQL | its wire protocol, written in Carrot |
| `mysql` | MySQL and MariaDB | its wire protocol, written in Carrot |
| `mssql` | SQL Server | TDS, written in Carrot |
| `redis` | Redis and Valkey | RESP3 and RESP2 (streams, Lua scripts, pub/sub), written in Carrot |
| `mongodb` | MongoDB | OP_MSG and BSON, written in Carrot |

The SQL drivers share the `db` package: the `Connection` interface, `Value`, `Rows`, one error type, a
connection pool, a parameterized query builder, reflection-based row decoding, and a schema-migration runner. The
network drivers need no client library, and TLS uses the `tls` package (the default platform provider or the opt-in Carrot TLS 1.3 backend). The exact behavior is
[`spec/databases.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/databases.md).

## One interface for SQL

Code written against `Connection` works with any SQL driver. Each database keeps its own parameter syntax: `?` for
SQLite and MySQL, `$1` for PostgreSQL, `@p1` for SQL Server.

```carrot
use db.{Connection, DbError, Value}
use sqlite

fn add_note<C: Connection>(conn: &mut C, body: str): Result<(), DbError> {
    let _ = conn.execute("INSERT INTO notes (body) VALUES (?)", [Value.from(body)].to_list().as_slice())?
    Result.Ok(())
}

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    conn.batch("CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")?
    add_note(&mut conn, "first")?
    add_note(&mut conn, "second")?
    let rows = conn.query("SELECT id, body FROM notes ORDER BY id", List<Value>.new().as_slice())?
    for row in rows.rows.iter() {
        println("{} {}", row.int(0)?, row.text_named("body")?)
    }
    Result.Ok(())
}
```

A value is one of six kinds: `Null`, `Bool`, `Int`, `Float`, `Text`, or `Bytes`. Decimals, dates, and UUIDs come back
as `Text`, in the form the server prints them, so nothing is rounded.

## Transactions

`db.transaction` begins a transaction, runs the closure once, and commits when it returns `Ok`. On a closure or
commit error, it attempts a rollback if the connection still reports an open transaction. A successful cleanup returns
the original error. If rollback fails or the transaction's state or result is uncertain, it returns
`DbError.TransactionUncertain`: the accompanying `TransactionFailure` provides the original typed error through
`original_error()`, an optional rollback error through `cleanup_error()`, and a `reason()` explaining the uncertainty.

Do not automatically retry on such an error, since the original commit could have succeeded. Check or discard the
connection before reusing it. The helper never repeats the closure. For deliberate commit retries, such as a busy SQLite
database, use the driver's manual `begin()`, `commit()` and `rollback()` calls instead.

```carrot
use db.{Connection, Value}
use sqlite

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    conn.batch("CREATE TABLE accounts (name TEXT PRIMARY KEY, balance INTEGER NOT NULL CHECK (balance >= 0))")?
    conn.batch("INSERT INTO accounts VALUES ('a', 10), ('b', 0)")?
    let moved = db.transaction(&mut conn, |c| {
        let _ = c.execute("UPDATE accounts SET balance = balance + 50 WHERE name = 'b'", List<Value>.new().as_slice())?
        c.execute("UPDATE accounts SET balance = balance - 50 WHERE name = 'a'", List<Value>.new().as_slice())
    })
    println("moved: {}", moved.is_ok())
    let row = conn.query_one("SELECT balance FROM accounts WHERE name = 'b'", List<Value>.new().as_slice())?
    println("b has {}", row.int(0)?)
    Result.Ok(())
}
```

This prints `moved: false` and `b has 0`: the second update breaks the `CHECK`, so the first one is rolled back too.

## A connection pool

`db.Pool` holds the connections of any driver: each driver's `Config` is a `Connector`. `get` lends a connection out,
and dropping it returns the connection to the pool. A connection with an open transaction is rolled back first.

`PoolConfig.acquire_timeout` limits the time spent waiting for a pool slot (30 seconds by default). An immediately
available slot is tried even when the timeout is zero. Once the caller has queued, a slot returned at or after its
deadline cannot be claimed by that caller: `get` reports `DbError.PoolTimeout`. Opening a connection or checking an
idle connection with a ping uses the driver's own I/O timeouts, not this queue budget.

```carrot
use db.{Connection, Pool, PoolConfig, Value}
use postgres

fn main(): Result<()> {
    let mut settings = PoolConfig.new()
    settings.max_size = 4
    let pool = Pool.new(postgres.Config.parse("postgres://app:secret@localhost/shop")?, settings)
    let mut conn = pool.get()?
    let rows = conn.query("SELECT name FROM people WHERE age > $1", [Value.Int(30)].to_list().as_slice())?
    println("{} people", rows.len())
    Result.Ok(())
}
```

Statements that take parameters are prepared once on each connection and kept in a small cache. When the same SQL
runs again, the driver skips parsing and planning.

## Redis and MongoDB

They are not SQL databases, so their clients have their own methods. They can still sit in a `db.Pool`.

```carrot
use mongodb
use mongodb.{Bson, Document}
use redis

fn main(): Result<()> {
    let mut cache = redis.connect("redis://localhost")?
    let visits = cache.incr("visits")?

    let mut store = mongodb.connect("mongodb://localhost/shop")?
    let _ = store.insert_one("visits", Document.new().with("n", Bson.from(visits)))?
    println("{} visits recorded", store.count("visits", Document.new())?)
    Result.Ok(())
}
```

## Query builder and dialects

`select`, `insert`, `update`, and `delete_from` build parameterized statements for `Dialect.Sqlite`,
`Dialect.Postgres`, and `Dialect.Mysql`. User values are always placed in `params` as bound parameters (`?` or
`$1`, `$2`, ...), never concatenated into SQL, and identifiers are safely quoted for each dialect.

```carrot
use db.{Dialect, Expr, Value, delete_from, insert, select, update}
use sqlite

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    conn.batch(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, age INTEGER, active INTEGER NOT NULL);
         CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, title TEXT NOT NULL);",
    )?

    let _ = insert("users")
        .set("name", Value.from("Ada"))
        .set("age", Value.Int(36))
        .set("active", Value.Bool(true))
        .run(&mut conn, Dialect.Sqlite)?
    let _ = insert("users")
        .set("name", Value.from("Grace"))
        .set_null("age")
        .set("active", Value.Bool(true))
        .run(&mut conn, Dialect.Sqlite)?
    let _ = insert("posts")
        .set("user_id", Value.Int(1))
        .set("title", Value.from("Analytical Engine"))
        .run(&mut conn, Dialect.Sqlite)?

    // Composable WHERE with joins and bound parameters.
    let filter = Expr.or(Expr.gt("users.age", Value.Int(30)), Expr.is_null("users.age"))
    let rows = select("posts")
        .column_as("users.name", "author")
        .column("posts.title")
        .inner_join("users", "posts.user_id", "users.id")
        .where_eq("users.active", Value.Bool(true))
        .where_expr(filter)
        .order_asc("posts.id")
        .limit(10)
        .fetch_rows(&mut conn, Dialect.Sqlite)?
    println("{} - {}", rows.rows[0].text_named("author")?, rows.rows[0].text_named("title")?)

    // UPDATE and DELETE with RETURNING (SQLite and PostgreSQL).
    let updated = update("users")
        .set("age", Value.Int(37))
        .where_eq("name", Value.from("Ada"))
        .returning(["age"])
        .query(&mut conn, Dialect.Sqlite)?
    println("updated age: {}", updated.rows[0].int(0)?)

    let deleted = delete_from("users")
        .where_eq("name", Value.from("Grace"))
        .returning(["id"])
        .query(&mut conn, Dialect.Sqlite)?
    println("deleted: {}", deleted.len())

    // Inspect the exact SQL produced for PostgreSQL and MySQL (injection strings stay bound).
    let pg = select("users")
        .columns(["id", "name"])
        .where_eq("name", Value.from("' OR '1'='1"))
        .limit(5)
        .build(Dialect.Postgres)?
    println("pg sql: {}", pg.sql)
    println("pg params: {}", pg.params.len())

    let my = insert("users").set("name", Value.from("Ada")).on_conflict_do_nothing().build(Dialect.Mysql)?
    println("mysql sql: {}", my.sql)
    Result.Ok(())
}
```

## Row decoding with reflection

Derive `FromRow` on a struct to decode query results through compile-time reflection (`spec/reflection.md`).
`#[Table(name: "...")]` sets the table name for `select_for<T>()`, `#[Column(name: "...")]` maps a field to a
different column name, `#[Column(skip: true)]` omits a field and fills it with `Default.default()`, and `Option<T>`
handles `NULL` columns.

```carrot
use db.{Column, Dialect, FromRow, Table, Value, insert, select_for}
use sqlite

#[Table(name: "accounts")]
struct Account : FromRow {
    id: i64,
    #[Column(name: "full_name")]
    name: String,
    age: Option<i32>,
    active: bool,
    #[Column(skip: true)]
    cached: bool,
}

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    conn.batch(
        "CREATE TABLE accounts (id INTEGER PRIMARY KEY, full_name TEXT NOT NULL, age INTEGER, active INTEGER NOT NULL)",
    )?
    let _ = insert("accounts")
        .set("full_name", Value.from("Ada"))
        .set("age", Value.Int(36))
        .set("active", Value.Bool(true))
        .run(&mut conn, Dialect.Sqlite)?
    let _ = insert("accounts")
        .set("full_name", Value.from("Grace"))
        .set_null("age")
        .set("active", Value.Bool(false))
        .run(&mut conn, Dialect.Sqlite)?

    let accounts = select_for<Account>()
        .order_asc("id")
        .all<sqlite.Database, Account>(&mut conn, Dialect.Sqlite)?
    for a in accounts.iter() {
        println("{} {} age={:?} active={} cached={}", a.id, a.name, a.age, a.active, a.cached)
    }

    let missing = select_for<Account>()
        .where_eq("id", Value.Int(999))
        .opt<sqlite.Database, Account>(&mut conn, Dialect.Sqlite)?
    println("missing: {}", missing.is_none())
    Result.Ok(())
}
```

## Versioned schema migrations

`Migration` pairs a version number and name with `up`/`down` SQL scripts and a normalized SHA-256 checksum. `Migrator`
manages the `schema_migrations` tracking table (customizable with `with_table`), applies migrations inside
transactions, detects checksum drift, and rolls back scripts in descending order.

```carrot
use db.{Dialect, Migration, Migrator}
use sqlite

fn main(): Result<()> {
    let mut conn = sqlite.open(":memory:")?
    let migrations = [
        Migration.new(
            1,
            "create_users",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
            "DROP TABLE users",
        ),
        Migration.new(
            2,
            "add_email",
            "ALTER TABLE users ADD COLUMN email TEXT",
            "ALTER TABLE users DROP COLUMN email",
        ),
    ]
    let list = migrations.to_list()
    let migrator = Migrator.new(Dialect.Sqlite)

    // Apply only up to version 1, inspect status, then apply the rest.
    let first = migrator.up_to(&mut conn, list.as_slice(), 1)?
    println("applied first: {}", first.len())

    for s in migrator.status(&mut conn, list.as_slice())?.iter() {
        println("{}_{}: applied={} ok={}", s.version, s.name, s.applied, s.checksum_match)
    }

    let rest = migrator.up(&mut conn, list.as_slice())?
    println("applied rest: {}", rest.len())
    migrator.verify(&mut conn, list.as_slice())?

    // Roll back one migration, then reset everything remaining.
    let reverted = migrator.down(&mut conn, list.as_slice(), 1)?
    println("reverted: {:?}", reverted)
    let cleared = migrator.reset(&mut conn, list.as_slice())?
    println("reset: {:?}", cleared)
    Result.Ok(())
}
```

## Migration CLI runner

To manage `<NNNN>_<name>.up.sql` and `<NNNN>_<name>.down.sql` files on disk, wire `db.run_migrate_cli` to your
command-line arguments. It supports `up`, `down`, `reset`, `status`, `verify`, `new`, and `help`:

```carrot
use db.{Dialect, run_migrate_cli}
use sqlite

fn main(): Result<()> {
    let dir = "carrot_db_example_migrations"
    let _ = fs.remove_dir_all(dir)
    let mut conn = sqlite.open(":memory:")?

    let _ = run_migrate_cli(["new".to_string(), "create users".to_string(), "--dir".to_string(), dir.to_string()].to_list().as_slice(), &mut conn, Dialect.Sqlite)?
    for entry in fs.read_dir(dir)? {
        let full = Path.new(dir).join(entry.as_str())
        if entry.ends_with(".up.sql") {
            io.write_file(full.as_str(), "CREATE TABLE users (id INTEGER PRIMARY KEY);")?
        } else if entry.ends_with(".down.sql") {
            io.write_file(full.as_str(), "DROP TABLE users;")?
        }
    }

    println(run_migrate_cli(["status".to_string(), "--dir".to_string(), dir.to_string()].to_list().as_slice(), &mut conn, Dialect.Sqlite)?)
    println(run_migrate_cli(["up".to_string(), "--dir".to_string(), dir.to_string()].to_list().as_slice(), &mut conn, Dialect.Sqlite)?)
    println(run_migrate_cli(["verify".to_string(), "--dir".to_string(), dir.to_string()].to_list().as_slice(), &mut conn, Dialect.Sqlite)?)
    println(run_migrate_cli(["down".to_string(), "--dir".to_string(), dir.to_string()].to_list().as_slice(), &mut conn, Dialect.Sqlite)?)
    let _ = fs.remove_dir_all(dir)
    Result.Ok(())
}
```
