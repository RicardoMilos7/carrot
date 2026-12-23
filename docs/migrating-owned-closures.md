# Migrating stored callbacks (unreleased)

An unannotated closure now takes ownership at its declaration if any use in the same function needs an owned callback.
For example, `let f = || s.len(); task.spawn(f)` moves the owned string `s` into `f`; the borrow-only local case is
unchanged. A `Copy` value that the callback only reads still copies. **One breaking change:** if an owning callback
writes a `Copy` capture, its original binding is moved too. This avoids silently losing an update. Reinitialize the
binding, bind a fresh per-worker value, or use one of the [language guide's four sharing patterns](https://ricardomilos7.github.io/carrot/guide/closures-and-iterators/#sharing-a-change-with-the-caller).

A stored callback's type can now require `+ Send` and (for `Fn`) `+ Sync`. An unmarked written type still erases
these proofs. Markers do not add fields, allocations, dynamic checks or wrappers. Turnip shared hook constructors now
require the corresponding markers instead of asserting them internally; reject non-shareable captures at registration.

Template functions registered on an `Environment` also require shareable captures. Turnip renders these functions concurrently from one compiled environment, so custom functions meet the same contract as view-sharing hooks.
