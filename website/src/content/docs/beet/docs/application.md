---
title: Application loop and tasks
description: Structure state, updates, background TaskScope cancellation, Timers, and terminal configuration with App and run_app_with.
---

Beet's opt-in application layer keeps all state in your own struct. There is no hidden widget tree and no global
mutable state.

## Lifecycle

An `App` defines a `Message` type and up to four methods:

- `start(&mut self, sender: EventSender<Self.Message>)` — called once before the first draw. Bind a `TaskScope` or
  keep the sender for background workers.
- `update(&mut self, event: Event<Self.Message>): Flow` — handle input, resize, ticks, and task messages. Return
  `Flow.Draw`, `Flow.Wait`, or `Flow.Quit`.
- `view(&mut self, frame: &mut Frame)` — paint the entire screen for the current state.
- `shutdown(&mut self)` — called once on `Flow.Quit` or input error, right before the terminal session is restored.

Every queued event is delivered in order. Only redraw requests are coalesced: after at most 64 events, the loop gives the application a chance to paint before reading the next batch. A
resize always forces a draw.

## Background tasks and stale-result rejection

Use `TaskScope<M>` with `CancelToken` to tie background work to your application or component lifetime. `spawn_latest`
cancels any earlier in-flight task under the same key so slow lookups never overwrite newer queries:

```carrot
use std.time.Duration
use beet.{App, CancelToken, Event, EventSender, Flow, Frame, Harness, Style, TaskScope}

struct SearchApp {
    result: String,
    scope: TaskScope<String>,
}

SearchApp : App {
    type Message = String

    fn start(&mut self, sender: EventSender<String>) {
        self.scope.bind(sender)
        let _ = self.scope.spawn_latest("query", |token: CancelToken|: Option<String> {
            if token.is_cancelled() { Option.None } else { Option.Some(String.from("42 matches")) }
        })
    }

    fn update(&mut self, event: Event<String>): Flow {
        match event {
            Event.Message(text) => {
                self.result = text
                self.scope.join_all()
                Flow.Draw
            }
            _ => Flow.Wait,
        }
    }

    fn view(&mut self, frame: &mut Frame) {
        frame.buffer.set_string(0, 0, self.result.as_str(), Style.new())
    }

    fn shutdown(&mut self) {
        self.scope.shutdown()
    }
}

test "task scope delivers results cleanly" {
    let mut h = Harness.new(SearchApp { result: String.new(), scope: TaskScope<String>.unbound() }, 20, 2)
    assert(h.wait_message(Duration.from_secs(5)))?
    h.assert_contains("42 matches")?
}
```

Call `scope.reap_finished()` from your update loop to collect completed jobs without waiting for a still-running job. It returns how many were collected; `len()` counts the handles remaining, while `active_count()` counts uncancelled tokens. Use `shutdown()` when leaving the application.

## Deterministic timers

`Timers<M>` schedules one-shot (`after`) and recurring (`every`) messages driven purely by caller-supplied elapsed
time, so live apps and headless tests share identical timing behavior:

```carrot
use std.time.Duration
use beet.Timers

test "timers fire in chronological order" {
    let mut timers = Timers<str>.new()
    let id = timers.every(Duration.from_millis(50), "tick")
    let _ = timers.after(Duration.from_millis(75), "done")
    let fired = timers.advance(Duration.from_millis(120))
    assert_eq(fired.len(), 3)?
    assert_eq(fired[1], "done")?
    assert(timers.cancel(id))?
}
```

## Configuring `run_app_with`

Use `AppConfig` to select an inline viewport, tick interval, explicit `ColorLevel`, or toggle DEC mode 2026
synchronized output:

```carrot
use std.time.Duration
use beet.{AppConfig, ColorLevel, Viewport}

fn custom_config(): AppConfig {
    AppConfig
        .default()
        .viewport(Viewport.Inline(6))
        .tick(Option.Some(Duration.from_millis(100)))
        .color_level(Option.Some(ColorLevel.TrueColor))
        .synchronized_output(true)
}
```
