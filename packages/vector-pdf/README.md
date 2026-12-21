# Vector PDF

`vector_pdf` is a small standalone, deterministic PDF 1.4 writer for reports.
Each `PdfPage` takes its width and height in points. Add positioned text with
`text()`, or an open or closed polyline with `stroke_path()`. Add pages to a
`PdfDocument` and write the ASCII-safe output of `render()` to a PDF file.
Coordinates are measured in points from the lower-left corner.

Text input is UTF-8. This initial writer covers printable ASCII and Latin-1
letters and punctuation through built-in Helvetica, WinAnsi encoding, and an
explicit PDF ToUnicode mapping. Other characters are rejected, not removed.
The writer does not embed fonts or implement shaping, line wrapping, complex
layout, or signatures. Pages, command counts, and stream sizes are bounded.

```carrot
use vector_pdf.{PdfDocument, PdfPage, PdfPoint}

let mut doc = PdfDocument.new()
let mut page = PdfPage.new(200, 150).unwrap()
page.text(PdfPoint { x: 15, y: 120 }, 12, "Café report").unwrap()
let outline = [PdfPoint { x: 15, y: 15 }, PdfPoint { x: 185, y: 15 },
               PdfPoint { x: 185, y: 100 }, PdfPoint { x: 15, y: 100 }]
page.stroke_path(outline[0..4], true).unwrap()
doc.add_page(page).unwrap()
let pdf = doc.render().unwrap()
```
