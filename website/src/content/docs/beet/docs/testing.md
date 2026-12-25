---
title: Headless testing
description: Replay full applications in memory with Harness, simulated clocks, frame diffs, and focus/hit-map diagnostics.
---

Beet applications run identically in memory without opening a TTY. Use `Harness` for full `App` journeys and
`TestBackend` when testing low-level immediate-mode rendering or scrollback.

## Replay an application with `Harness`

`Harness` drives `App` with scripted keyboard sequences (`press`), text pastes (`paste`), pointer actions (`click`,
`click_text`, `drag`, `scroll`), resizes (`resize`), simulated time (`advance`), and controlled background task
delivery (`wait_message`, `drain_messages`):

```carrot
use std.time.Duration
use beet.{App, Event, Flow, Frame, Harness, KeyCode, Style}

struct ClockApp {
    ticks: usize,
}

ClockApp : App {
    type Message = ()

    fn update(&mut self, event: Event<()>): Flow {
        match event {
            Event.Tick => {
                self.ticks += 1
                Flow.Draw
            }
            Event.Input(input) => match input.key() {
                Option.Some(k) if k.code == KeyCode.Escape => Flow.Quit,
                _ => Flow.Wait,
            }
            _ => Flow.Wait,
        }
    }

    fn view(&mut self, frame: &mut Frame) {
        frame.buffer.set_string(0, 0, format("ticks={}", self.ticks), Style.new())
    }
}

test "simulated time and assertions" {
    let mut h = Harness.new(ClockApp { ticks: 0 }, 16, 2).with_tick_interval(Duration.from_millis(50))
    h.assert_screen("ticks=0")?
    h.advance(Duration.from_millis(125))
    h.assert_screen("ticks=2")?
    assert(h.frame_diff().contains("ticks=2"))?
    h.press("esc")
    assert(!h.is_running())?
}
```

## Developer diagnostics on failure

- `assert_screen(expected)` reports the first differing row, expected vs actual text, viewport dimensions, frame count,
  simulated clock time, recent event log, and the full screen.
- `assert_contains(text)` and `assert_not_contains(text)` check substrings without coupling tests to full-screen layout.
- `frame_diff()` prints row-by-row differences between the previous frame and the current frame.
- `diagnostic_with(&focus, &hits)` appends the active focus scope depth, focus order, pointer capture owner, and every
  hit-tested widget's bounding `Rect`.

## Low-level assertions with `TestBackend`

Use `TestBackend` with `Terminal.draw_with` to inspect raw styled cells, ANSI deltas, hardware cursor coordinates, and
bounded scrollback history:

```carrot
use beet.{Frame, Line, Terminal, TestBackend}

test "assert exact buffer output" {
    let mut backend = TestBackend.new(12, 2)
    let mut term = Terminal.new(12, 2)
    term.draw_with(&mut backend, |frame: &mut Frame| {
        let area = frame.area()
        frame.render_widget(Line.raw("hello"), area)
    }).unwrap()
    assert(backend.buffer().plain().starts_with("hello"))?
}
```
