---
title: Styles and themes
description: Compose colors, modifiers, ColorLevel fallbacks, built-in themes, and scoped subtree overrides.
---

Beet packs foreground, background, underline color, and modifier flags into a small `Copy` `Style` value so styling
cells stays fast and composable.

## Colors and modifiers

Chain fluent color and modifier helpers on `Style.new()` or on `Span`/`Line` via `Styled`:

```carrot
use beet.{Color, Modifier, Style}

test "style composition and blending" {
    let base = Style.new().fg(Color.Rgb(220, 68, 118)).bold()
    let patched = base.patch(Style.new().italic().on_black())
    assert(patched.add_modifier(Modifier.Bold) == patched)?
    assert(patched.add_modifier(Modifier.Italic) == patched)?
    let mid = Color.Rgb(0, 0, 0).blend(Color.Rgb(100, 200, 50), 0.5)
    assert_eq(mid, Color.Rgb(50, 100, 25))?
}
```

## Themes and scoped overrides

`Theme` is a `Copy` struct of semantic roles (`base`, `muted`, `accent`, `border`, `focused_border`, `selection`,
`inactive_selection`, `field`, `placeholder`, `cursor`, `disabled`, `success`, `warning`, `danger`, `border_type`).
Because it is `Copy`, any panel or subtree can customize a role without global mutable state:

- `Theme.beet()` — deep beetroot garnet accent, emerald leaf focus/success, warm parchment text
- `Theme.dark()` and `Theme.light()` — 16-color terminal palettes
- `Theme.nord()`, `Theme.solarized_dark()`, `Theme.catppuccin()` — curated truecolor themes
- `Theme.high_contrast()` — thick borders and bold focus indicators
- `Theme.monochrome()` — no color codes; uses bold, dim, underline, and reverse video

```carrot
use beet.{BorderType, Buffer, Color, ColorLevel, Rect, Theme}

test "themes adapt to color levels and allow scoped overrides" {
    let custom = Theme.beet().accented(Color.LightGreen).with_border_type(BorderType.Double)
    let mono = custom.limit(ColorLevel.Monochrome)
    let area = Rect.new(0, 0, 14, 3)
    let mut buf = Buffer.empty(area)
    mono.panel("Panel", focused: true).render(area, &mut buf)
    assert(buf.plain().contains("Panel"))?
}
```

## Automatic color-level degradation

`ColorLevel.detect()` inspects `NO_COLOR`, `COLORTERM`, and `TERM`. `run_app` calls `frame.buffer.limit_colors(level)`
automatically at the end of every frame so 24-bit themes map cleanly onto 256-color, 16-color, or monochrome terminals
without losing bold, underline, or reverse focus indicators.
