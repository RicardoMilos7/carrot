# Ownership-checked protocol transitions (typestate)

Issue #1915 explored whether Carrot needs a dedicated typestate or session-type language feature to enforce protocol
transitions on handles (such as file transactions, network handshakes, or builders). This document records the
decision and the idiomatic Carrot pattern.

## Decision

Carrot expresses ownership-checked protocol transitions using **ordinary generics, zero-sized state marker types, and
Carrot's native affine move semantics**—with **no new language feature**, no new keywords, and no full session-type
calculus.

## The typestate idiom

### 1. Zero-sized state markers

Define one empty struct per protocol state:

```carrot
struct Draft {}
struct Committed {}
struct Cancelled {}
```

State markers carry no runtime fields and add zero bytes to the handle's layout.

### 2. A non-`Copy` parameterized handle

Parameterize the handle by the state type `S` and hold `S` in a private field so every state is a distinct nominal
type:

```carrot
struct Writer<S> {
    priv buffer: String,
    priv state: S,
}
```

Crucially, `Writer<S>` does **not** derive `Copy` (either because it owns non-`Copy` data such as `String`, or
because it implements `Drop`). Because it is affine, any by-value call consumes the handle and invalidates the old
binding statically.

### 3. State-specific methods and consuming transitions

Implement methods on each concrete state specialization (`spec/impls.md`):

- **In-state operations** take `&self` or `&mut self` (for example, `Writer<Draft>.write(&mut self, chunk: str)`).
- **Protocol transitions** take `self` by value and return the handle in its next state:
  - `Writer<Draft>.commit(self): Result<Writer<Committed>, CommitError>` (or `Result<Writer<Committed>, (Writer<Draft>, CommitError)>` when a caller should be able to recover and keep writing).
  - `Writer<Draft>.cancel(self): Writer<Cancelled>`.
- **Post-transition operations** exist only on the target state (`Writer<Committed>.contents(&self)`,
  `Writer<Cancelled>.discarded_bytes(&self)`).

### 4. Static guarantees from existing rules

Carrot's existing type checker and local move checker (`spec/memory-rules.md`, MV1) enforce the protocol without
whole-program analysis or lifetime annotations:

| Protocol bug | Why it fails | Diagnostic |
| --- | --- | --- |
| Double commit (`w.commit()` twice) | First call moves `w`; second call uses a moved binding | `E0100` |
| Use after transition (`w.write(...)` after `w.commit()` or `w.cancel()`) | Transition moved `w` out of scope | `E0100` |
| Wrong-state operation (`committed.write(...)`) | Method is only implemented on `Writer<Draft>`, not `Writer<Committed>` | `E0002` |

### 5. Abandonment and `Drop`

Carrot's ownership system is **affine**, not linear: a caller may drop a `Writer<Draft>` without calling `commit` or
`cancel` (for instance, on an early `?` return). Implementing `Drop` on `Writer<S>` with an internal `armed: bool`
flag handles abandonment safely:

- `Writer<Draft>.open(...)` sets `armed = true`.
- `commit(self)` and `cancel(self)` set `armed = false` before extracting fields via `std.mem.take` and returning the
  next state.
- If a `Writer<Draft>` goes out of scope while still armed, `Drop.drop` automatically aborts/cleans up the uncommitted
  draft.

## Non-goals

- **No linear ("must-use without drop") types.** Destructors (`Drop`) remain the mechanism for safe cleanup on early
  returns and unwinding boundaries.
- **No multiparty or channel-level session types.** Cross-task message choreography belongs in library protocols over
  `std.channel.Channel` rather than a new type-system calculus.
- **No special typestate syntax.** Ordinary structs, specialized impl blocks, and value receivers already give exact
  errors (`E0100`, `E0002`) with zero runtime overhead.

## Verification

- `tests/s3_typestate/draft_committed_writer.ct` (`//@ run`): exercises `Draft -> write -> commit`,
  `Draft -> write -> cancel`, automatic `Drop` cancellation of an uncommitted draft, and rejecting an empty commit.
- `tests/s3_typestate/double_commit.ct` (`//@ compile-fail`, `E0100`).
- `tests/s3_typestate/use_after_transition.ct` (`//@ compile-fail`, `E0100`).
- `tests/s3_typestate/wrong_state_call.ct` (`//@ compile-fail`, `E0002`).
- User guide: `website/src/content/docs/guide/typestate.md`.
