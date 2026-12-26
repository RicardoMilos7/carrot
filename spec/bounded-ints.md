# Bounded integers for API boundaries

Issue #1917 explored whether Carrot should add compiler-level range-refined integer types or ship a library pattern
built on existing language features. This document records the decision and the contract of the official `bounded`
package.

## Decision

Carrot represents range-constrained integers as **nominal smart-constructor newtypes parameterized by const-generic
bounds** in the official `bounded` package (`packages/bounded/`), rather than adding compiler-tracked refinement types
or arithmetic interval propagation to the language.

## Rationale

1. **Zero ABI and runtime overhead.** Each bounded type wraps a single private integer field:
   `BoundedI32<MIN, MAX>` has the exact size and alignment of `i32`, `BoundedU32<MIN, MAX>` matches `u32`,
   `BoundedI64<MIN, MAX>` matches `i64`, and `BoundedUsize<MIN, MAX>` and `ChannelIndex<N>` match `usize`. All derive
   `Copy, Clone, Eq, Ord, Hash, Debug` and implement `Display`.
2. **Validation once at the boundary.** Public APIs accept `Percentage` (`BoundedI32<0, 100>`), `Port`
   (`BoundedU32<1, 65535>`), `ChannelIndex<N>`, or any `Bounded*<MIN, MAX>` directly. Callers prove the invariant once
   when constructing the value; callees never repeat range checks or accept invalid sentinel values.
3. **Both compile-time and runtime validation with existing compiler machinery.**
   - Compile-time known values in `const` items use `T.checked_const(v)`. Out-of-range constants fail during constant
     evaluation with `E0222` (`spec/const-eval.md`, CE7).
   - Compile-time literals in ordinary expressions use the const-generic `where`-predicated constructors
     (`percentage<V>()`, `channel_index<N, V>()`, `bounded_i32<MIN, MAX, V>()`, etc.) or `T.exact<V>()`. Out-of-range
     values fail at compile time with `E0253` (`spec/const-generics.md`, CG11) or `E0226` (`spec/const-eval.md`, CE13).
   - Dynamic runtime values use `T.try_new(v): Result<Self, RangeError>` (returning `RangeError { value, min, max }`
     with a `Display` and `Error` implementation) or `T.clamp(v)` when saturating semantics are desired.
4. **Local checking stays local.** No SMT solver, no cross-function flow sensitivity, no new syntax, and no compiler ABI
   changes are needed.

## Surface (`packages/bounded`)

| Type | Underlying | Meaning |
| --- | --- | --- |
| `BoundedI32<const MIN: i32, const MAX: i32>` | `i32` | Inclusive `[MIN, MAX]` |
| `BoundedU32<const MIN: u32, const MAX: u32>` | `u32` | Inclusive `[MIN, MAX]` |
| `BoundedI64<const MIN: i64, const MAX: i64>` | `i64` | Inclusive `[MIN, MAX]` |
| `BoundedUsize<const MIN: usize, const MAX: usize>` | `usize` | Inclusive `[MIN, MAX]` |
| `Percentage` | `BoundedI32<0, 100>` | Integer percentage in `[0, 100]` |
| `Port` | `BoundedU32<1, 65535>` | Non-zero TCP/UDP port |
| `ChannelIndex<const N: usize>` | `usize` | Zero-based channel index in `0..N` |
| `RangeError` | `{ value: i128, min: i128, max: i128 }` | Typed runtime rejection error (`Display`, `Error`) |

Every bounded type exposes `try_new`, `checked_const`, `exact<const V>()`, `clamp`, `get(&self)`, `min()`, and `max()`
(plus `count()` on `ChannelIndex<N>`). Free constructors `bounded_i32`, `bounded_u32`, `bounded_i64`, `bounded_usize`,
`percentage`, and `channel_index` enforce bounds with `where` predicates (`CG11`) so invalid calls report `E0253` at
the call site.

## Non-goals

- **No cross-function refinement proofs.** The compiler does not infer that `if x <= 100 { ... }` narrows `x: i32` to
  `Percentage`; construct via `try_new` or `clamp`.
- **No arithmetic bound propagation.** Adding two `BoundedI32<0, 50>` values does not produce `BoundedI32<0, 100>`.
  Unwrap with `.get()`, compute in ordinary integer arithmetic, and re-wrap at the boundary.
- **No compiler niche optimization or ABI changes.** `Option<BoundedU32<1, 65535>>` uses Carrot's standard `Option`
  layout.
- **No implicit coercions.** `BoundedI32<0, 50>` does not implicitly widen to `BoundedI32<0, 100>`; conversion is
  explicit through `.get()` and a boundary constructor.

## Verification

- Package tests and doc examples: `carrot test packages/bounded` (debug and `--release`).
- Conformance tests: `tests/s3_bounded/percentage_boundary.ct` (`//@ run`) and `tests/s3_bounded/out_of_range_const.ct`
  (`//@ compile-fail`, checking `E0222` and `E0253`).
