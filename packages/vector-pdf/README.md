# Vector PDF

`vector_pdf` is a standalone, deterministic PDF 1.4 writer for reports, charts, and structured vector output outside Radish (issue #1838).

## Capabilities

- **Multi-page deterministic PDF 1.4 output**: byte-for-byte identical output across runs with exact `xref` byte offsets and bounded page, command, and stream limits.
- **RGB colors**: `PdfColor` (`rgb`, `from_f64`, `black`, `white`) for text, strokes, and fills.
- **Vector graphics & path builder**:
  - `stroke_path` (open or closed polylines with configurable line width and color)
  - `fill_path` (filled polygons)
  - `stroke_rect` and `fill_rect`
  - `cubic_bezier` (cubic Bézier curves)
  - `PdfPath` builder (`move_to`, `line_to`, `curve_to`, `close`) drawn via `draw_path` with optional stroke and/or fill.
- **Positioned selectable UTF-8 text**:
  - Built-in PDF standard font families (`PdfFont.Helvetica`, `HelveticaBold`, `Courier`, `TimesRoman`).
  - Printable ASCII, Latin-1, and WinAnsi punctuation (`€`, `–`, `—`, smart quotes, `•`, `…`, `™`) encoded with `/WinAnsiEncoding` and an explicit `/ToUnicode` CMap.
  - Non-WinAnsi BMP Unicode characters (Greek, Cyrillic, symbols, CJK, etc.) encoded with deterministic Type0 `/Identity-H` font mappings and a sorted `/ToUnicode` CMap so text extractors recover the exact UTF-8 string.
  - Control characters and unsupported non-BMP codepoints are rejected before mutating the page.

## Example

```carrot
use vector_pdf.{PdfColor, PdfDocument, PdfFont, PdfPage, PdfPath, PdfPoint}

let mut doc = PdfDocument.new()
let mut page = PdfPage.new(300, 200).unwrap()
page.fill_rect(PdfPoint { x: 10, y: 10 }, 280, 180, color: PdfColor.rgb(248, 250, 252)).unwrap()
page.stroke_rect(PdfPoint { x: 10, y: 10 }, 280, 180, line_width: 1, color: PdfColor.rgb(30, 64, 175)).unwrap()
page.text(
    PdfPoint { x: 24, y: 160 },
    14,
    "Café report — α/β",
    font: PdfFont.HelveticaBold,
    color: PdfColor.rgb(15, 23, 42),
).unwrap()

let mut path = PdfPath.new()
path.move_to(PdfPoint { x: 24, y: 40 })
path.curve_to(PdfPoint { x: 80, y: 120 }, PdfPoint { x: 180, y: 20 }, PdfPoint { x: 260, y: 100 })
page.draw_path(&path, stroke: Option.Some(PdfColor.rgb(220, 38, 38)), line_width: 2).unwrap()

doc.add_page(page).unwrap()
let pdf = doc.render().unwrap()
assert(pdf.as_str().starts_with("%PDF-1.4\n"))
```
