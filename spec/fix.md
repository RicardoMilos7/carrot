# Fixes and `carrot fix`

This is the behavior of the one edit model the compiler, the linter, the language server, and `carrot fix` share, and of
the command that applies it. The tests are `tests/driver` (the `suggest:` and `fixed-error:` directives),
`carrot_test_driver check_fix`, `carrot_test_driver check_lint`, and the language server's action tests.

## FX1 — A suggestion is a list of edits with an applicability

A diagnostic may carry suggestions. Each suggestion is a message, at least one edit, and an applicability:

| Applicability | Meaning | JSON name |
|---|---|---|
| `MachineApplicable` | The edit is the one thing that can be meant; a tool may apply it without asking. | `machine` |
| `MaybeIncorrect` | The edit is probably right but could change what the program does. Never applied automatically. | `maybe-incorrect` |
| `HasPlaceholders` | The edit holds text a person must fill in (`todo()`, a `...`). Never applied automatically. | `has-placeholders` |
| `Unspecified` | Advice only. | `manual` |

An edit is a span and the text that takes its place. A suggestion's edits never overlap, and a suggestion that spans two
files is not one fix. `Suggestion::is_machine_applicable` is the only question a tool asks.
(`crates/carrot_diag/src/lib.rs`, `crates/carrot_diag/src/edit.rs`.)

## FX2 — One applier, one diff

`carrot_diag::edit` holds the applier every tool uses: `apply_edits` for one suggestion, `apply_groups` for several
(all-or-none per group), `EditConflict` for two edits that overlap, `unified_diff` for what changed, and `inline_diff`
for the diff lines the human renderer shows under a suggestion.

## FX3 — `carrot fix <target>`

`carrot fix` fixes a package directory or a single file:

1. It runs the front end and the linter and collects every machine-applicable suggestion of the entry package. A
   suggestion whose edit is outside the entry package (the standard library, a dependency, a generated module) is not
   offered.
2. It applies the suggestions, one round after another, until a round changes nothing (FX4).
3. It formats every file it touched (FX8).
4. It prints `fixed <path>:<line>: [<code>] <message>` for each fix it applied, then a summary
   `fix: applied N fixes to M files`, and the diagnostics that remain. The exit status is 1 when an error remains and
   0 otherwise.

`carrot lint --fix` runs the same loop (FX3, FX4) with the linter's level flags.

## FX4 — Rounds

A fix can reveal another: a `mut` that makes a warning go away and shows a clone that is no longer needed. The loop runs
at most 8 rounds and stops when a round changes nothing.

## FX5 — Conflicting edits

Two fixes that touch the same text cannot both be applied. The first in source order is applied and the other is
skipped; after the last round, a skipped fix that its text still offers is reported as a warning naming the file and
line.

## FX6 — A round that makes things worse is undone

When a round's fixes would raise the number of errors, the round is undone, a warning says so, and the loop stops. The
result of `carrot fix` never has more errors than its input.

## FX7 — A dirty tree

`carrot fix` writes only when the version-control working tree under the target has no uncommitted change. Otherwise it
exits with status 2 and names the files; `--allow-dirty` writes anyway. Without `git`, or outside a repository, there is
nothing to protect a review with and the check passes.

## FX8 — The touched files are formatted

`carrot fix` formats every file it changed with `carrot fmt`. A file the formatter refuses keeps the fixed text.

## FX9 — `--dry-run`

With `--dry-run`, `carrot fix` prints the unified diff of every change, writes nothing, and exits 0 (or 1 when an error
remains).

## FX10 — `--migrate` was removed

Retired with editions (FX11). Carrot 0.12 is the last release whose `carrot fix` has `--migrate`.

## FX11 — There are no editions

Carrot has one language (issue #2114). A manifest needs no `edition`, and `carrot new` writes none. The rules are those
of the former edition 2027, so `edition = "2027"` is accepted and does nothing. Any other value is an error at its line
of the manifest that says editions were removed (`packages.md`, PKG51). For `"2024"` and `"2026"` it also says how to
move the package: run `carrot fix --migrate` with Carrot 0.12 once per edition (2024 to 2026, then 2026 to 2027), then
update the compiler.

A breaking change comes with a compiler release and is listed in its notes; `docs/releasing.md` has the policy. A form
that was removed is an ordinary error, with a machine-applicable suggestion when one edit writes the new form (FX13), so
`carrot fix` applies it. Tests: `carrot_test_driver check_fix`.

## FX12 — Conformance test directives

The test format (`tests/README.md`) has two directives for suggestions:

```text
//@ suggest: E0005 machine-applicable: make `n` mutable
//@ fixed-error: E0003
```

`//@ suggest:` names a code, an applicability, and the beginning of the suggestion's message that must be offered.
`//@ fixed-error:` names a code that must still be reported after every machine-applicable suggestion was applied. The
runner applies each suggestion to the case's file and checks that the result compiles, or that exactly the
`fixed-error` codes remain. `carrot_test_driver check_tests` checks the directives, and the registry in `tests/README.md` lists
which codes offer suggestions.

## FX13 — What the compiler suggests

The checker offers a suggestion only when it is the one edit that can be meant:

| Code | Situation | Suggestion | Applicability |
|---|---|---|---|
| `E0002` | A name in another module of the package is spelled right; nothing else is close | `use <module>.<name>` after the last `use` | machine |
| `E0002` | A name is not in scope and exactly one name in scope is a near miss | the near name | machine |
| `E0002` | Several names are close | `help:` line naming them | — |
| `E0003` | A written clone of a shared reference yields the reference, but its concrete owned `Clone` referent is expected | `(*value).clone()` | maybe-incorrect |
| `E0005` | A write to an immutable `let` or `for` binding | `mut ` before the binding's name | machine |
| `E0100` | A moved value is used again; the type is `Clone` and not `Copy` | `.clone()` at the move | maybe-incorrect |
| `E0001` | A `mut` before a parameter, a receiver, or an argument | `&mut` in its place, or nothing where the parameter takes the value | machine |
| `E0001` | `own` before a parameter's name or `self` | delete it | machine |
| `E0003` | An argument is not written as its parameter takes it (`reference-parameters.md`, BP3) | the `&` or `&mut` it is missing, or its removal | machine |
| `E0113` | `&mut` of an immutable binding | `mut ` before the binding's name | machine |

The linter's suggestions use the same model and the same table's mechanics (`spec/lint.md`).
