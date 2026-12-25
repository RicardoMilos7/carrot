---
title: Beet terminal UI framework
description: Immediate-mode terminal rendering, layout, widgets, interactive components, images, motion, and headless testing with the beet package.
---

The official `beet` package is Carrot's immediate-mode terminal UI library and opt-in application framework. Load it
with `use beet`; there is nothing to add to `carrot.toml` for single-file scripts, or run `carrot add beet` in a
package.

```carrot
use beet.{Constraint, Frame, Layout, Line, Paragraph, Terminal, Theme}

fn main() {
    let theme = Theme.beet()
    let mut term = Terminal.new(28, 4)
    let _ = term.draw(|frame: &mut Frame| {
        let rows = Layout.vertical([Constraint.Fill(1), Constraint.Length(1)]).split(frame.area())
        frame.render_widget(Paragraph.new("Ready").block(theme.panel("Beet", focused: true)), rows[0])
        frame.render_widget(Line.raw("q to quit"), rows[1])
    })
    println(term.current_buffer().plain())
}
```

Beet has its own [overview](/beet/) and [documentation](/beet/docs/). The exact signatures are in the
[API reference](/api/).

## When to use it

Use `beet` for interactive full-screen or inline terminal interfaces, dashboards, editors, file browsers, and charts.
Use [`console`](/packages/application-tooling/) alone when you only need colored CLI output, prompts, or a simple
progress bar.
