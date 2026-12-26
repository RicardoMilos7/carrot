---
title: Protocol transitions with typestate
description: Encode state machines in handle types using generics, consuming methods, and Drop cleanup.
---

Some handles follow a strict protocol: a staged writer must be written to while it is a draft, committed or cancelled
at most once, and never written to after it is finalized. In Carrot, you can enforce these transitions at compile time
using ordinary generics and move semantics—no special language feature is required.

The pattern has four parts:

1. **Zero-sized marker structs** for each state (`Draft`, `Committed`, `Cancelled`).
2. **A non-`Copy` handle struct** parameterized by its state (`Writer<S>`).
3. **Specialized method blocks** (`Writer<Draft>`, `Writer<Committed>`, `Writer<Cancelled>`) where state transitions
   take `self` by value.
4. **A `Drop` implementation** that automatically aborts an uncommitted draft if the caller returns early.

## A draft-to-committed writer

Give each state an empty struct and store `state: S` inside `Writer<S>`. Methods that stay in the same state borrow
`&self` or `&mut self`; methods that change state take `self` by value and return the handle in its new state:

```carrot
struct Draft {}
struct Committed {}
struct Cancelled {}

struct Writer<S> {
    buffer: String,
    state: S,
}

Writer<Draft> {
    fn new(): Writer<Draft> {
        Writer<Draft> { buffer: String.new(), state: Draft {} }
    }

    fn write(&mut self, chunk: str) {
        self.buffer.push_str(chunk)
    }

    fn commit(self): Writer<Committed> {
        Writer<Committed> { buffer: self.buffer, state: Committed {} }
    }

    fn cancel(self): Writer<Cancelled> {
        Writer<Cancelled> { buffer: self.buffer, state: Cancelled {} }
    }
}

Writer<Committed> {
    fn contents(&self): str {
        self.buffer.as_str()
    }
}

Writer<Cancelled> {
    fn discarded_bytes(&self): usize {
        self.buffer.len()
    }
}

fn main() {
    let mut doc = Writer<Draft>.new()
    doc.write("hello ")
    doc.write("world")
    let committed = doc.commit()
    println("committed: {committed.contents()}")

    let mut scratch = Writer<Draft>.new()
    scratch.write("discard me")
    let cancelled = scratch.cancel()
    println("discarded: {cancelled.discarded_bytes()} bytes")
}
```

Because `Draft`, `Committed`, and `Cancelled` have no fields, carrying `state: S` adds no runtime tag or memory
overhead—the state exists only in the type checker.

## What the compiler rejects

### Double commit (`E0100`)

Because `Writer<Draft>` is not `Copy` and `commit(self)` takes ownership by value, calling `commit` a second time is a
use-after-move error:

```carrot fragment
fn main() {
    let mut w = Writer<Draft>.new()
    w.write("payload")
    let _first = w.commit()
    let _second = w.commit()
}
```

```text
error[E0100]: use of moved value `w`
```

### Use after transition (`E0100`)

Writing to the old `Draft` binding after `commit()` or `cancel()` fails with the same move error:

```carrot fragment
fn main() {
    let mut w = Writer<Draft>.new()
    let _done = w.commit()
    w.write("too late")
}
```

```text
error[E0100]: use of moved value `w`
```

### Calling a method from the wrong state (`E0002`)

Because `write` is implemented only on `Writer<Draft>`, calling it on `Writer<Committed>` fails at type-check time:

```carrot fragment
fn main() {
    let mut w = Writer<Draft>.new()
    w.write("final")
    let mut committed = w.commit()
    committed.write("forbidden")
}
```

```text
error[E0002]: no method `write` on type `Writer<Committed>`
  = help: available methods: `contents`
```

## Cleaning up abandoned drafts with `Drop`

Carrot values are affine, not linear: a function can return early (for example via `?`) and drop a `Writer<Draft>`
without ever calling `commit` or `cancel`. To clean up automatically in that case, pair the typestate handle with an
`armed: bool` guard in `Drop`:

- `open` arms the draft (`armed: true`).
- `commit` and `cancel` disarm the draft (`armed: false`) and transfer the buffer using `std.mem.take`.
- If a `Writer<Draft>` leaves scope while still armed, `Drop` runs cleanup automatically.

```carrot
use std.mem

struct Draft {}
struct Committed {}

struct StagedWrite<S> {
    label: String,
    buffer: String,
    armed: bool,
    state: S,
}

StagedWrite<S> : Drop {
    fn drop(&mut self) {
        if self.armed {
            println("aborted uncommitted draft: {self.label}")
        }
    }
}

StagedWrite<Draft> {
    fn open(label: str): StagedWrite<Draft> {
        StagedWrite<Draft> {
            label: label.to_string(),
            buffer: String.new(),
            armed: true,
            state: Draft {},
        }
    }

    fn write(&mut self, chunk: str) {
        self.buffer.push_str(chunk)
    }

    fn commit(self): StagedWrite<Committed> {
        let mut s = self
        s.armed = false
        let label = mem.take(&mut s.label)
        let buffer = mem.take(&mut s.buffer)
        println("committed {label}: {buffer}")
        StagedWrite<Committed> {
            label: label,
            buffer: buffer,
            armed: false,
            state: Committed {},
        }
    }
}

fn main() {
    let mut saved = StagedWrite<Draft>.open("config")
    saved.write("port=8080")
    let _done = saved.commit()

    {
        let mut abandoned = StagedWrite<Draft>.open("temp")
        abandoned.write("partial")
    }
}
```

## Returning the draft on recoverable error

When a transition can fail and the caller should be allowed to fix the draft and try again, return the original
`Writer<Draft>` inside the `Result.Err` payload (for example `Result<Writer<Committed>, (Writer<Draft>, CommitError)>`).
That keeps the handle affine while letting the caller recover without losing staged data.
