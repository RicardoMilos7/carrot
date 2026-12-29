# `carrot lint`

The built-in linter (stage 3; issues #230, #231, #232, #233, #464, #465, #466, and #661). It reports code that compiles
and is probably not what was meant, and it can fix some of it. This file is the exact behavior, with a rule ID for each
point and the tests that cover it. The user-facing reference, one entry per lint with a checked example, is
[`docs/lints.md`](../docs/lints.md).

The lints and the machinery around them live in the `carrot_lint` crate. It reads what the compiler already built: the
syntax tree for the lints about how code is written, the typed tree for the lints about what it means. It does not
change either, and it is not part of `carrot build` or `carrot test`: a build never prints a lint.

Every behavior below is covered by `carrot_test_driver check_lint`, which runs the fixtures under `tests/lint/` and the examples
in `docs/lints.md`. A fixture is a `.ct` file (or a package directory) whose `//~ L0000` markers name the exact
diagnostics, by line, that the linter must report; a fixture with no markers proves that nothing is reported. The
`//% args:`, `//% exit:`, and `//% stderr:` header lines (or an `expect.txt` next to a package's `carrot.toml`) set the
command line, the exit status, and the text the output must contain. The Rust unit tests of the crate (`registry.rs`,
`suppress.rs`, `naming.rs`, `fix.rs`) cover the pieces that are easier to check in isolation.

## The command

```
carrot lint <file.ct | package directory> [-A <lint>]... [-W <lint>]... [-D <lint>]... [--deny-warnings]
            [--fix [--dry-run]] [--const-steps <n>] [--instantiation-depth <n>]
            [--target <triple>] [--features <list>] [--no-default-features] [--all-features] [diagnostics]
carrot lint --list
carrot lint --explain <lint>
```

**LN1. What is linted.** `carrot lint` loads the target like `carrot build` does, with the same front end: parsing,
name resolution, type checking, the memory checks, and compile-time evaluation. Only a program with no errors is linted;
when the front end reports an error, the linter prints it and exits with status 1 without running a lint. Only the
entry package is linted: its modules and its `test` blocks, not its dependencies and not the standard library.
In `lint` and `fix`, ordinary functions (including `main`, methods and their closures) have the panicking
assertions of a normal build, even when returning `Result`. Test bodies and declarations inside a `group` use
test assertions when they can propagate `AssertError` (ERR9). In a test suite with no `main`, a top-level
helper may also explicitly use the result by propagating it, binding it, matching on it, calling a method on it,
or supplying an expected `Result<(), AssertError>` type. The linter must not insert `?` after a build
assertion. Discarding a real `Result<(), AssertError>` remains E0306. `carrot test` and `check --tests` retain
their test-build handling of top-level `Result` helpers.
Names in nested test groups (including hooks and helpers), `fuzz` targets and `bench` blocks count as uses for LN14
and LN19. Benchmark bodies are type-checked only by `carrot bench`; counting their references keeps `lint --fix`
from removing imports required for a benchmark.
Tests: `carrot_test_driver check_lint` (`compile errors stop the linter`), `unused/runner_references.ct`,
`correctness/ordinary_assertions.ct`, `correctness/ordinary_with_tests.ct`, `correctness/test_assertion_helpers.ct`,
`fix/assertion_context.ct`, every fixture.

**LN2. Lints and levels.** A lint has a name (`unused_variables`) and a code (`L0007`), and one of three levels:
`allow` (it does not run), `warn` (a finding is a warning), and `deny` (a finding is an error). Every lint is at `warn` by
default except `missing_docs`, which is at `allow` (LN33). A command line option names a lint by name or by code, in any case. `all` names every lint; `warnings` names the
lints that are at `warn` when the option is read. An unknown name is a usage error (status 2).
Tests: `config/deny_by_name.ct`, `config/deny_by_code.ct`, `config/allow_all.ct`, `config/allow_and_warn.ct`, the
`registry.rs` unit tests.

**LN3. Where levels come from.** In increasing priority: the default; the `[lint]` table of the entry package's
`carrot.toml` (`name = "level"`, one lint per line, level one of `allow`, `warn`, `deny`); then `-A`/`--allow`,
`-W`/`--warn`, and `-D`/`--deny` in the order written, so the last option for a lint wins. A name that is not a lint, a
level that is not one of the three, or the group name `warnings` in the manifest is an error that names the manifest
line, and the exit status is 2.
Tests: `config/manifest_levels`, `config/manifest_cli_override`, `config/manifest_bad_name`, `config/manifest_bad_level`,
`config/manifest_warnings_group`, `config/allow_and_warn.ct`, and `check_lint.py` (`[lint]` cases).

**LN4. Deny.** A finding of a lint at `deny` is printed as an error, and the command exits with status 1 when at least
one is reported. `--deny-warnings` is `-D warnings`: every lint at `warn` at that point becomes `deny`, and a lint
allowed before it stays allowed. Warnings alone do not change the exit status.
Tests: `config/deny_by_name.ct`, `config/deny_warnings.ct`, `check_lint.py` (`--deny-warnings`).

**LN5. Output and status.** A diagnostic has the lint's code (`L0007`), a primary span, a message, and notes. The
diagnostic formats and the color and width options are the compiler's (`--diagnostic-format human|short|json|sarif`,
`spec/diagnostics.md`). After the diagnostics the command prints `lint: N warnings, M errors`, or `lint: no warnings in
<target>` when there is nothing to report; in `json` format the last line is
`{"type":"lint-summary","version":1,"warnings":N,"errors":M}`, and in `sarif` format the whole output is one SARIF log
(written even when nothing was found) with no line after it. The exit status
is 0 when no error was reported, 1 for a lint at `deny` or a compile error (or a source file that cannot be read), and 2
for a usage error, an invalid manifest `[lint]` table, or a failed write.
Tests: `check_lint.py` (summary line, json output, usage errors, `a missing file`).

**LN6. Suppression comments.** A comment `// lint: allow(<lint>, ...)` on its own line suppresses the named lints for
the next item, statement, or `match` arm: a finding anywhere inside that source range is not reported. A comment that
follows code on a line suppresses the findings that start on that line. A suppressed finding is not reported and is not
fixed (LN31). Suppression applies on top of the levels: a lint at `allow` does not run at all.
Tests: `config/suppress_forms.ct`, `naming/allow_comments.ct`, `else_enum/negatives.ct`,
`unused/dead_code.ct`, the `suppress.rs` unit tests, the `docs/lints.md` suppression example.

**LN7. File-wide suppression.** `// lint: allow-file(<lint>, ...)` anywhere in a file suppresses the named lints for the
whole file. `all` stands for every lint in either form.
Tests: `config/suppress_file.ct`, `config/suppress_forms.ct` (`allow(all)`).

**LN8. Unknown names.** A suppression comment that names something that is not a lint is reported as `L0000` (a warning)
at the comment, so a typo cannot silently hide a finding. The comment suppresses nothing for that name; the real lints
named in it still apply. `L0000` has no level and cannot be allowed.
Tests: `config/unknown_lint_comment.ct`, the `L0000` example in `docs/lints.md`, the `suppress.rs` unit tests.

**LN9. `--list`.** Prints one line per lint: code, name, default level, and a one-line summary, then `L0000`. Exit 0.
Tests: `check_lint.py` (the table is what `docs/lints.md` is compared against).

**LN10. `--explain`.** `carrot lint --explain <lint>` takes a name or a code and prints the section of
`docs/lints.md` for that lint, which is embedded in the driver. An unknown lint exits with status 2. The page has exactly
one section for each lint in `--list`, each with a `**How to fix:**` paragraph and a checked example.
Tests: `check_lint.py` (documentation checks, `--explain`).

**LN11. Generated code.** Code the compiler or the parser makes up is never linted: derived impls, the impls of an `error
enum`, the type parameter of an `impl` argument, `main`, and the wrapper of a `test` body. A name
or an item whose source text is not what the compiler recorded for it is generated.
Tests: `generated/no_findings.ct`.

**LN12. Machine-applicable fixes.** A fix is a suggestion of the diagnostic with `machine_applicable` set; in `json`
output it carries `"applicability":"machine"`. A suggestion without it is advice that needs a human (a rename, a rewrite
that changes meaning). Only a machine-applicable suggestion is ever applied (LN28-LN32).
Tests: `check_lint.py` (json output), every `fix/` fixture.

## The lints

Each lint's fixtures are the files named in its entry; the positive cases carry `//~` markers and the negative cases are
in the same files without one.

**LN13. Naming (`non_snake_case` L0001, `non_pascal_case` L0002, `non_screaming_case` L0003).** Functions, methods,
parameters, local bindings (`let`, patterns, `for`, closure parameters), struct and enum-variant fields, and modules are
`snake_case`; structs, enums, enum variants, interfaces, type aliases, derives, and type parameters are `PascalCase`;
constants (associated constants included) and const generic parameters are `SCREAMING_SNAKE_CASE`. A name with a leading underscore is checked without
it, digits are allowed, and an uppercase name in a pattern is a variant or a constant, not a binding. The note names the
corrected spelling. There is no fix: a rename touches every use.
Tests: `naming/bad_names.ct`, `naming/good_names.ct`, `naming/allow_comments.ct`, the `naming.rs` unit tests.

**LN14. `unused_imports` (L0006).** A name brought in with `use` that the file never mentions is reported at the name
(or at the `use` for a module import or alias). A `use` in a library's root module re-exports its names, so it is
never reported; a `priv use` there is. A derive's body resolves its names where the derive is applied
(`reflection.md`, RFL8), so a name that the body of a derive the file applies mentions is used. Fix: remove the name
from the list, or the whole `use` line when no name is left.
Tests: `unused/imports`, `unused/derive_imports`, `unused/bench_only.ct`, `fix/bench_imports.ct`, `fix_packages/imports`,
the `L0006` example in `docs/lints.md`.

**LN15. `unused_variables` (L0007).** A local that is never read: a `let` binding, a pattern binding (`match`, `if let`,
`for`), or a closure parameter. Writing to a variable is not reading it; a name with a leading underscore is exempt. Names
are resolved lexically, so a shadowing binding is its own variable, and an interpolation (`"{name}"`) is a read. Fix:
prefix the name with `_`. A binding written as a struct-pattern shorthand has no fix, only a note, because a prefix would
rename the field.
Tests: `unused/variables.ct`, `fix/unused_variables.ct`.

**LN16. `unused_parameters` (L0008).** A parameter of a function or method with a body that is never read. Parameters of
interface method declarations and `extern` functions are exempt, and so are names with a leading underscore. No fix, since
a parameter is part of the signature; the note says how to rename it.
Tests: `unused/parameters.ct`.

**LN17. `else_on_local_enum` (L0004).** A `match` with an `else` arm whose other arms name variants of an enum declared in
the entry package is reported at the `else`, and the note lists the variants it catches. Enums from the standard library
or a dependency, matches on other types, matches that name every variant, and `if let ... else` are not reported. An
inferred variant (`.Circle(r)`, `target-typing.md` TT13) names the enum its sibling arms name, or else the one local enum
that declares every inferred variant; with no such enum the match is not reported. No lint writes a bare `Some`, `None`,
`Ok`, or `Err` in a fix (TT15).
Tests: `else_enum/hides_variants.ct`, `else_enum/inferred_variants.ct`, `else_enum/negatives.ct`.

**LN18. `unreachable_code` (L0009).** The statement after one that never completes. A statement never completes when it
is `return`, `break`, or `continue`; a call to `panic`, `unreachable`, `todo`, `process.exit`, or a
function declared `: !`; a `loop` without a `break`; or a block, `if`/`else`, or `match` whose every path does so. Only the
first unreachable statement of a block is reported.
Tests: `unused/unreachable.ct`.

**LN19. `dead_code` (L0010).** A `priv` function, method, extension method, struct, enum, constant, type alias, or
interface that nothing outside itself mentions in the package. Items used only by themselves (recursion, a type's own
methods) are unused; `main`, names with a leading underscore, and public items are exempt. A mention is by name, so the
lint never reports an item that is used and may miss one that shares a name with something used.
Tests: `unused/dead_code.ct`, `unused/bench_only.ct`.

**LN20. `eager_chain` (L0005, removed).** Removed in issue #1082 when `Iterable` adapters became lazy directly on
collections (no eager `List` methods remain; `needless_to_list` L0016 catches unnecessary intermediate `to_list()`
calls).

**LN21. `redundant_clone` (L0011).** `x.clone()` where `x` is a local of a type that is `Clone` and not `Copy`, the clone is
the last use of `x`, no loop brings the clone around again, and the type has no user `Drop` (dropping the original would
be observable). A borrowed parameter is never reported (it cannot be moved out). Fix: replace the call with the receiver.
Tests: `ownership/redundant_clone.ct`, `fix/redundant_clone.ct`.

**LN22. `large_copy_in_loop` (L0012).** Inside a loop, an argument of a `Copy` type that is 64 bytes or larger passed to a
parameter that owns a copy of it: a by-value parameter whose type is a type parameter (`x: T`). A by-value parameter of a concrete `Copy` type (`b: Big`) is passed by address
(`spec/reference-parameters.md`, BP14), so it copies nothing and is not reported. No fix: the choices (a borrow,
hoisting) change the signature or the structure.
Tests: `ownership/large_copy.ct`.

**LN23. `unused_mut` (L0013).** A `mut` local that is never assigned, never borrowed mutably, never passed to a `&mut`
parameter or called with a `&mut self` method, and not written by a closure or through a slice. Where the analysis cannot
see what a construct does (a slice, a closure that owns its capture), the binding counts as mutated, so the lint prefers
silence. A binding named inside a `for` over `.fields`, `.variants`, `.methods`, or `.params` is left alone: what the
loop does with it is known only for a concrete type. Fix: remove `mut` and the space after it.
Tests: `ownership/unused_mut.ct`, `fix/unused_mut.ct`.

**LN24. `borrow_could_own` (L0014).** A `priv` function or method whose borrowed parameter is cloned inside the body while
every call in the package passes a temporary or the last use of a local. Reported at the parameter. No fix: it changes a
signature and its callers. The borrowed parameter is a `&T` cloned as `(*x).clone()`, and the note says to
take it by value, `x: T` (`reference-parameters.md`, BP1-BP2).
Tests: `ownership/borrow_could_own.ct`, `reference_parameters`.

**LN25. `loop_invariant_alloc` (L0015).** An immutable local initialized inside a loop with an allocation (`String.from`,
`Heap.new`, `to_string`, ...) built only from literals and constants, so every iteration makes the same value. No fix.
Tests: `ownership/loop_alloc.ct`.

**LN26. `needless_to_list` (L0016).** `to_list()` whose result is iterated at once, by a `for` loop or by `.iter()` or
`.into_iter()`. No fix: the iterator type differs.
Tests: `ownership/needless_to_list.ct`.

**LN33. `missing_docs` (L0017).** A public item that has no `///` comment, at its name: a function, struct, enum, error
enum, interface (and each method of it), type alias, constant, derive, `extern` function, extension method, or method of an
inherent `impl` block. The list is `carrot_syntax::docs::public_items`, which `carrot doc --coverage` counts too
(`spec/doc.md`, DC19), so the lint and the report agree. A `priv` item, a member of a `priv` type, generated code, `main`,
a field, a variant, and a method that implements an interface are never reported. The default level is `allow`, the only
lint with one, so it runs when the manifest or the command line turns it on; `-D warnings` leaves it alone, and `-D all` or
`-W all` turns it on. No fix.
Tests: `docs/missing_docs.ct`, `docs/missing_docs_default_off.ct`, `docs/missing_docs_suppress.ct`,
`docs/missing_docs_file.ct`.

**LN34. `needless_return` (L0018).** A `return` that is the last statement of a function body, or the last statement of
a branch of a tail `if`/`else`, `if let`, `match` arm, or block. A `return` of any other kind, a closure's `return`, and
a `return` inside a loop are not reported. Fix: replace `return value` with `value` (and drop parentheses that surround
the whole value); `return` without a value has no fix, because removing it would make the statement before it the block's
value.
Tests: `style/needless_return.ct`, `fix/style.ct`.

**LN35. `bool_comparison` (L0019).** `==` or `!=` with a `true` or `false` literal on either side. Fix: the other operand,
negated with `!` when the comparison asks for `false`; an operand that is not an atom is put in parentheses first.
Tests: `style/bool_comparison.ct`, `fix/style.ct`.

**LN36. `needless_bool` (L0020).** An `if`/`else` whose branches are each one statement, `true` or `false` (or `return`
of one), and opposite. Fix: the condition, negated when the first branch is `false`, with `return` in front when the
branches returned. `else if` and `if let` are not reported.
Tests: `style/needless_bool.ct`, `fix/style.ct`.

**LN37. `empty_else` (L0021).** An `else` whose block has no statements, on an `if` or an `if let`. Reported at the block.
Fix: delete from the end of the `if` block through the `else` block.
Tests: `style/empty_else.ct`, `fix/style.ct`.

**LN38. `redundant_parens` (L0022).** A parenthesized expression (not a tuple, not `()`) that is the value of a `let`, a
`return`, a `break`, or an assignment, an argument of a call, or the head of an `if`, `while`, `match`, or `for`. In a head
the parentheses stay when what they hold has a `{`, since a struct literal needs them there. Fix: the text inside, when it
is on one line.
Tests: `style/redundant_parens.ct`, `fix/style.ct`.

**LN39. `let_and_return` (L0023).** A block whose last two statements are `let name = value` (a plain binding, no `else`)
and `name`. Reported at the `let`. Fix: `value` in place of both, unless the `let` has a written type (it steers
inference) or a comment sits inside.
Tests: `style/let_and_return.ct`, `fix/style.ct`.

**LN40. The style lints and `--fix`.** The six style lints above are syntax-tree lints; they read no types. A fix is
offered only when applying it cannot change the program, so a comment inside the text or a line break inside parentheses
makes the finding report-only. `unused_mut` (LN23) is the seventh style lint the issue (#779) asks for, and already exists.
Tests: `fix/style.ct`, `fix/style.fixed.ct`.

**LN41. `unused_result` (L0024).** An expression statement whose type is `Result` or `Option`. The value is dropped on the
spot, so the failure or the answer is never looked at. A value that is bound, returned, passed as an argument, tested, ends
in `?`, or is written `let _ = value` is used. Only statements are reported, never a block's final value. No fix: handling
the value or ignoring it on purpose is the author's choice (`let _ =` is the note's advice).
Tests: `correctness/unused_result.ct`, the `L0024` example in `docs/lints.md`.

**LN42. `unused_must_use` (L0025).** An expression statement whose type is a lazy iterator: the standard library's iterator
types (a list's, an array's, a map's, and a range's owning iterator) and its adapters (`MapIter`, `FilterIter`, and every
other struct of the standard library named `...Iter`). Building such a value runs nothing, so the statement does nothing.
A struct the package declares itself is never reported, whatever its name. There is no way to mark a user type; the
language has no attributes on declarations. No fix.
Tests: `correctness/unused_must_use.ct`, the `L0025` example in `docs/lints.md`.

**LN43. `constant_loop_condition` (L0026).** A `while` loop whose condition cannot change and whose body cannot leave. The
condition is made only of literals, names, fields, indexing, tuples, casts, and operators (a call may read anything, and a
dereference may read memory another thread writes); a name that starts with a capital letter may be a `static mut`, so it
ends the check. Every name in the condition must be left alone by the body: not the target of an assignment or compound
assignment, not borrowed with `&mut`, not borrowed at a call, not the receiver of a method call, not mentioned in a
closure, not bound again by a pattern. A body with a `break`, `return`, `?`, or a call to `panic`, `unreachable`, `todo`,
or `exit` can leave the loop, so the loop is not reported. `while let` and `for` are not checked. No fix.
Tests: `correctness/constant_loop.ct`, the `L0026` example in `docs/lints.md`.

**LN44. `unreachable_pattern` (L0027).** A `match` arm that matches no value the arms before it leave out. The check is
the usefulness test of the exhaustiveness algorithm (`carrot_tir::exhaust::useful`, over the typed tree): an arm with an
`if` guard does not count as covering anything for the arms after it, though the guarded arm itself is reported when the
earlier arms cover it. Reported at the arm's pattern (the `else` keyword for an `else` arm). A `match` on an array or a
slice, and one that tests types of an `any` value, is not checked, and a pattern the algorithm cannot judge counts as
reachable. `if let`, `while let`, `let ... else`, and `for` patterns are not checked. No fix.
Tests: `correctness/unreachable_pattern.ct`, the `L0027` example in `docs/lints.md`.

**LN27. Generic functions.** A generic function is checked once per instance, and the instances give the same finding
the same span. A finding is reported once, at its place in the source; a finding that depends on the type
(`redundant_clone`, `borrow_could_own`, `unused_mut`) is reported only when every instance agrees.
What the generic body itself requires counts even when no instance does: calling a type parameter bounded by `FnMut`
needs a mutable place (E0113), so `unused_mut` never reports the binding called, nor one a closure in that function
captures and calls, even when every instance is given a closure that changes nothing.
Tests: `generic/instances.ct`, `generic/fnmut_param.ct`.

## `--fix`

**LN28. Fixes of `unused_imports` and `unused_variables`.** `--fix` removes an unused import (a name out of the list, or the
whole line) and prefixes an unused variable with `_`.
Tests: `fix/unused_variables.ct`, `fix_packages/imports`.

**LN29. Fix of `unused_mut`.** `--fix` removes `mut` from a binding that is never mutated. A binding that is both unused and
`mut` gets both edits (`let mut x` becomes `let _x`).
Tests: `fix/unused_mut.ct`, `fix/mixed.ct`.

**LN30. Fix of `redundant_clone`.** `--fix` replaces `x.clone()` by `x`.
Tests: `fix/redundant_clone.ct`, `fix/mixed.ct`.

**LN31. What is never fixed.** A finding that is at `allow`, one that a suppression comment covers, and one whose
suggestion is not machine-applicable are left as they are. The lints without a fix still report.
Tests: `fix/allowed_is_not_fixed.ct`, `fix/mixed.ct`.

**LN32. The procedure.** `--fix` lints the package, applies the machine-applicable fixes of every finding that is
reported, and lints again, until a round changes nothing (at most a fixed number of rounds), because one fix can expose
another. It then compiles the changed package in memory: if the fixed package would not compile, no file is changed, the
errors are printed, and the exit status is 1. The change is printed to stdout as a unified diff per file (`a/<path>`,
`b/<path>`, three lines of context), and the files are written all or none: each is written beside its target and renamed
into place, and if one write fails the files already replaced get their old text back, nothing is changed, and the exit
status is 2. `--dry-run` does everything but write, and prints `fix: would apply N edits to M files`; a real run prints
`fix: applied N edits to M files`; with nothing to fix it prints `fix: nothing to fix` and changes nothing. Edits that
overlap are not both applied: the later one is dropped and found again in the next round. The findings that remain after
the fixes are reported as usual.
Tests: every `fix/` and `fix_packages/` fixture (dry run leaves the file unchanged and prints the expected diff; `--fix`
writes the golden file; a second `--fix` finds nothing), the all-or-nothing check in `check_lint.py`, the `fix.rs` unit
tests.

## User-defined lints

A package can add its own lints written in Carrot (issue #782). They read the checked package through the typed
reflection model in `std.lint`, are configured and suppressed like built-in lints, and are compiled and run by
`carrot lint` separately from the built-in passes and their cache.

**LN45. Declaration syntax.** A package declares one lint per `.ct` file directly under `lints/` next to its
`carrot.toml`: `lints/<name>.ct` is the lint `<name>`. The file stem must be a Carrot identifier and must not name a
built-in lint (`unused_mut`, `missing_docs`, ...), `all`, `warnings`, `unknown_lint`, or `L0000`. The name of an entry
package's lint is `<name>`; the name of a dependency's lint is `<package>.<name>`, and the same final name cannot be
declared twice. A lint file is not a module of the package: it is a standalone Carrot script with the standard
library and official packages, no imports of the package or its dependencies, and no `main`. It exports
`fn lint(package: &LintPackage): List<LintDiagnostic>` (the types are imported from `std.lint`, for example
`use std.lint.{LintDiagnostic, LintPackage}`). A one-file target has no `lints/` directory and no custom lints.
Tests: `crates/carrot_driver/tests/custom_lints.rs`, `spec/stdlib.md` (`std.lint`).

**LN46. What a custom lint sees.** The compiler builds one reflection model of the entry package from the program that
passed the front end and passes it to each active script. `LintPackage` has the package's `name`, its `root_module`
path, its `modules`, and its `unsafe_sites`; each `LintModule` has its dotted `path` relative to `src/`, its display
`file`, its module `doc`, and its `items`. Each `LintItem` has:
`kind` (`Function`, `Method`, `ExtensionMethod`, `Struct`, `Enum`, `Interface`, `TypeAlias`, `Constant`, `Static`,
`ExternFunction`, `Annotation`), `name`, `owner` (the receiver for methods and extension methods, the interface for
interface methods), `module`, `is_public`, `is_unsafe`, `doc` (the attached `///` text), `span` (the declared name),
`fields`, `variants`, `params`, `type_name` (a constant, static, or alias), and `return_type`. Fields have `name`,
`type_name`, `is_public`, `doc`, and `span`; variants have `name`, `arity`, `is_tuple`, `doc`, `fields`, and `span`;
parameters have `name`, `type_name`, `has_default`, and `span`. The receiver is not listed as a parameter, and
methods and extension methods are separate items in their module. Written declarations of the entry package are
listed; generated code and test blocks are not, and `main` is an ordinary function. `unsafe_sites` lists every
`unsafe fn`, `unsafe` method, `unsafe` extension method, `unsafe` impl, `unsafe { ... }` block, and `static mut`
declaration of the written items, with its exact `span`, `kind`, `module`, and `item` name. Tests:
`crates/carrot_driver/tests/custom_lints.rs` (`custom_lint_reports_unsafe_sites_outside_a_module`).

**LN47. Typed, not syntax.** Types in the model are the checker's resolved types from the typed tree
(`carrot_tir::Program`), not source spellings: a `type` alias is resolved to the type it names, and field, parameter,
return, and constant types use the same display as `carrot_tir::Ty`. Tokens, expressions, statements, local
variables, and raw syntax are not exposed; a body is summarized by its `unsafe_sites`. When a written declaration has
no checked typed entry (for example an interface method without a body), its type text comes from the written type.
The spans and documentation are the ones the compiler records for diagnostics and `carrot doc`. Tests:
`crates/carrot_driver/tests/custom_lints.rs` (`custom_lint_sees_resolved_types_from_the_typed_tree`).

**LN48. Trust and grants.** Running a lint script is arbitrary native code execution, like a build script
([`build-scripts.md`](build-scripts.md), BS2, BS8), and it is not sandboxed. The entry package's own `lints/*.ct`
scripts are trusted and run without a grant. A dependency's scripts run only when the entry package's manifest names
that dependency in `[lint]`:

```toml
[lint]
allow = ["rules"]
```

`allow` is an array of dependency package names, not a level; naming a dependency's lints is required even when that
dependency is reached transitively, and an allowed dependency without lints is harmless. Without the grant the
command exits with status 2 before any script runs and names the missing grant; a name in `allow` that is not a
dependency in the build is also status 2 (naming the entry package itself is harmless). A dependency's manifest
cannot grant itself or another package. All scripts lint the entry package; dependencies and the standard library
are not linted. Tests: `crates/carrot_driver/tests/custom_lints.rs` (`dependency_lints_require_a_grant`),
`crates/carrot_query/src/package.rs` (`lint_allow_grants_are_parsed_with_lint_levels`).

**LN49. Levels.** A custom lint is a lint with its own name and default level `warn`. Its level comes from the same
places as a built-in lint's (LN2-LN3): `[lint]` in `carrot.toml` by name (`public_docs = "deny"`), and `-A`, `-W`,
`-D` (or `--allow`, `--warn`, `--deny`) on the command line; `all`, `warnings`, `--deny-warnings`, and `-D warnings`
include the custom lints. An unknown name is still a manifest or command-line error. A custom lint at `allow` is not
run at all: its script is not compiled or executed. Custom lints are not in `carrot lint --list` or
`carrot lint --explain`, whose tables are the built-in registry (`L0000`-`L0027`). Tests:
`crates/carrot_driver/tests/custom_lints.rs` (`custom_lint_reports_golden_diagnostic_and_honors_levels`),
`crates/carrot_lint/src/registry.rs` (`custom_lints_have_levels_like_builtin_lints`).

**LN50. Suppression comments.** `// lint: allow(<name>)`, `// lint: allow-file(<name>)`, `all`, and trailing
suppression comments recognize custom lint names as well as built-in names (LN6-LN8), and so do `expect` comments,
which are matched against built-in and custom findings together. A suppressed custom finding is
not reported; a comment naming a custom lint does not also produce `L0000`. A custom lint can only report a span in a
source file of the entry package using the exact `LintSpan` in the model. Tests:
`crates/carrot_driver/tests/custom_lints.rs` (`custom_lint_reports_golden_diagnostic_and_honors_levels`).

**LN51. Diagnostics.** Each `LintDiagnostic` has a primary `span` (`file`, 1-based `line` and `column` counted in
Unicode scalar values, and `length` in scalar values), a `message`, and `notes`. The compiler resolves the span back
to a byte span of the named package source file, gives the diagnostic the custom lint's configured level (warning
for `warn`, error for `deny`), and reports it through the chosen diagnostic format. A custom lint has no registry
code: its diagnostic's code is its own name (`warning[public_docs]`, `error[rules.no_main]`, JSON `"code"` equal to
the name), has no online reference page, and offers no automatic fix. Findings of one lint are sorted by span and
duplicates of the same lint and span are dropped; entries are reported in the same order as the built-in findings.
The exit status is 1 when a custom lint at `deny` reports a finding or when a script fails, and is unchanged for
warnings. Tests: `crates/carrot_driver/tests/custom_lints.rs` (golden diagnostic output, denied level, and the
failure test).

**LN52. Execution and failures.** Before the built-in findings are computed (or obtained from the built-in lint
cache), the driver writes each active script into a private temporary package with a generated
reflection module and driver, compiles it in the current profile, runs it with the entry package directory as
`argv[1]` and a report path as `argv[2]` (also `CARROT_LINT_REPORT`, `CARROT_MANIFEST_DIR`, `CARROT_PROFILE`, and
`CARROT`), and reads the structured report. `CARROT_INCREMENTAL=0` and the built-in findings cache never cache or
skip custom lints: an active custom lint runs on every `carrot lint`, and `--fix` runs the active custom lints again
after each fix round. A script that does not compile, cannot be run, writes an unreadable report, reports an invalid
span or a file outside the package, or exits non-zero fails the command with exit status 1 and an error naming the
lint; its stdout and stderr are forwarded to the command's stderr. A script whose own errors are reported by the
compiler prints those diagnostics before the failure message. Tests: `crates/carrot_driver/tests/custom_lints.rs`
(`custom_lint_failures_are_reported_and_exit_with_status_one`), `spec/lint.md` LN54 (custom lints are separate from
the built-in cache).

**LN53. Not a macro system.** User-defined lints are ordinary Carrot scripts operating on a reflection model; they
cannot generate declarations, tokens, or code, and there is no syntax-tree or expression access (issue #1012). The
command-line options and manifest parsing stay the same except for `[lint] allow`; editor integration of custom lint
diagnostics is not part of this feature. Tests: the `tests/custom_lints.rs` cases above, the `std.lint` documentation
checks, and `carrot_test_driver check_lint` for the built-in suite.

## Choices that are not obvious

- **The linter does not run on a program with errors.** The checks it relies on (types, conventions, moves) are only
  trustworthy on a program that compiles, and a half-checked program would produce findings that are really errors.
- **Syntax lints and type lints are separate passes.** A name, an import, or an `else` is a question about what was
  written, so those lints read the syntax tree; a clone, a copy, or a `mut` is a question about types and conventions, so
  those lints read the typed tree. Neither pass depends on the other.
- **Silence is preferred to a wrong finding.** Wherever the analysis cannot tell (a name shared by two items, a slice, a
  capture, a mention it cannot place), it reports nothing. The false-positive rate was measured by running the linter over
  the conformance programs that compile (665 single-file programs); the findings were reviewed by lint, and each false
  positive that turned up (generated names, `test` bodies, writes inside closures, slices) was fixed
  and now has a fixture.
- **Lint codes are not error codes.** `L0000`-`L0027` are not in the `E` registry of `tests/README.md`, so
  `carrot_test_driver check_tests` and `docs/error-codes.md` do not know them; `docs/lints.md` is their registry.
- **Not part of this issue.** Editor integration of the suggestions (the LSP) is stage 3 work of its own. `missing_docs`
  (L0017, LN33) came with `carrot doc` (issue #657); it shares the machinery here.

**LN54. Incremental linting (issue #783).** `carrot lint` and `carrot lint --fix` use the front end's incremental memo
(`spec/query.md`, QL13) and a lint cache beside it at `<target>/carrot/incremental/<name>-lint-<hash>.ctlints`, where
the hash covers the lint options (feature selection, `--const-steps`, `--instantiation-depth`, the debug assertion and overflow flags, and the
target triple). The cache keeps, for each module of the entry package, a hash of its text, its root flag, the names it
mentions and declares, and the raw findings of the built-in lints (`L0001`-`L0027`). A run re-lints only the modules
that changed and the modules whose findings can depend on them: modules whose declarations they mention, modules whose
`impl` blocks or extension methods mention one of their types, modules that mention one of their `priv` items
(`dead_code` and `borrow_could_own`), and modules whose generic functions they call. The dirty set is the transitive
closure over the union of the old and the new dependency graphs, so an added, removed, or renamed module, item, or
variant cannot leave a stale finding behind, and cached spans are re-keyed to the current file ids so adding or removing
a module does not move a diagnostic to another file. A changed header (compiler identity, lint levels,
or any dependency's source text), a missing or damaged cache file, or `CARROT_INCREMENTAL=0` means no cache is used and
the lints run in full; `CARROT_INCREMENTAL=0` also writes no cache. The cache stores built-in lint findings only;
user-defined lints (`spec/lint.md`, LN45-LN53) are run separately and are never read from or written to it. A run that
writes the cache writes it atomically after the findings are computed; an unwritable cache is not an error. The output
(diagnostics, their order, exit status, `--fix` diffs, and the unknown-suppression diagnostics) must be identical to a
run with no cache. `carrot_bench` has a `lint/std` benchmark case and a `std-lint` smoke budget for linting the standard
library. Tests: `crates/carrot_driver/tests/lint_incremental.rs` (cache write and reuse, output parity with a full run,
edited and added modules, dependency/type/declaration changes including a changed path dependency, reverse `dead_code`
and `borrow_could_own` dependencies, damaged caches, level changes, compile errors, and `--fix --dry-run`) and the cache
unit tests in `crates/carrot_lint/src/cache.rs`.

**LN55. The target and the features (issue #2119).** `carrot lint --target <triple>` lints the program as it is for that
platform. The triples and the target facts are those of `carrot build` (`spec/cross-compilation.md`, XC1-XC2): `target.os`,
the target tables of the manifest, and the declarations that only one target accepts (such as `js fn`) follow the
triple, as in `carrot check --target` (XC11). It generates no code, so it needs no cross toolchain. An unknown triple is a
usage error (status 2) that lists the supported ones. `--features <list>`, `--no-default-features`, and `--all-features`
select features as PKG31 says. `--fix` applies the fixes of the program for that target. The options are part of the key
of the lint cache (LN54). A lint that reads the syntax tree still sees every branch of a compile-time `if`, on every
target. Tests: `crates/carrot_driver/tests/build_tool_issues.rs` (`lint_checks_with_the_facts_of_its_target`).
