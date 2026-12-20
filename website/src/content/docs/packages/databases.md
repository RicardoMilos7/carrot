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
