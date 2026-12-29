# xlsx

Read-only, bounded OOXML `.xlsx` workbook reader built on Carrot's official `archive` and `xml` packages (issue #1837).

## Capabilities

- Opens `.xlsx` workbooks from bytes (`Workbook.from_bytes`) or disk (`Workbook.open`) under strict `XlsxLimits` (per-entry decompression limit, total uncompressed byte budget, maximum cells, maximum shared strings, maximum XML depth).
- Parses `xl/workbook.xml` and `xl/_rels/workbook.xml.rels` to expose ordered `SheetInfo` metadata (`name`, `sheet_id`, `rel_id`, `path`) and the workbook's `date1904` epoch flag.
- Parses `xl/sharedStrings.xml` supporting plain `<si><t>` and rich-text `<si><r><t>` runs while preserving whitespace (`xml:space="preserve"`).
- Parses `xl/styles.xml` built-in Excel date format IDs (`14`–`22`, `45`–`47`) and custom date format codes, surfacing date cells as `CellValue.DateSerial(f64)` with `excel_serial_to_ymd(serial, date1904)` calendar conversion.
- Parses sparse worksheet cells (`A1` -> `(row, col)`), supporting shared strings (`s`), inline strings (`inlineStr`), formula strings (`str`), booleans (`b`), errors (`e`), numbers, and ISO dates/times (`t="d"`). ISO dates, date-times, and time-only values surface as the same `DateSerial` used for styled numeric cells. Its fractional day retains time of day at Excel double precision; offsets in date-times are normalized to UTC. Invalid dates and clocks produce a cell-specific `InvalidValue`.
- Preserves both **cached formula values** and **formula text** (`Cell.formula`) without executing formulas or following external workbook links (`externalLinks` and external relationship targets are never opened or fetched).

## Example

```carrot
use xlsx

let date = xlsx.excel_serial_to_ymd(45292.0).unwrap()
assert_eq(date.year, 2024)
assert_eq(date.month, 1)
assert_eq(date.day, 1)
```
