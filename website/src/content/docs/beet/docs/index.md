---
title: Install and first app
description: Draw your first terminal screen with Beet and choose between immediate mode and the application loop.
---

`beet` is an official package that ships with Carrot. Import it directly with `use beet`—no external registry fetch
and no extra C UI dependencies.

## Add it to a project

In an existing Carrot package (`carrot.toml`), register the official dependency:

```sh
carrot add beet
```

For single-file scripts, `use beet` resolves automatically without a manifest.

## Draw your first screen

Start with a headless `Terminal` so the example runs anywhere—in a terminal, a pipe, or a test:

```carrot
use beet.{Block, Constraint, Frame, Layout, Line, Paragraph, Terminal, Theme}

fn main() {
    let theme = Theme.beet()
    let mut term = Terminal.new(32, 5)
    let _ = term.draw(|frame: &mut Frame| {
        let rows = Layout.vertical([Constraint.Fill(1), Constraint.Length(1)]).split(frame.area())
        let body = Paragraph.new("Hello from Beet!").block(theme.panel("Welcome", focused: true))
        frame.render_widget(body, rows[0])
        frame.render_widget(Line.raw("q to quit"), rows[1])
    })
    println(term.current_buffer().plain())
}
```

Every draw starts from a blank back buffer. Beet diffs the new buffer against the previous frame and emits only the
cells that changed.

## Run interactively

When you want an event loop, keyboard shortcuts, resize handling, color-level detection, synchronized output, and
automatic terminal restoration, implement [`App`](/beet/docs/application/) and call `run_app`:

```carrot
use beet.{App, Event, Flow, Frame, KeyCode, Line, Paragraph, Theme, run_app}

struct Counter {
    count: i32,
}

Counter : App {
    type Message = ()

    fn update(&mut self, event: Event<()>): Flow {
        match event {
            Event.Input(input) => match input.key() {
                Option.Some(key) if key.code == KeyCode.Char('+') => {
                    self.count += 1
                    Flow.Draw
                }
                Option.Some(key) if key.code == KeyCode.Char('q') => Flow.Quit,
                _ => Flow.Wait,
            }
            _ => Flow.Wait,
        }
    }

    fn view(&mut self, frame: &mut Frame) {
        let area = frame.area()
        let text = format("Count: {}  (+ add, q quit)", self.count)
        frame.render_widget(Paragraph.new(text).block(Theme.beet().panel("Counter", focused: true)), area)
    }
}

fn main() {
    let mut app = Counter { count: 0 }
    let _ = run_app(&mut app)
}
```

## Choosing between immediate mode and `App`

- **Immediate mode (`Session`, `Events`, `Terminal`)**: Choose this when you want full control over your own event
  loop, inline status bars above scrolling CLI output (`Session.open_inline` + `Terminal.insert_before`), or custom
  transports (`Backend`).
- **Application loop (`App`, `run_app`, `Harness`)**: Choose this for interactive multi-pane applications that benefit
  from event coalescing, `TaskScope` background work, `Timers`, `Theme`, and deterministic headless replay in tests.

Both layers live in `beet` and share the same `Frame`, `Buffer`, `Layout`, and `Widget` types—nothing in the core
depends on `App`.
