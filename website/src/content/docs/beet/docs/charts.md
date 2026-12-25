---
title: Charts, canvas, and maps
description: Visualize metrics with gauges, sparklines, bar charts, XY plots, Braille canvas shapes, world maps, and calendars.
---

Beet includes a full suite of data visualization widgets modeled on Ratatui's chart and canvas primitives:

- **`Gauge` and `LineGauge`**: fractional progress bars with labels and custom styles.
- **`Sparkline`**: compact vertical block series (`▁`..`█`) with support for missing samples.
- **`BarChart` and `BarGroup`**: vertical or horizontal grouped bar charts.
- **`Chart` and `Dataset`**: multi-series line and scatter plots with labeled `Axis` ticks and adaptive legend
  placement.
- **`Canvas` and `Shape`**: coordinate-mapped vector drawing (`Line`, `Rectangle`, `Circle`, `Points`, `Map`) using
  `Marker.Braille`, `Marker.HalfBlock`, `Marker.Dot`, or `Marker.Block`.
- **`Calendar` and `CalendarEvents`**: month grids with custom event styles.

```carrot
use beet.{Buffer, Gauge, Rect, Sparkline, Style}

test "gauge and sparkline render into a buffer" {
    let mut gbuf = Buffer.empty(Rect.new(0, 0, 16, 1))
    Gauge.new().ratio(0.5).label("50%").render(Rect.new(0, 0, 16, 1), &mut gbuf)
    assert(gbuf.plain().contains("50%"))?

    let mut sbuf = Buffer.empty(Rect.new(0, 0, 5, 1))
    let samples: [u64; 5] = [1, 3, 7, 5, 2]
    Sparkline.new().data(samples[0..5]).style(Style.new().green()).render(Rect.new(0, 0, 5, 1), &mut sbuf)
    assert(sbuf.plain().len() > 0)?
}
```
