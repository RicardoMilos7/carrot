---
title: Layout and caching
description: Split rectangles with constraints, flex distribution, shared borders, spacers, and LayoutCache.
---

`Layout` divides a `Rect` along one axis using a deterministic integer constraint solver. Nest `Layout.vertical` and
`Layout.horizontal` splits to construct grids, sidebars, toolbars, and centered modals.

## Constraints and priority

Constraints are satisfied in priority order: `Min`, `Length`, `Percentage`, `Ratio`, `Max`, and finally `Fill(weight)`.

```carrot
use beet.{Constraint, Flex, Layout, Margin, Rect}

test "constraints, flex, and constraint helpers" {
    let area = Rect.new(0, 0, 40, 10)
    let rows = Layout.vertical([Constraint.Length(2), Constraint.Fill(1), Constraint.Length(1)]).split(area)
    assert_eq(rows[0].height, 2)?
    assert_eq(rows[1].height, 7)?
    assert_eq(rows[2].height, 1)?

    let fills: [usize; 2] = [1, 2]
    let cols = Layout
        .new(beet.Direction.Horizontal, Constraint.from_fills(fills[0..2]).as_slice())
        .margins(Margin.new(1, 0))
        .spacing(1)
        .flex(Flex.Center)
        .split(rows[1])
    assert_eq(cols.len(), 2)?
}
```

## Shared borders and spacers

- `overlap(1)` lets adjacent bordered `Block` panels share a single border column or row instead of doubling lines.
- `split_with_spacers(area)` returns both the content tracks and the leading, intermediate, and trailing gap
  rectangles so you can paint dividers in the gaps.
- `Rect` helpers include `inner`, `intersection`, `union`, `clamp`, `centered`, `centered_horizontally`,
  `centered_vertically`, `offset`, `rows`, `columns`, and `positions`.

## Caching repeated splits

For complex layouts evaluated every frame, keep a `LayoutCache` in your state. Up to 16 tracks use stack scratch
storage in `Layout.split`, and `LayoutCache` reuses evicted entries in place:

```carrot
use beet.{Constraint, Layout, LayoutCache, Rect}

test "layout cache returns identical chunks" {
    let layout = Layout.horizontal([Constraint.Length(16), Constraint.Fill(1)])
    let mut cache = LayoutCache.new(8)
    let area = Rect.new(0, 0, 80, 24)
    assert_eq(cache.split(&layout, area), layout.split(area))?
    assert_eq(cache.len(), 1)?
    cache.clear()
    assert_eq(cache.len(), 0)?
}
```
