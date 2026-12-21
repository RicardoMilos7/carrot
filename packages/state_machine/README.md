# State machines

Use enums for states and events, and apply them to a `Machine` with a
transition table or a match function. An event with no rule returns
`TransitionError.Undefined` and keeps the previous state. Duplicate table
rules are rejected on construction rather than silently shadowed.

```carrot
use state_machine.Machine

enum State : Copy, Clone, Eq, Debug { Stopped, Running }
enum Event : Copy, Clone { Start, Stop }

fn transition(state: State, event: Event): Option<State> {
    match event {
        Event.Start => if state == State.Stopped { Option.Some(State.Running) } else { Option.None },
        Event.Stop => if state == State.Running { Option.Some(State.Stopped) } else { Option.None },
    }
}

fn main(): Result<()> {
    let mut machine = Machine.new(State.Stopped)
    assert_eq(machine.handle(Event.Start, transition)?, State.Running)?
    Result.Ok(())
}
```

A match function can express guards and the compiler checks exhaustiveness.
Table rules are unconditional in this version. Optional exit and entry
callbacks run in that order on a real state change. Self-transitions are
accepted without calling either hook. `Table.dot()` renders rules in their
declared order, with quoted labels.

Run `carrot test packages/state_machine` from the repository root.
