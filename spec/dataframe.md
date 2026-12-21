# Dataframes (`dataframe`, #1305)

The official `dataframe` package is a typed, eager in-memory table library.
Refer to the [package walkthrough](../packages/dataframe/README.md) for a runnable
load, filter, group, and export example.

## FR1. Columns and schemas

- A `Table` stores ordered, named columns of equal length. Each column holds a
  homogeneous `List<Option<T>>`: `i64`, finite `f64`, `bool`, or `String`.
  It does not store a heap allocation for a dynamically typed value in each cell.
- `Key<T>.new(name)` names a column. `add` transfers an owned list from the
  caller. `column` returns an owned snapshot. Both check the named column and
  actual type where applicable; keys are not permanently bound to one table.
- The first column fixes the number of rows in a new table. Insertion checks
  duplicate or empty names, inconsistent lengths, non-finite numeric cells,
  and size limits. `names` copies names in table order.

## FR2. Eager transformations

`select` copies columns in caller-supplied order and rejects duplicate or
unknown names. An empty projection keeps the original row count. `filter`
passes a borrow of each nullable cell to its predicate in input order.
`sorted` uses stable ordering and puts nulls last in either direction.
`sorted_by` accepts multiple `SortKey` values: each has independent direction
and null placement, is compared in the caller's key order, and preserves input
order among ties. An empty sort key list copies the table unchanged.
`concat` requires identical ordered names and types, then stacks right
rows after left rows. Transformations leave their inputs unchanged.

## FR3. Grouping and joining

- `group_by` accepts any supported column type as a key. Groups appear in first
  occurrence order; null keys form a single group. The result starts with the
  grouping column, then measure outputs in caller order. `group_by_columns`
  accepts a nonempty ordered list of distinct columns,
  grouping on the complete tuple. Null equals null in each key position.
  Its output starts with all grouping columns in the requested order; groups
  still appear in original first-occurrence order, not sorted order.
- Aggregates ignore null cells. `Count` is an `i64` count of non-null values,
  including zero for an all-null group; other aggregates yield null in that
  case. Only integer and floating-point columns support non-count aggregates.
  Integer sums accumulate as `i128` and fail if the result cannot be expressed
  as `i64`. Means are `f64`, including for integer inputs; rounding therefore
  follows floating-point precision. Non-finite aggregate results fail.
- Inner and left joins reconcile keys of the same column type.
  Null is never a match. Output is ordered by left input row, then by each
  matching right input row. A left join includes unmatched left rows with
  nulls in the appended columns. The right key is omitted; the optional
  prefix changes the names of all other right columns before validating
  collisions.
- Finite float keys use exact binary64 identity with `-0.0` and `+0.0` treated
  as equal in grouping and joins. Adjacent representable values stay distinct.
  The first group row and each matched left row keep their original key bits,
  including the sign of zero. Sorting continues to use total order, in which
  negative zero sorts before positive zero. NaN and infinity are rejected on
  column insertion, not compared as keys.

## FR4. Structured exchange and bounds

`ColumnSpec` explicitly declares a name and a nullable `Dtype`; types are
never inferred. Imports accept columns or named fields in any order and
return schema order. Unknown, duplicate, missing, or ill-typed fields are
errors; JSON records must provide every field, including explicit nulls.

CSV uses the official `csv` package's comma-delimited dialect: blank
physical lines are skipped, an unquoted empty field is null, and a quoted
empty field in a record of two or more fields is empty text. A lone quoted
empty field represents null. Export refuses a single text column that
includes empty text, or a nonempty table without columns, rather than losing
information. The opt-in `blank_single_nulls: true` option on both CSV
entry points instead preserves physical blank records as null for
one-column files and treats quoted empty fields as empty strings.
Blank lines before the header or in wider records still skip.
CSV output uses LF. JSON uses the official `json` serialization
framework and preserves empty text versus null without a dialect change.

An in-memory table is bounded to 1,000,000 rows, 256 columns, and 8,000,000
cells; imports additionally cap the input text at 32 MiB. Bounds are checked
before materializing join results. These limits are counts, not a byte
budget on owned string contents; there is no query planner, streaming engine,
or Arrow/Parquet backend.

## Verification

- `carrot test --offline --lib packages/dataframe` and its `--release` variant:
  typed operations, a byte-for-byte fixture matrix and error boundaries.
- `carrot test --offline --doc packages/dataframe`: runnable public API
  examples.
- `tests/s3_dataframe/wrong_key.ct`: E0003 when an integer column result is
  assigned to a string column type.
