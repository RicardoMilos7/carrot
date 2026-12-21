# Dataframes

`dataframe` is Carrot's in-memory package for working with typed, nullable tables.
Columns hold contiguous `List<Option<T>>` buffers for `i64`, finite `f64`, `bool`,
and `String`. Import it directly with `use dataframe`.

This example loads a CSV, keeps positive shipments, and totals units by region:

```carrot
use dataframe.{Aggregate, ColumnSpec, Dtype, Key, Measure, from_csv}

fn main(): Result<()> {
    let schema = [ColumnSpec.new("region", Dtype.Text), ColumnSpec.new("units", Dtype.Int)]
    let sales = from_csv("region,units\nnorth,2\nsouth,1\nnorth,3\nnorth,\n", schema[0..2])?
    let region = Key<String>.new("region")
    let units = Key<i64>.new("units")
    let present = sales.filter(&units, |cell| cell.is_some_and(|units| units > 0))?
    let sums = [Measure.new("units", Aggregate.Sum, "total")]
    let summary = present.group_by(&region, sums[0..1])?
    assert_eq(summary.to_csv()?.as_str(), "region,total\nnorth,5\nsouth,1\n")
    Result.Ok(())
}
```

- **Build or inspect:** Attach typed columns with `Table.add`. Use a `Key<T>` and
  `Table.column` to obtain an owned nullable list. A nonexistent name or a key
  whose type differs from the stored column is an error.
- **Transform:** `select` chooses columns in the requested order; `filter`
  accepts a typed predicate that sees nulls; `sorted` is stable and puts nulls
  last. Use `sorted_by` with multiple `SortKey` values for independent direction
  and null placement. `concat` stacks identical schemas.
- **Summarize:** `group_by` produces one row per key in first-seen order.
  Use `group_by_columns` to group by a tuple like region and year. Null keys
  form a group of their own in each key position. `Count` counts non-null values;
  `Sum`, `Mean`, `Min`, and `Max` operate on numeric columns, ignoring nulls.
- **Relate tables:** `inner_join` and `left_join` compare keys of the same type.
  Null keys never match. In joins and grouping, finite floats match exactly
  except that negative and positive zero match one another. When multiple right rows
  match, each appears in right input order. Supply a prefix if other right
  column names overlap left column names.
- **Exchange:** `from_csv` and `from_json` take a schema rather than inferring
  types. `to_csv` writes a header and LF endings; `to_json` writes records with
  explicit nulls. To round-trip a single text column with both empty strings
  and nulls, pass `blank_single_nulls: true` to both CSV calls. Blank records
  then mean null, while `""` means empty text. Use JSON when exchanging this
  data with tools that skip blank CSV records.

These are eager operations, not a lazy query engine or out-of-core storage.
See [the specification](https://github.com/RicardoMilos7/carrot/blob/7d9d008aa2a7f5fba6b3c98db1e7dcd8d82d377d/spec/dataframe.md) for precise null, ordering, and
size rules.
