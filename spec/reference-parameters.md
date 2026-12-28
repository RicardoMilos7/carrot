# Reference parameters and owned-by-default (issue #1250)

**Status: implemented.** This file records the decision of issue #1250. The change first reached code through edition 2027
(#1268-#1274); issue #2114 then removed editions, so these are the rules of the language.

## Why

Carrot had two ways to borrow in a signature: the parameter conventions (read-only by default, `mut`, `own`)
and reference types (`&T`, `&mut T`, RF6), which were allowed as parameters but used almost nowhere. Two spellings for
one idea cost every reader: a signature had to be read twice (convention and type), a returned view's origin rule
(RT2) listed both, and the closure, `any`, and interface rules each repeated the convention table. The decision was to
keep one spelling, the reference type, and make the bare parameter mean what a bare `let` means: the value is owned.
This is the model a Rust reader already knows, minus lifetime annotations: references now carry inferred origins (#2024), so the checker stays local to one function body plus summaries, with no lifetime annotations.

## The rules

**BP1 Owned parameters.** A parameter `x: T` owns its argument: the caller moves the value in (a `Copy` value is
copied), and the callee drops it at the end of the call unless it moves it on (DR3). The
binding is immutable (MU2): rebind it (`let mut x = x`) to change it. A `mut` before a parameter's
name is not accepted (E0001 with a machine-applicable suggestion, BP12); there is no mutable parameter binding.

**BP2 Borrowed parameters.** A parameter `x: &T` borrows its argument shared, and `x: &mut T` borrows it exclusively,
for the duration of the call (RF5). They are the only ways to borrow through a parameter. Inside the callee the
parameter is a reference like any other: fields and methods auto-dereference (RF1), built-in operators read through a
reference to a scalar (`operators.md`, OP15), and a write is spelled `*x = v`.

**BP3 Call sites.** An argument is written as its parameter takes it: `f(x)` moves or copies, `f(&x)` borrows shared,
`f(&mut x)` borrows exclusively (MU3: `x` must be a mutable place, E0113). There is no `mut` argument marker (E0001, BP12): a plain place where `&T` is expected, or a `&x` where `T` is
expected, is a type mismatch (E0003) with a machine-applicable suggestion that adds or removes the `&`. The exclusivity
rule (EX1-EX3) applies to `&mut` arguments: `f(&mut c, c.n)` is E0110.
A borrow of a value that is not a place (`f(&String.from("x"))`) borrows a temporary for the call, which is dropped at
the end of the statement; this holds for a function value or closure whose parameter type is a reference
(`Fn(&String): usize`) as for a declared function. `&place` passed to a `&any I` parameter views the place instead of
boxing it, so it is not moved (`existentials.md`, AN3).

**BP4 Receivers.** A method declares its receiver as `self` (owned, moves the receiver), `&self`
(shared borrow), or `&mut self` (exclusive borrow). A method call auto-borrows its
receiver as the method declares, with no marker (CV4): `c.bump()` borrows `c` mutably and needs a mutable
place, `c.len()` borrows it shared, and `c.into_iter()` moves it. A receiver that is already a reference is reborrowed.
An extension method (`fn List<T>.first(&self)`) and an interface method spell their receivers the same way.

**BP5 Stored reference fields (#2024).** This rule supersedes the former no-stored-views decision in #1413 and #1074.
References and views can be fields, enum payloads, or ordinary collection elements under SC1–SC3. A holder carries
its inferred loans, and the sources remain borrowed until the last use of the holder or its derived views. C layout,
shared/concurrent ownership, and other owned-only boundaries retain their restrictions. A cursor can store its input
view directly, with no new syntax or lifetime annotation; offsets remain useful when positions need independent lifetimes.

**BP6 `str` and `[T]`.** `str` and `[T]` are already borrowed view types: second-class, `Copy`, and written without
`&` (RF4); `String` and `List<T>` (or an array) are the owned forms. They keep their spelling: `s: str` is a borrowed
string slice, the counterpart of Rust's `&str`, and `xs: [T]` of `&[T]`. A `&str` is a reference to a view and is never
needed. By IC1 a `String` at a `str` position is borrowed as a `str`, so
`greet(name)` with `name: String` and `fn greet(n: str)` does not move `name`. It is the one place where a plain
argument does not move, and it stays the only implicit conversion. `std` APIs that read text take `str`, and APIs that
read a sequence take `[T]`.

**BP7 Returned references.** The inferred origin set may include static data and multiple input views, including views held by aggregates (RT1–RT6).
Storage owned by a by-value parameter (`x: T`, `self`) is dropped at return, so returning a view into that storage is E0122.

**BP8 Generic code.** A type parameter follows the same rules: `fn first<T>(xs: &List<T>): &T` borrows,
`fn keep<T>(x: T)` owns. A bound's methods are called with the receivers BP4 gives them.

**BP9 Interfaces whose methods borrow.** The operator interfaces and the derives borrow their operands (OP8, `derives.md`): their methods are spelled with references, `fn add(&self, other:
&Self): Self`, `fn eq(&self, other: &Self): bool`, `fn clone(&self): Self`, `fn hash(&self): u64`, and an operator
expression `a + b` still borrows both operands and moves neither. `Drop` is `fn drop(&mut self)`. The iteration
interfaces are `fn next(&mut self): Option<T>` and `fn iter(&self)`/`fn iter_mut(&mut self)`/`fn into_iter(self)`,
so `for x in xs` and `for x in mut xs` follow IT1-IT15.

**BP10 Closures and function values.** A closure's parameters are already owned (CL rules); a closure that borrows
declares `|x: &T|`. A function value's type spells its parameters as written: `Fn(&T): U`, `FnMut(&mut T)`. The method
value `Point.double` has type `Fn(&Point): i32` when `double` takes `&self`. A `&mut T` place (a `&mut` parameter, or a
local or other place that holds a `&mut T`) used where a value of type `&mut T` is expected, as the argument of a
closure or function value whose parameter is `&mut T` or the initializer of a `let` annotated `&mut T`, is reborrowed
as `&mut *p` for that use instead of being moved, so `f(p)` with `f: FnMut(&mut T)` leaves `p` usable after the call
(issue #1277). The reborrow is an ordinary exclusive borrow: the place is unusable while it is live, so another
argument of the same call that reaches it is a conflict (`f(c, c.n)`). A temporary `&mut T` still moves, and a `&T`
is `Copy`.

**BP11 C and Rust interop.** An `extern` function's parameters are by value as in C; pointers stay `CPtr<T>`.
The Rust interop shim maps a Rust `&T`/`&mut T` parameter to a Carrot
`&T`/`&mut T` parameter one for one.

**BP12 The old forms.** `mut x: T` and `mut self` are E0001 with the machine-applicable rewrite to `x: &mut T` and
`&mut self`, and `f(mut x)` is E0001 whose fix is `&mut x`, or nothing where the parameter takes the value. `own` is not a
keyword and is not reserved: it can name a variable, a parameter, a function, a field, or a module, and `own: T` is a
parameter of that name. `own x: T` and `own self` are therefore ordinary syntax errors (E0001), and the fix deletes the
`own`.

**BP13** Retired: it was the rewrite of `carrot fix --migrate` (`fix.md`, FX10).

**BP14 One internal signature.** A parameter maps to one internal convention, which interface matching, `any` vtables, and
code generation read:

| Written | Internal convention | The binding in the body |
| --- | --- | --- |
| `x: &T`, `&self` | read-only `T` (passed by address) | `x: &T`, holding that address |
| `x: &mut T`, `&mut self` | exclusive `T` (passed by address) | `x: &mut T`, holding that address |
| `x: T`, `self`, where `T` is `Copy` and not a type parameter | read-only `T` | `x: T`, an immutable copy |
| `x: T`, `self`, any other `T` | owned `T` | `x: T`, owned |

The third row is why an impl whose parameter is a `Copy` value (`fn plus(self, other: i32)`) matches an interface that
borrows it, and why an instance of generic code that borrows (`a.plus(b)` with `b: &T`) may reach such an impl: the
instance reads the value through the reference, and the template, checked against the bound, is where the written form is
judged. A by-value parameter is still owned for the origin rule (BP7): a view of it cannot be returned (E0122), whatever
it maps to. It is a copy even though it is passed by address: a write to the place the argument was read from, which only
a raw pointer can make while the call runs, does not change the parameter. The signature records how the parameter was written (a reference or a value) so a call site is checked as
written (BP3): a `&T` parameter takes `&place` or a `&T` value (passed as `*value`), a `&mut T` parameter takes
`&mut place` or a `&mut T` value, and a by-value parameter takes a plain argument.

A view is `str`, a slice, or a reference, and only a view is read where it is written. An aggregate that holds a view
(`MapIter` over a list's `[T]`) may own a closure or a list, so a bare `self` or `x: I` of one owns it. A raw pointer is a
value whatever it points to, because `&CPtr<...>` would be the address of the pointer.

## Tests

`tests/reference_parameters/` is the conformance folder of this file.

| Rules | Tests |
| --- | --- |
| BP1 owned parameters, BP2 borrowed parameters | `unit/src/owned_params.ct` (a `Copy` argument stays a copy when the callee writes its place through a raw pointer), `unit/src/borrowed_params.ct`; `reference_bodies` (E0005: writing through `&T`, assigning a parameter binding) |
| BP3 call sites | `unit/src/call_sites.ct`; `call_site_errors` (E0003 and E0001 with their suggestions, each applied and the result checked); `exclusive_args` (E0113, E0110); `unit/src/generics_and_closures.ct` (a temporary borrowed through a function value and a closure); `unit/src/any_views.ct` and `any_view_errors` (a borrowed place viewed as an `any`) |
| BP4 receivers | `unit/src/receivers.ct` (`self`, `&self`, `&mut self`, extension and interface methods, reborrowed receivers) |
| BP7 returned references | `unit/src/returned_refs.ct`; `owned_view` (E0122) |
| BP8 generic code, BP10 closures and function values | `unit/src/generics_and_closures.ct` (`|x: &T|`, `Fn(&T): U`, the method value `Point.sum`, a `&mut` parameter or local reborrowed by a closure call, a function-value call, and an annotated `let`); `reborrow_errors` (another argument of the call reaching the reborrowed place) |
| BP12 the old forms | `convention_errors` and `own_marker.ct` (E0001 with their suggestions); `own_name` and `own_function.ct` (`own` as a module, function, parameter, field, method, and variable), `tests/fmt/own_name` |
| BP14 as `std` needs it | `unit/src/std_conventions.ct`: a generic call that borrows reaches a `Copy` impl, an owned chain over a view is moved once (`collect` into a `Set` and a `Map`), a `Heap` parameter is read through its reference |

## Diagnostics

E0001 (a `mut` or `own` marker), E0003 (a borrow written or missing at a call site, with the `&` suggestion), E0113
(`&mut` of an immutable place), E0122 (a view returned from an owned parameter). E0114 and E0115, the errors of the `mut`
argument marker, are retired.
