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
  - Runs containing non-WinAnsi characters use one embedded Carrot PDF Sans (DejaVu Sans 2.37 subset) fallback regardless of the requested Base-14 family. Latin, Greek, Cyrillic and selected math and symbol glyphs have actual outlines, advances, CID-to-glyph and ToUnicode maps. Uncovered glyphs (including CJK), controls and non-BMP text return `PdfError.UnsupportedGlyph` before the page changes; this is not a complex-script shaping engine. See `LICENSE-DEJAVU.txt` and `generate_font.py` for licensing and regeneration.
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

## Typed errors

Public operations return `PdfError`, which implements `Error`. In a `fn main(): Result<()>`, propagate a failure directly with `?`. Code that previously returned `Result<T, String>` can migrate its error type or explicitly use `.map_err(|e| e.to_string())` at that boundary.
