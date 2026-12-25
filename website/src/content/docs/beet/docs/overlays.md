---
title: Menus, dialogs, and palette
description: Menu bars, nested menus, searchable dropdowns, autocomplete suggestions, modal dialogs, and toast notifications.
---

Overlays draw last in `view` after clearing their target rectangle so background borders and glyphs do not bleed
through.

## Built-in overlay components

- **`MenuBar` and `Menu`**: top-level menu bars, nested submenus, disabled entries, keyboard navigation, and outside
  clicks.
- **`Select` and `Suggestions`**: single-select dropdowns and fuzzy-ranked autocomplete (`fuzzy_score`, `fuzzy_rank`)
  with ticketed asynchronous suggestions.
- **`Dialog` and `DialogState`**: centered confirmation and alert modals with keyboard/mouse action buttons and
  `Escape` dismissal.
- **`Toasts`**: timed notification stack with `Info`, `Success`, `Warning`, and `Error` levels (`ToastLevel`).
- **`CommandPalette`**: fuzzy-searchable action launcher with shortcut labels and recent-command history.

```carrot
use std.time.Duration
use beet.{Buffer, Dialog, DialogState, Rect, Text, Theme, ToastLevel, Toasts}

test "dialog and toasts render cleanly" {
    let theme = Theme.beet()
    let mut dialog = DialogState.new()
    let mut buf = Buffer.empty(Rect.new(0, 0, 32, 8))
    Dialog
        .new("Confirm", Text.raw("Delete item?"), List.from(["Cancel", "Delete"]))
        .theme(theme)
        .render_stateful(Rect.new(0, 0, 32, 8), &mut buf, &mut dialog)
    assert(buf.plain().contains("Delete item?"))?

    let mut toasts = Toasts.new()
    toasts.push("Saved changes", ToastLevel.Success, Duration.from_secs(3))
    assert(!toasts.is_empty())?
}
```
