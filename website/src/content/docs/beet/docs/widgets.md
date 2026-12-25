---
title: Core widgets
description: Build panels, paragraphs, lists, tables, tabs, scrollbars, status bars, badges, and key-value inspectors.
---

Widgets implement `Widget` (consuming `self`), `WidgetRef` (borrowing `&self`), or their stateful counterparts
`StatefulWidget<S>` and `StatefulWidgetRef<S>`.

## Panels, paragraphs, tabs, and scrollbars

- `Block` draws borders (`Plain`, `Rounded`, `Double`, `Thick`, or custom `BorderSet`), padding, and positioned titles.
- `Paragraph` renders rich `Text` with horizontal alignment, wrapping (`Wrap { trim: true }`), and vertical scrolling.
- `ListView` and `Table` measure multiline entries and synchronize scrolling with `ListState`, `TableState`, and
  `Scrollbar`.
- `Tabs` draws selectable navigation headers with custom dividers.
- `Shadow` dims cells behind popups and modals.

## Status bars, badges, and key-value inspectors

Beet ships ready-made chrome widgets that compose directly with `Theme`:

```carrot
use beet.{Badge, Buffer, KeyValueList, Line, Rect, StatusBar, Theme}

test "status bar, badge, and inspector" {
    let theme = Theme.beet()
    let mut bar_buf = Buffer.empty(Rect.new(0, 0, 28, 1))
    StatusBar
        .new()
        .style(theme.inactive_selection)
        .left(Line.raw(" BEET"))
        .center(Line.raw("main.ct"))
        .right(Line.raw("UTF-8 "))
        .render(Rect.new(0, 0, 28, 1), &mut bar_buf)
    assert(bar_buf.plain().contains("main.ct"))?

    let mut badge_buf = Buffer.empty(Rect.new(0, 0, 8, 1))
    Badge.success("READY", &theme).render(Rect.new(0, 0, 8, 1), &mut badge_buf)
    assert(badge_buf.plain().contains("READY"))?

    let mut kv_buf = Buffer.empty(Rect.new(0, 0, 22, 2))
    let pairs = List.from([(String.from("Mode"), String.from("Release")), (String.from("Target"), String.from("Native"))])
    KeyValueList.new(pairs).theme(theme).render(Rect.new(0, 0, 22, 2), &mut kv_buf)
    assert(kv_buf.plain().contains("Release"))?
}
```

## Custom widgets

Implement `Widget` (or `WidgetRef`) on your own struct to paint straight into a `Buffer`:

```carrot
use beet.{Buffer, Rect, Style, Widget}

struct Rule {
    ch: char,
}

Rule : Widget {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return
        }
        for x in area.x..area.right() {
            buf.set_char(x, area.y, self.ch, Style.new())
        }
    }
}
```
