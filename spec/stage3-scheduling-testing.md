# Stage 3 scheduling and test support

## Scheduling and state transitions

- **CR1.** Cron accepts five fields or six with seconds first. A field uses
  lists, ranges and steps; names for month and weekday ignore ASCII case.
  Sunday is 0 or 7. A literal wildcard in one day field leaves the other
  field in control. Otherwise day-of-month and weekday combine with OR.
- **CR2.** Search compares Unix seconds strictly after the input. Civil time
  uses the supplied zone. A missing local time is skipped and a repeated
  local time yields every matching UTC instant. Search walks constant-offset UTC
  spans (including TZif changes shorter than ordinary sampling intervals) and
  considers only the civil times represented by each span. Month masks skip
  disallowed months. Each search covers at most 3,662 days and ends no later
  than 9999-12-31T23:59:59Z; collecting results is bounded to 4,096 per call.
- **CR4.** `TimeZone.offset_span(start, end)` returns a seconds-east-of-UTC offset
  and the exclusive end of a nonempty prefix of `[start, end)` on which the
  offset is constant. Empty or reversed ranges return none. Explicit TZif
  transitions are located by binary search; POSIX rules also allow a span to
  end at a standard-time civil-year boundary. Advancing to the returned end
  visits every represented civil time without polling sample timestamps.
- **CR3.** A scheduled job is clock-driven; polling early is inert, and a
  late poll coalesces missed times into a single due deadline. Spawning
  returns a join handle; the caller owns the clock, waits and tasks.
- **FSM1.** A typed table rejects duplicate state/event pairs at construction.
  An unmatched event is a runtime error that preserves state. A match-based
  transition is exhaustive by the ordinary language rules and can implement
  guards. Table edges are unconditional.
- **FSM2.** Entry/exit effects are optional; leave runs before enter, only
  when the state changes. DOT output preserves rule order and quotes labels.

## Test fixtures

- **TS1.** Model checks feed the same generated command to two separately
  owned states. A mismatch returns its replay seed, prefix and both
  outputs; requests exceeding 4096 steps are rejected. Trace replay uses the
  provided commands, not a generator. Reduction tries removing chunks from a
  known failing trace and keeps a candidate only if its first mismatch has
  the same expected and observed values. Each attempt starts from cloned
  application states. An exhausted budget returns the best equivalent trace
  seen so far, not a claim of minimality.
- **TS2.** Structured JSON snapshot preparation rejects invalid or duplicate
  fields and bounds depth and node count. It replaces the full value at
  matching keys recursively, preserving number tokens and source key order.
  YAML snapshot preparation serializes a caller-chosen stable projection,
  or emits JSON-compatible YAML flow syntax with the same key redaction.
  The existing snapshot runner owns review, diffs and failure policy.

Run `carrot test packages/cron`, `carrot test packages/state_machine`, and
`carrot test packages/test_support` for timestamp, scheduler, deterministic
DOT and structured fixtures. `tests/s3_state_machine/exhaustive_events.ct`
witnesses E0006 for a missing event variant.
