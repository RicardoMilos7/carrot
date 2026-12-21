# charts

Build line, bar, scatter, histogram and pie charts from typed Carrot data.
SVG is self-contained and deterministic: painter order is insertion order,
coordinates are formatted to three decimal places, and text is XML-escaped.
No raster library, JavaScript or network resources are required. The package
does not render PNG; use a separate SVG rasterizer if needed.

```carrot
use charts.{Chart, Kind, Sample, Series}
fn main(): Result<()> {
    let mut chart = Chart.new(Kind.Line)?
    chart.title = "Orders per week".to_string()
    chart.x_label = "Week".to_string()
    chart.y_label = "Orders".to_string()
    chart.add_series(Series.new("Orders", List.from([Sample.new(1.0, 10.0), Sample.new(2.0, 14.0)]), 0x572464))?
    let svg = chart.svg()?
    assert(svg.as_str().contains("</svg>"))
    Result.Ok(())
}
```

Cartesian charts generate 1/2/5×10ⁿ ticks and include a legend for named
series. Bars group on shared numeric X positions and include the zero
baseline. Histograms compute equal-width bins; the upper endpoint is
included in the last bin. A pie slice accepts a nonnegative weight and label.
Labels are bounded and non-interpreted; set a larger viewport for long
legends or many series. `Chart.write_svg` writes to an explicit local path.

Verification: `carrot test packages/charts` compares exact SVG against
all five committed `src/snapshots/*.snap` fixtures, tests escaping and
rejects invalid input. Fixtures are the complete rendered SVG documents
(after the snapshot header).
