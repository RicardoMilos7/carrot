# `kv`

A single-file, crash-safe embedded key-value store (issue #601; the behavior is `spec/kv.md`). Use it with `use kv`;
no `carrot.toml` entry is needed.

The store is a copy-on-write B-tree in one 4096-byte page file with two alternating checksummed meta pages, so commits
use shadow paging: new pages are written and synchronized before the inactive meta page is switched. Readers see a
fixed snapshot and do not block the single writer; a writer commits atomically, and a dropped write transaction rolls
back. Values are arbitrary bytes, and typed tables encode values with `bincode`.

## Usage

```carrot
use kv.{Database, Table}
use std.serialize.{Deserialize, Serialize}

struct Profile : Clone, Eq, Debug, Serialize, Deserialize {
    visits: u64,
    name: String,
}

fn main(): Result<()> {
    let db = Database.open("app.kv")?
    let profiles = Table<Profile>.new("profiles")

    let mut tx = db.begin_write()?
    let _ = tx.put("schema", "1".as_bytes())
    let profile = Profile { visits: 1, name: String.from("Ada") }
    tx.put_table(&profiles, "alice", &profile)?
    tx.commit()?

    let snapshot = db.begin_read()?
    let stored = snapshot.get_table(&profiles, "alice")?.unwrap()
    assert_eq(stored.visits, 1)
    assert(snapshot.contains("schema"))
    for (key, _value) in snapshot.prefix("sch").iter() {
        println("key {key}")
    }
    Result.Ok(())
}
```

## Features

- **Raw key-value operations** with ordered iteration, inclusive range scans, and prefix scans:
  `get`, `put`, `delete`, `keys`, `values`, `entries`, `range`, `prefix`, and `KvIter`.
- **ACID transactions** with one writer and many readers: `begin_read` returns an isolated snapshot,
  `begin_write` stages changes privately behind an exclusive advisory writer lock, `commit` atomically writes a new
  copy-on-write B-tree generation, and `rollback` or dropping the transaction discards it.
- **Crash safety** through checksummed alternating meta pages and checksummed node pages. A kill or crash during a
  commit leaves either the previous committed state or the new one, and opening the file selects the valid meta page
  with the highest generation.
- **Typed tables** through the compact `bincode` format (`Table<T>`, `put_table`, `get_table`, `delete_table`,
  `entries_table`, `range_table`, `prefix_table`), separate from raw keys and from tables with overlapping names.
- **Errors** through `KvError`: `KvErrorKind.Io` wraps the `IoError`, `Corrupt` reports an invalid header, checksum, or
  page structure, and `Encoding` reports a typed value that did not encode or decode.

## Decision: B-tree

The store uses a copy-on-write B-tree, not an LSM. Because the store is a single file, writing the new version's pages
and switching between two checksummed meta pages gives atomic commits and crash safety without a write-ahead log or
background compaction, while the B-tree still answers ordered iteration, range scans, and prefix scans directly.
The full rules are in [`spec/kv.md`](../../spec/kv.md).

## Tests

The package's own tests are `test` items in `src/tests.ct` and its doc examples, run by
`carrot test packages/kv` (debug and release). Fixture-driven checks live in `tests/kv/vectors.txt` and the
conformance case in `tests/s3_kv/basic.ct`. `target/carrot_test_driver check_kv` runs those, checks the official
package pin, exercises cross-process readers and a waiting writer, and kills a writer at eight varied points while it
commits before verifying the reopened database.
