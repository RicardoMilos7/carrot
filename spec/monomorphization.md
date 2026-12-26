# Monomorphization budget and causal diagnostics (issue #1916)

This document records the settled design decision for bounding generic monomorphization and diagnosing runaway
type-expanding recursion in Carrot without penalizing wide legitimate specialization sets.

## Decision

Carrot enforces a **three-tier monomorphization budget** rather than a single flat per-item cap:

1. **Type-nesting depth limit (`MAX_TYPE_DEPTH = 128`).** Any generic type, function, or method instantiation whose
   type-argument nesting depth exceeds 128 immediately reports `E0181` at the offending call site, field, or user
   declaration, listing the growing type chain.
2. **Per-item expanding specialization budget (`MAX_EXPANDING_INSTANCES_PER_ITEM = 64` once a template reaches depth
   `>= 16` across `>= 12` distinct nesting depths).** Branching or mutually recursive type-expanding generics
   (for example, `grow<A<T>>` and `grow<B<T>>`) grow exponentially in instance count long before reaching depth 128.
   Because a legitimate wide specialization set (e.g., `id<T>` or `List<T>` instantiated across hundreds of distinct
   concrete types) remains at a small number of shallow nesting depths, gating the per-item cap on sustained depth
   growth stops expanding recursion early with `E0181` while leaving wide finite specialization sets unrestricted.
3. **Whole-compilation backstop (`MAX_ITEMS = 200_000`).** Catches pathological shallow exponential fanout where
   depth stays below the expanding threshold, reporting `E0181` with a note naming the top contributing generic
   templates and their instance counts.

## Causal diagnostics

When Tier 1 or Tier 2 trips, the compiler reports `E0181` at a stable user-code location (preferring the responsible
call site or user-declared type in the chain rather than a standard-library wrapper or line `1:1`), labels the
responsible generic declaration, attaches spanned notes for the chain's start and participating user-declared generic
types, and prints the causal instantiation chain (`T -> W<T> -> ...`).

## Verification

- `tests/m07_generics/expanding_monomorph_budget.ct` (`//@ compile-fail`, `E0181` on a branching type-growing generic chain)
- `tests/m07_generics/wide_specialization_set.ct` (`//@ run`, wide finite specialization set at bounded depth succeeds)
- `tests/m07_generics/recursion_limit.ct`, `recursion_limit_type.ct`, `recursion_limit_shared.ct`
- `tests/check/err_instance_limit.ct`
