# The `kv` package: a single-file, crash-safe key-value store

This file is the behavior of the `kv` official package: a durable ordered key-value store in one page file, with ACID
transactions, copy-on-write shadow-paging commits, ordered iteration, range scans, prefix scans, and typed tables
through `bincode` (issue #601). It is an ordinary Carrot package in `packages/kv`, reached with `use kv` and no
manifest entry (`packages.md`, PKG15). It builds on the `bincode` package (issue #540) and the advisory writer lock
of the `filelock` package (issue #594).

```
enum KvErrorKind : Copy, Clone, Eq, Debug {
    Io,
    Corrupt,
    Encoding,
}

error enum KvError : Clone, Eq, Debug {
    Io(IoError)                           from "{0}"
    Corrupt(String)                       "corrupt key-value store: {0}"
    Encoding(String)                      "cannot encode key-value table value: {0}"
}

struct Options : Clone, Eq, Debug {
    create: bool                          // defaults to true in Options.new()
}

struct Database : Clone, Eq, Debug {
    fn open(path: str): Result<Database, KvError>
    fn open_with(path: str, options: Options): Result<Database, KvError>
    fn path(&self): str
    fn begin_read(&self): Result<ReadTransaction, KvError>
    fn begin_write(&self): Result<WriteTransaction, KvError>
}

struct Table<T> {
    fn new(name: str): Table<T>
    fn name(&self): str
}

struct ReadTransaction {
    fn is_empty(&self): bool
    fn len(&self): usize
    fn get(&self, key: str): Option<List<u8>>
    fn contains(&self, key: str): bool
    fn keys(&self): List<String>
    fn values(&self): List<List<u8>>
    fn entries(&self): List<(String, List<u8>)>
    fn range(&self, low: str, high: str): List<(String, List<u8>)>
    fn prefix(&self, prefix: str): List<(String, List<u8>)>
    fn iter(&self): KvIter
    fn get_table<T: Deserialize>(&self, table: &Table<T>, key: str): Result<Option<T>, KvError>
    fn entries_table<T: Deserialize>(&self, table: &Table<T>): Result<List<(String, T)>, KvError>
    fn range_table<T: Deserialize>(&self, table: &Table<T>, low: str, high: str): Result<List<(String, T)>, KvError>
    fn prefix_table<T: Deserialize>(&self, table: &Table<T>, prefix: str): Result<List<(String, T)>, KvError>
}

struct WriteTransaction {
    fn is_empty(&self): bool
    fn len(&self): usize
    fn get(&self, key: str): Option<List<u8>>
    fn contains(&self, key: str): bool
    fn put(&mut self, key: str, value: [u8]): Option<List<u8>>
    fn delete(&mut self, key: str): Option<List<u8>>
    fn keys(&self): List<String>
    fn values(&self): List<List<u8>>
    fn entries(&self): List<(String, List<u8>)>
    fn iter(&self): KvIter
    fn range(&self, low: str, high: str): List<(String, List<u8>)>
    fn prefix(&self, prefix: str): List<(String, List<u8>)>
    fn get_table<T: Deserialize>(&self, table: &Table<T>, key: str): Result<Option<T>, KvError>
    fn put_table<T: Serialize>(&mut self, table: &Table<T>, key: str, value: &T): Result<(), KvError>
    fn delete_table<T: Deserialize>(&mut self, table: &Table<T>, key: str): Result<Option<T>, KvError>
    fn entries_table<T: Deserialize>(&self, table: &Table<T>): Result<List<(String, T)>, KvError>
    fn range_table<T: Deserialize>(&self, table: &Table<T>, low: str, high: str): Result<List<(String, T)>, KvError>
    fn prefix_table<T: Deserialize>(&self, table: &Table<T>, prefix: str): Result<List<(String, T)>, KvError>
    fn commit(&self): Result<(), KvError>
    fn rollback(self)
    fn staged_entries(&self): List<(String, List<u8>)>
}

struct KvIter : Iterator<(String, List<u8>)> { }
```

## Rules

- **KV1. One page file and the writer lock.** A database's data is one file at its path. The file is a sequence of
  4096-byte pages: pages 0 and 1 are the alternating meta pages and the remaining pages hold the tree nodes. Writers
  coordinate through an advisory exclusive lock on the companion `<path>.lock` file (`filelock.md`, FL1-FL3) so two
  writers in one process or different processes never commit at the same time; readers do not take that lock. The lock
  is released when the write transaction is committed, rolled back, or dropped. `Database.open` creates the file and its
  two initial meta pages when it is missing; `Database.open_with` with `options.create = false` reports a missing or
  empty file as an error.
- **KV2. Checksummed alternating meta pages (shadow paging).** Page 0 and page 1 each hold a meta record: the magic
  `CARROTKV`, format version 1, page size 4096, a monotonic generation, the root page id (0 for an empty tree), the
  file's page count, and a checksum over the record. Opening the database decodes both meta pages, ignores an invalid
  one, and chooses the valid page with the higher generation. A commit writes a complete new tree's pages at and after
  the current committed page count, synchronizes the file, then writes the inactive meta page with generation + 1 and
  the new root and page count, and synchronizes again. Old pages are never overwritten, so a process killed or a
  power loss at any point leaves either the old meta page valid or the new one valid, never a mixture; if both meta
  pages are invalid the file is reported as `KvError.Corrupt`. Truncating the file past a referenced page or corrupting
  a data page fails its page checksum and is also reported as `Corrupt`.
- **KV3. Copy-on-write B-tree (decision: B-tree, not LSM).** The committed entries form a classic B-tree with at most
  11 keys and 12 children per node (minimum degree 6). Each node record is serialized and stored as a chain of page
  payloads, each page carrying its own checksum. A commit builds the new tree from the transaction's sorted entries
  and writes every node as fresh pages (copy-on-write); the previous generation's pages stay untouched until the meta
  page is switched. B-tree was chosen over an LSM design because the store is one file: shadow paging gives atomic
  commits and crash safety without a write-ahead log or background compaction, while a B-tree still provides ordered
  iteration, range scans, and prefix scans directly over the sorted keys. A database reopened after a crash or a normal
  close loads the same tree.
- **KV4. ACID transactions, one writer and many readers.** `Database.begin_read` loads the latest committed generation
  into an immutable reader snapshot. A `ReadTransaction` never sees a later commit and never blocks a writer, and
  readers do not wait for each other. `Database.begin_write` acquires the writer lock, loads the latest committed
  state, and stages changes in a private tree; it sees its own staged puts and deletes. Dropping a `WriteTransaction`
  or calling `rollback` discards its changes and releases the lock. `commit` writes the staged tree as the next shadow
  generation; it is all-or-nothing, durable when it returns, and isolated because concurrent readers see either the old
  committed snapshot or the new one. A second writer waits on the writer lock until the first transaction commits or
  rolls back. `Key` and value byte lengths are limited only by available memory; empty values are allowed.
- **KV5. Ordered keys, range scans, and prefix scans.** Raw keys are UTF-8 text and order by their bytes. `keys`,
  `values`, `entries`, and `iter` visit raw keys in ascending order. `range(low, high)` returns the raw entries with
  `low <= key <= high`, both bounds inclusive, in ascending order (an empty list when `low > high`).
  `prefix(prefix)` returns the raw entries whose keys start with `prefix`, in ascending order. `len` and `is_empty`
  count raw entries. `put` and `delete` return the previous raw value when the key existed; `KvIter.next` yields owned
  `(String, List<u8>)` pairs.
- **KV6. Typed tables and `bincode`.** `Table<T>.new(name)` names a typed table; tables are independent of raw keys
  and of each other even when their keys match, and table names are length-framed so `user` and `users` never
  collide. `WriteTransaction.put_table` encodes `T` with `bincode.to_bytes` and stores the bytes;
  `ReadTransaction.get_table` and the write transaction's `get_table` decode them with `bincode.from_bytes`.
  `entries_table`, `range_table`, and `prefix_table` return the same ordered, inclusive-range, and prefix views as the
  raw methods, with decoded `T` values; `delete_table` returns the previous decoded value when the key existed and
  leaves the entry untouched if it cannot be decoded. A value that does not encode or decode is reported as
  `KvError.Encoding` with the serializer's message. `Table<T>` methods are on the transaction, so typed and raw
  operations share one transaction and commit atomically.
- **KV7. Errors.** Every fallible database operation returns `Result<T, KvError>`. `KvError.kind()` classifies it as
  `KvErrorKind.Io` (a file or lock failure wraps the `IoError`), `Corrupt` (invalid magic/version/checksum, a page out of
  range, a damaged key, an inconsistent child count, out-of-order keys, or a tree deeper than 64 levels), or `Encoding`
  (a `bincode` failure for a typed table value). `Database.open` on an existing invalid file does not overwrite it.
- **KV8. Format stability.** The magic, format version, page size, little-endian record layout, and metadata layout are
  versioned together. A reader ignores nothing in the meta record and rejects an unknown version or page size as
  corrupt; changing the layout changes the version.

## Tests

| Rule | Tests |
| --- | --- |
| KV1, KV2 | `packages/kv/src/tests.ct` (`missing, empty, and corrupt files fail safely`: fallback to the old meta page, both meta pages invalid, and a damaged data page), `carrot_test_driver check_kv` (a fresh file, a lock file, and killing the writer) |
| KV2, KV4 | `carrot_test_driver check_kv` (a writer holds staged changes while readers see the old snapshot, a second writer waits, then all commits appear; eight killed writer processes verify to a whole committed transaction) |
| KV3 | `packages/kv/src/tests.ct` (`large values and many keys span pages and survive reopen`: 300 keys and a 20,000-byte value span tree nodes and page chains across reopen), `carrot_test_driver check_kv` (`vectors` over `tests/kv/vectors.txt`) |
| KV4 | `packages/kv/src/tests.ct` (`rollback, own writes, and snapshot isolation`) |
| KV5 | `packages/kv/src/tests.ct` (`ordered iteration, range scans, and prefix scans`), `carrot_test_driver check_kv` (`tests/kv/vectors.txt`), `tests/s3_kv/basic.ct` |
| KV6 | `packages/kv/src/tests.ct` (`typed tables round-trip through bincode and stay separate`, including a wrong-type decode reporting `Encoding`), `carrot_test_driver check_kv` (`verify` checks raw keys and a typed table agree after a crash), `tests/s3_kv/basic.ct` |
| KV7, KV8 | `packages/kv/src/tests.ct` (`missing, empty, and corrupt files fail safely`); the package's doc examples (`carrot test packages/kv`) |

`target/carrot_test_driver check_kv` runs the package's tests in debug and release, builds the fixture program,
checks `carrot.lock` pins `kv` as official, drives `tests/kv/vectors.txt`, exercises the cross-process writer lock
and reader snapshot, and kills a committing writer at eight varied points before verifying the reopened file. CI runs
that check and `tests/s3_kv/basic.ct` on Linux, macOS, and Windows.
