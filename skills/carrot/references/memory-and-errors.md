# Memory, Borrowing, and Errors

## Owned and Reference Parameters

```carrot
struct Counter {
    value: i32
}

fn read_only(c: &Counter): i32 {
    c.value
}

fn increment(c: &mut Counter, delta: i32) {
    c.value = c.value + delta
}

fn consume(c: Counter): i32 {
    c.value * 2
}

fn main() {
    let mut c = Counter { value: 10 }
    println("peek: {read_only(&c)}")
    increment(&mut c, 5)
    println("after mut: {c.value}")
    println("consumed: {consume(c)}")
}
```

- **`c: &Counter`**: shared borrow; caller retains ownership and passes `&c`.
- **`c: &mut Counter`**: exclusive mutable borrow; caller must declare
  `let mut` and pass `&mut c`.
- **`c: Counter`**: moves ownership into the callee (a `Copy` value is copied).
- **Generics** follow the same rules: `fn first<T>(xs: &List<T>): &T` borrows,
  `fn keep<T>(x: T)` owns. A type parameter is never assumed `Copy`.
- **Closures and function types** spell parameters as written: `|x: &T|`,
  `Fn(&T): U`, `FnMut(&mut T)`.
- Older editions: `carrot fix --migrate .` moves a package from 2026 to 2027.

### Which Parameter Form to Write

| The function... | Parameter | Call site |
| --- | --- | --- |
| only reads text | `s: str` | `f("lit")`, `f(owned)`, `f(owned.as_str())` (the caller keeps a `String`) |
| only reads a list or array | `xs: [T]` | `f(list.as_slice())`, `f(array)` |
| only reads any other value | `x: &T` | `f(&x)` |
| changes the caller's value | `x: &mut T` | `f(&mut x)` (`x` bound with `let mut`) |
| keeps, stores, returns, or consumes the value | `x: T` | `f(x)` (moves; `f(x.clone())` to keep a copy) |
| takes a small `Copy` value (`i32`, `bool`, a `Copy` enum) | `x: T` | `f(x)` (copied) |

```carrot
struct Config {
    name: String,
    verbose: bool,
}

fn describe(cfg: &Config): String {
    "{cfg.name} verbose={cfg.verbose}"
}

fn enable(cfg: &mut Config) {
    cfg.verbose = true
}

fn shout(text: str): String {
    text.to_uppercase()
}

fn total(xs: [i32]): i32 {
    let mut t = 0
    for x in xs {
        t = t + x
    }
    t
}

fn into_name(cfg: Config): String {
    cfg.name
}

fn main() {
    let mut cfg = Config { name: String.from("app"), verbose: false }
    enable(&mut cfg)
    println(describe(&cfg))
    println(shout(cfg.name))
    let nums = List.from([1, 2, 3])
    println("{total(nums.as_slice())}")
    println(into_name(cfg))
}
```

`own` and the `mut` parameter marker belong to edition 2026. At edition 2027
(the default) `own x: T` is `E0002` and `mut x: T` is `E0001`, each with a fix
that deletes the word, because a plain `x: T` already owns its argument:

```carrot fails E0002
fn length(own s: String): usize {
    s.len()
}
```

## References and Views

- `&x` creates a read-only reference; `&mut x` creates a mutable reference.
  Dereference with `*r`.
- `str` and `[T]` are borrowed views, written without `&`.
- A borrow is live until its holder's **last use**, not to the end of the scope.
- Through a reference, fields and methods auto-dereference, but a whole value
  needs `*`: `(*r).clone()` copies the referenced value, while `r.clone()` on a
  `&String` only copies the reference.

## Storing References in Structs and Collections

Since Carrot 0.12, `str`, `[T]`, `&T`, and `&mut T` can be fields of ordinary
structs and enums, tuple parts, and elements of `List`, `Map`, `Option`, and
`Heap`. There is **no lifetime annotation and no dummy type parameter**: the
holder carries the borrow, and the compiler infers where it came from.

```carrot
struct Token {
    text: str,
    line: usize,
}

struct Writer {
    out: &mut String,
    depth: usize,
}

Writer {
    fn line(&mut self, text: str) {
        for _ in 0..self.depth {
            self.out.push_str("  ")
        }
        self.out.push_str(text)
        self.out.push_str("\n")
    }
}

fn tokens(src: str): List<Token> {
    let mut out = List<Token>.new()
    for (i, line) in src.lines().enumerate() {
        for word in line.split_whitespace() {
            out.push(Token { text: word, line: i + 1 })
        }
    }
    out
}

fn longer(a: str, b: str): str {
    if a.len() >= b.len() { a } else { b }
}

fn main() {
    let source = String.from("let x\nlet yy")
    let all = tokens(source)
    let mut counts = Map<str, usize>.new()
    for t in all.iter() {
        *counts.get_or_insert(t.text, 0) += 1
    }
    println("{all[3].text} on line {all[3].line}, let x{*counts.get(&"let").unwrap()}")

    let mut buffer = String.new()
    let mut w = Writer { out: &mut buffer, depth: 1 }
    w.line(longer("carrot", "pea"))
    print(buffer)
}
```

The rules that follow from "the holder carries the borrow":

1. **While a holder is still used, its source cannot be changed, moved, or
   dropped** (`E0111`). This includes a view popped or copied out of the holder,
   and a view stored through a method such as `holder.set(view)` or `list.push(view)`.
2. **A holder of a local's storage cannot be returned** (`E0122`), and cannot
   outlive an inner block that owns the source (`E0123`).
3. **A function may return a view from any of several parameters.** The caller
   keeps every possible source borrowed while the result is used. (The old
   `E0121` is gone.)
4. **Some places still need owned data** (`E0120`): `Shared<T>`, channels, a
   `: C` struct or union, an `any` box, and allocators. Anything given to
   `task.spawn` or `thread.spawn` must own its data too (`E0171`).
5. **A callback cannot keep the view it is given** when the callee may change
   the storage, as in `list.retain(|x| { saved.push(x.as_str()); ... })`
   (`E0123`). Store `x.clone()`, or collect from `list.iter()` instead.

```carrot fails E0111
struct Label {
    title: str,
}

fn main() {
    let mut owner = String.from("one")
    let label = Label { title: owner.as_str() }
    owner = String.from("two")
    println(label.title)
}
```

```carrot fails E0122
struct Label {
    title: str,
}

fn make(): Label {
    let owner = String.from("live")
    Label { title: owner.as_str() }
}

fn main() {
    println(make().title)
}
```

To fix a conflict, in this order: use the holder for the last time before the
change; narrow what it borrows (one field, not the whole struct); then own the
data. Do not reach for `Shared` or a clone just to silence the checker.

### Borrow or Own?

| Store a view when | Store an owned value when |
| --- | --- |
| the holder is short-lived and works on input somebody else owns: lexers, parsers, cursors, writers, request contexts, indexes over a text | the holder outlives the input: application state, caches, configuration, results returned from the function that read the file |
| you build many small pieces of one text | the holder crosses a task, a thread, a channel, or a `Shared` |

A long-lived struct with view fields spreads the borrow to everything that
touches it. When in doubt for state, own; for processing, borrow.

## Lexers, Parsers, and Other Cursors

Keep the source in the cursor. The pieces it returns borrow the **text**, not
the cursor, so they can be collected while the cursor moves on:

```carrot
struct Lexer {
    src: str,
    pos: usize,
}

Lexer {
    fn new(src: str): Lexer {
        Lexer { src, pos: 0 }
    }

    fn next_word(&mut self): Option<str> {
        let rest = self.src[self.pos..self.src.len()].trim_start()
        if rest.is_empty() {
            return Option.None
        }
        let start = self.src.len() - rest.len()
        self.pos = match rest.find_str(" ") {
            Option.Some(i) => start + i,
            Option.None => self.src.len(),
        }
        Option.Some(self.src[start..self.pos])
    }
}

fn main() {
    let text = String.from("let  x = 1")
    let mut lexer = Lexer.new(text)
    let mut words = List<str>.new()
    while let Option.Some(word) = lexer.next_word() {
        words.push(word)
    }
    println("{words:?}")
}
```

If positions must survive the input (a syntax tree kept after the text is
edited, or a diagnostic sent to another task), store spans or `List` indices:
`struct Span: Copy, Clone { start: usize, end: usize }`. They borrow nothing.
A graph or a tree with parent links also uses indices into a `List`: a struct
cannot hold references into its own fields.

Generic holders work the same way: `LangSpec<str>` carries views and
`LangSpec<String>` owns its text. Use the generic only when you need both forms.

## Closures: Borrowing and Owning

A closure that is only called locally, or passed to a generic `Fn`/`FnMut`
parameter, **borrows** what it captures. If any use in the function needs to own
it (storing it in a field, returning it, `task.spawn`, `thread.spawn`), the
closure **moves** its captures where it is written. There is no `move` keyword.
A `Copy` value that is only read is copied; one that is **written** moves.

```carrot
struct Hook {
    label: String,
    run: Fn(i32): i32 + Send,
}

fn main() {
    let offset = 40
    let hook = Hook { label: String.from("add"), run: |n: i32| n + offset }
    println("{hook.label} {(hook.run)(2)} {offset}")

    // Return the result instead of writing a captured variable.
    let mut count = 1
    count = task.spawn(|| count + 1).join()

    // A scoped task may borrow and change a local.
    let mut total = 0
    task.scope(|s| {
        s.spawn(|| { total += count })
    })
    println("{count} {total}")
}
```

Call a closure in a field with parentheses: `(hook.run)(2)`. Add `+ Send` (and
`+ Sync` for a shared `Fn`) to the field's type when it crosses threads; a plain
`Fn()` loses that proof.

## Heap and Shared Ownership

```carrot
enum Tree {
    Leaf(i32)
    Node { left: Heap<Tree>, right: Heap<Tree> }
}

fn sum(t: &Tree): i32 {
    match *t {
        Tree.Leaf(v) => v,
        Tree.Node { left, right } => sum(&*left) + sum(&*right),
    }
}

fn main() {
    let t = Tree.Node {
        left: Heap.new(Tree.Leaf(2)),
        right: Heap.new(Tree.Leaf(3)),
    }
    println("sum: {sum(&t)}")

    let shared = Shared.new(String.from("hello"))
    let alias = shared.clone()
    println("{alias.get()} (refs: {shared.strong_count()})")
}
```

## Sharing Immutable Config and Rule Sets

Give each worker an owned clone of a `Shared<List<IgnoreRule>>` handle. Cloning
the handle increments an atomic reference count and reuses the list and its
strings. The payload must implement both `Send` and `Sync` to share a
`Shared<T>` across tasks or threads.

For directory-local additions, copy on write explicitly. Clone the list with
`(*shared.get()).clone()`, append the new rules, then wrap the new list in `Shared`.
Jobs that inherit their parent's rules only need the handle clone.

```carrot
struct IgnoreRule : Clone {
    pattern: String,
}

fn with_rule(parent: &Shared<List<IgnoreRule>>, pattern: str): Shared<List<IgnoreRule>> {
    let mut rules = (*parent.get()).clone()
    rules.push(IgnoreRule { pattern: pattern.to_string() })
    Shared.new(rules)
}

test "workers share inherited rules and can extend them locally" {
    let defaults = Shared.new(List<IgnoreRule>.new())
    let parent = with_rule(&defaults, "target")

    let inherited = parent.clone()
    let worker = thread.spawn(|| {
        let child = with_rule(&inherited, "build")
        child.get().len()
    })

    assert_eq(worker.join(), 2)?
    assert_eq(parent.get().len(), 1)?
    assert(defaults.get().is_empty())?
}
```

## Common Borrow & Move Diagnostics

| Code | Meaning | Idiomatic Fix |
| --- | --- | --- |
| `E0001` | Syntax error; at edition 2027 also a `mut` parameter | Delete `mut`; rebind with `let mut x = x` |
| `E0002` | Unknown name; at edition 2027 also `own` on a parameter | Delete `own`: `x: T` already owns its argument |
| `E0003` | A `&` is missing or extra at a call site (one of many type mismatches) | Write the argument as the parameter takes it: `x`, `&x`, or `&mut x`; a loop variable over `.iter()` usually needs `&x` |
| `E0100` | Use of moved value | `.clone()` before the move, or have the callee take `&T` |
| `E0101` | Move out of borrowed content (also a non-`Copy` enum used inside a closure) | Return `.clone()`, take the parameter by value (`x: T`), or derive `Copy` on a small enum |
| `E0103` | Partial move out of a `Drop` type | Move the whole value or `.clone()` the field |
| `E0104` | Value moved in a previous loop iteration (also by a closure built in the loop) | Borrow instead of moving, or `.clone()` inside the loop |
| `E0110` | Exclusivity violation (a `&mut` arg aliases another arg) | Copy/clone one argument or split into separate steps |
| `E0111` | The source changes or moves while a reference, or a struct holding one, is still used | Finish using the holder first, or own the data |
| `E0113` | Mutable use of an immutable binding | Change `let x` to `let mut x` |
| `E0120` | A view in storage that must own its data: `Shared`, a channel, a `: C` struct, an `any` box | Store an owned `String`, `List<T>`, or `Heap<T>` (an ordinary struct, enum, or collection may hold the view) |
| `E0122` | A returned view, or a struct holding one, points to a local or an owned parameter | Return an owned value, or borrow the parameter (`&T`) |
| `E0123` | A view outlives its source: a temporary (`let t = make().trim()`), an inner block, or a callback's argument | Bind the owner first (`let s = make()`, then `s.trim()`), or own the result (`.to_string()`) |
| `E0161` | An unsafe operation outside `unsafe` (a C call, a `static mut`) | Wrap the smallest expression in `unsafe { ... }` |
| `E0171` | A closure that borrows is used where it must own its captures (`thread.spawn` with a borrowed capture) or returns a view | Capture owned data or a `Shared` clone; return an owned value |

Run `carrot explain <CODE>` for the full specification of any diagnostic.

## Error Handling (`Option`, `Result`, `error enum`, `AnyError`)

- **No null, no exceptions.** Use `Option<T>` (`Option.Some(v)`, `Option.None`)
  and `Result<T, E>` (`Result.Ok(v)`, `Result.Err(e)`).
- **`Result<T>`** (one type argument) is shorthand for `Result<T, AnyError>`.
- **`?`** propagates `Option.None` or `Result.Err` (and converts errors via
  `From`).
- **`.context("msg")`** wraps an error into `AnyError` with a context message.
- **`orelse`** provides a fallback value for `Option` or `Result`.

```carrot
error enum AppError {
    Missing(String) "missing key: {0}"
    Parse(ParseIntError) from "invalid integer: {0}"
}

fn parse_port(raw: str): Result<i32, AppError> {
    if raw.len() == 0 {
        return Result.Err(AppError.Missing(String.from("port")))
    }
    let port = i32.parse(raw)?
    Result.Ok(port)
}

fn load_port(raw: str): Result<i32> {
    let port = parse_port(raw).context("reading server config")?
    Result.Ok(port)
}

fn main() {
    let fallback = i32.parse("bad") orelse 8080
    println("fallback: {fallback}")
    match load_port("abc") {
        Result.Ok(p) => println("port: {p}"),
        Result.Err(e) => println("error: {e}"),
    }
}
```

### `main` Returning `Result`, and the Combinators

`main(): Result<()>` lets `?` propagate to the top: the error (with every
`.context(...)` layer, outermost first) goes to standard error and the program
exits with a failure status. `ok_or` turns a missing `Option` into an error:

```carrot
error enum ConfigError {
    Missing(String) "missing setting: {0}",
    BadPort(ParseIntError) from "bad port: {0}",
}

fn port_from(raw: Option<String>): Result<u16, ConfigError> {
    let text = raw.ok_or(ConfigError.Missing(String.from("PORT")))?
    let port = u16.parse(text.as_str())?
    Result.Ok(port)
}

fn main(): Result<()> {
    let port = port_from(env.get("APP_PORT")).context("reading the configuration")
    match port {
        Result.Ok(p) => println("port {p}"),
        Result.Err(e) => eprintln("error: {e}"),
    }
    let fallback = port_from(Option.Some(String.from("8080")))?
    println("fallback {fallback}")
    Result.Ok(())
}
```

`Option` has `map`, `and_then`, `filter`, `unwrap_or`, `unwrap_or_else`,
`map_or`, `ok_or`, `is_some_and`, and `take`; `Result` has `map`, `map_err`,
`and_then`, `unwrap_or`, `ok`, and `err`. These consume the value, so a closure
over `Option<&T>` (from `list.first()` or `map.get(&k)`) receives `&T`: write
`.map(|s: &String|: String { (*s).clone() })`. There is no `Option.as_ref` or
`Option.copied`; use `match` or a `map` that dereferences (`*x`).
