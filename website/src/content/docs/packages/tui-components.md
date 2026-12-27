---
title: Add controls, forms and documents
description: Handle input with ready-made tui components, validate forms, browse files, and run and test a complete application.
---

These components add input handling, editing, menus, forms, files and documents to the drawing widgets. They are
optional: each one is an ordinary widget plus a state value that your application owns, and none of them needs the
application loop at the end of this page.

## How a component works

Keep the state, give it the input, and draw it.

```carrot
use beet.{Buffer, Outcome, Rect, StatefulWidget, TextInput, TextState, key_script}

fn main() {
    let mut name = TextState.line()
    for input in key_script("\"Ada\" enter").unwrap().iter() {
        if name.handle(&input) == Outcome.Submitted {
            println("Hello {name.text()}")
        }
    }
    let area = Rect.new(0, 0, 12, 1)
    let mut buf = Buffer.empty(area)
    TextInput.new().prompt("> ").render_stateful(area, &mut buf, &mut name)
    println(buf.plain())
}
```

```text
Hello Ada
> Ada
```

`handle` returns an `Outcome`:

| Outcome | Meaning |
| --- | --- |
| `Ignored` | The component has no use for the input. Offer it to the next one. |
| `Handled` | Something moved or opened. Draw again. |
| `Changed` | The value changed. |
| `Submitted` | The user accepted the value. |
| `Cancelled` | The user left without a choice. |

Mouse input uses the areas of the last draw, so a component reacts to the mouse once it has been drawn.

## Keys, focus and mouse

- `KeyMap<A>` maps shortcuts such as `"ctrl+s"` to your actions. `action(&input)` looks one up, `set` rebinds and
  reports a conflict, and `hints()` feeds a `KeyHints` footer.
- `Focus<T>` moves between ids with Tab and Shift+Tab. `push_scope` keeps the focus inside a dialog and `pop_scope`
  returns it.
- `HitMap<T>` remembers where each id was drawn. `route(mouse)` finds the receiver, and a drag stays with the
  component where it began.

## Controls

| Component | State | Notes |
| --- | --- | --- |
| `Button`, `Toggle`, `RadioGroup`, `Slider` | Your own `bool`, `Option<usize>` or `f64` | `is_activation(&input, area)` detects Enter, Space and clicks. |
| `TextInput`, `TextArea` | `TextState` | Undo, selection, word motion, paste, mouse, wrapping, length limits, masked and read-only text. |
| `Select` | `SelectState` | One or several choices, with an optional fuzzy search. |
| `Suggestions` | itself | Completions for a text field. A late answer to an older request is dropped. |
| `Menu`, `MenuBar` | `MenuState`, `MenuBarState` | Submenus, separators, check marks and disabled entries. |
| `Dialog` | `DialogState` | A message with buttons. |
| `Toasts` | itself | Notifications that expire as you call `advance`. |
| `Tree` | `TreeState<I>` | Stable ids, lazy branches, and `filter_tree` for a search. |
| `VirtualList`, `VirtualTable` | `ListState`, `TableState` | Rows come from a function, so a million rows cost as much as a screenful. |
| `Divider`, `Spinner`, `KeyHints` | none | |

Draw dropdowns, menus, dialogs and toasts last, because the last widget is on top. `Select.render_popup`,
`Suggestions.render_popup` and `MenuBar.render_popup` draw the open part.

`ScrollState` and `scroll_view` show a part of larger content, and `SplitState` divides an area with a bar that the
user can drag.

## Forms

`Form<T>` holds labeled fields and their checks. It works without a screen, so you can test the rules alone.

```carrot
use beet.{Form, FormView, Buffer, Rect, StatefulWidget}

enum Field : Copy, Eq {
    Name,
    Terms,
}

fn main() {
    let mut form = Form<Field>
        .new()
        .text_field(Field.Name, "Name")
        .toggle_field(Field.Terms, "I agree")
        .required(Field.Name, "Enter a name")
        .required(Field.Terms, "Please agree")
    println("{form.submit()}")
    form.set_text(Field.Name, "Ada")
    form.set_on(Field.Terms, true)
    println("{form.submit()}")
    let area = Rect.new(0, 0, 20, 5)
    let mut buf = Buffer.empty(area)
    FormView<Field>.new("Create").render_stateful(area, &mut buf, &mut form)
    println(buf.plain())
}
```

```text
false
true
Name  Ada

      [x] I agree

      [ Create ]
```

- `rule(id, check)` attaches a function of the whole form, so a check can compare fields.
- An error shows after the user leaves the field or submits. `handle` returns `Submitted` only for a valid form.
- For a slow check, call `begin_check`, and give the ticket and the answer to `finish_check`. An answer about an old
  value is dropped, and the form waits for the check before it submits.
- `is_dirty`, `mark_saved` and `reset` compare with the first or last saved values.

## Files, documents and pictures

- `FileBrowser` lists a directory with history, a filter, sorting and hidden files, and `FileView` draws it.
  `FileBrowser.later` never touches the disk: read each `pending` directory with `list_directory` in a task and
  `supply` the result. A directory that cannot be read leaves the browser where it was.
- `MarkdownState` and `MarkdownView` show CommonMark with tables, task lists, footnotes and highlighted code. Raw HTML
  and control characters appear as text.
- `Code` and `CodeView` show source with line numbers. `Code.new(text, "rs")` knows Carrot, Rust, C, JavaScript, Go,
  Python, shell, JSON and TOML. `Code.with_tokens` takes tokens from your own parser.
- `Picture` and `PictureView` draw negotiated Kitty RGBA images or eight-color Sixel bitmaps in a live app, falling back
  to Unicode half blocks. Choose Braille, monochrome or an explicit protocol/cell size with `GraphicsSettings`.

## Themes and animation

A `Theme` has a style for each role. Pass one to a component with `theme`. `Theme.for_level(ColorLevel.detect())`
picks colors that the terminal can show, `accented` changes the accent, and `panel(title, focused)` makes a matching
block. `Buffer.limit_colors` converts a finished frame, including your own widgets.

`Animation` moves a number over a duration with an `Easing`. Nothing here reads a clock: pass the elapsed time from
your ticks, and tests can pass any time they like.

## An application loop

`run_app` opens the terminal, draws, waits for events, and restores the terminal. Implement `App`:

```carrot
use beet.{App, Event, Flow, Frame, Harness, Input, KeyCode, Line}

struct Counter {
    count: i32,
}

Counter : App {
    type Message = ()

    fn update(&mut self, event: Event<()>): Flow {
        match event {
            Event.Input(Input.Key(key)) => match key.code {
                KeyCode.Char('+') => {
                    self.count += 1
                    Flow.Draw
                }
                KeyCode.Escape => Flow.Quit,
                _ => Flow.Wait,
            }
            _ => Flow.Wait,
        }
    }

    fn view(&mut self, frame: &mut Frame) {
        let area = frame.area()
        frame.render_widget(Line.raw("Count {self.count}"), area)
    }
}

fn main() {
    // In a program: run_app(&mut Counter { count: 0 })?
    let mut harness = Harness.new(Counter { count: 0 }, 20, 1)
    harness.press("+ +")
    println(harness.screen())
}
```

```text
Count 2
```

- `start` receives an `EventSender`. Clone it into a task, and the task's messages arrive as `Event.Message`.
- Waiting events are applied together and drawn once. `Flow.Wait` skips the draw.
- `run_app(&mut app, tick: Option.Some(interval))` adds `Event.Tick`.

`Harness` runs the same application in memory. `press`, `paste`, `click`, `click_text`, `tick`, `message` and `resize`
drive it, `screen`, `find` and `buffer` inspect the last frame, and `app` is the application itself. Messages from
tasks wait for `wait_message`, so a test decides when a result arrives.

Use `Events` and `Terminal` directly when you need another loop, an inline viewport or your own backend. The
components do not depend on the loop.
