---
title: Focus, shortcuts, and mouse
description: Manage Tab focus scopes, configurable shortcut key maps, pointer hit-testing with drag capture, and command palettes.
---

Interactive components share a uniform event model: `handle(&input)` returns an `Outcome` (`Ignored`, `Handled`,
`Changed`, `Submitted`, or `Cancelled`). When a component returns `Ignored`, pass the input to the next handler.

## Focus scopes and restoration

`Focus<T>` tracks focus across any `Copy + Eq` component ID. Pushing a scope when opening a dialog restricts `Tab` /
`Shift+Tab` to that dialog; popping the scope restores the previous focus automatically:

```carrot
use beet.{Focus, Input, Key, KeyCode, Modifiers}

test "focus scopes restore previous component" {
    let mut focus = Focus.new(List<i32>.from([1, 2, 3]))
    let _ = focus.set(2)
    focus.push_scope(List<i32>.from([10, 11]))
    assert_eq(focus.current(), Option.Some(10))?
    let _ = focus.handle(&Input.Key(Key.new(KeyCode.Tab, Modifiers.none())))
    assert_eq(focus.current(), Option.Some(11))?
    assert(focus.pop_scope())?
    assert_eq(focus.current(), Option.Some(2))?
}
```

## Shortcuts and `KeyMap`

`KeyMap<A>` binds parsed chord strings (`"ctrl+s"`, `"shift+tab"`, `"alt+enter"`, `"f5"`, `"?"`) to `Copy` actions
and exports `(shortcut, help)` pairs for `KeyHints`:

```carrot
use beet.{Input, Key, KeyCode, KeyMap, Modifiers}

enum Cmd : Copy, Eq, Debug {
    Save,
    Quit,
}

test "key map resolves chords and builds hints" {
    let map = KeyMap<Cmd>.new().bind("ctrl+s", Cmd.Save, "Save").bind("q", Cmd.Quit, "Quit")
    let hit = map.action(&Input.Key(Key.new(KeyCode.Char('s'), Modifiers.control())))
    assert_eq(hit, Option.Some(Cmd.Save))?
    assert_eq(map.hints().len(), 2)?
}
```

## Pointer hit testing with `HitMap`

Record painted widget bounds in a `HitMap<T>` during `view`. Regions added last win overlap checks. Pressing a mouse
button captures drags and the release to the pressed component even when the pointer leaves its rectangle.

## Fuzzy `CommandPalette`

`CommandPalette` + `CommandPaletteState<A>` gives any app a centered `Ctrl+P`-style launcher with fuzzy ranking,
categories, shortcut hints, mouse selection, and recent-command memory:

```carrot
use beet.{CommandEntry, CommandPaletteState, Input, Key, KeyCode, Outcome}

test "command palette fuzzy matches and submits" {
    let entries = List.from([
        CommandEntry.new("Open file", 1, category: "File", shortcut: "Ctrl+O"),
        CommandEntry.new("Switch theme", 2, category: "View", shortcut: "Ctrl+T"),
    ])
    let mut palette = CommandPaletteState.new(entries)
    palette.open()
    let _ = palette.handle(&Input.Key(Key.new(KeyCode.Char('t'))))
    let (outcome, chosen) = palette.handle(&Input.Key(Key.new(KeyCode.Enter)))
    assert_eq(outcome, Outcome.Submitted)?
    assert_eq(chosen, Option.Some(2))?
}
```
