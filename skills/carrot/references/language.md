# Language Features Beyond the Basics

Patterns, target typing, default arguments, extension methods, operators,
generics, compile-time code, and reflection. Guide:
[language docs](https://ricardomilos7.github.io/carrot/).

## Control Flow and Patterns

`if`, `match`, `loop`, and blocks are expressions. Conditions take no
parentheses and must be `bool`. Labels are written `'name:`.

```carrot
enum Shape {
    Circle(f64),
    Rect { w: f64, h: f64 },
    Dot,
}

fn area(s: &Shape): f64 {
    match *s {
        Shape.Circle(r) => 3.14 * r * r,
        Shape.Rect { w, h } => w * h,
        Shape.Dot => 0.0,
    }
}

fn kind(n: i32): str {
    match n {
        0 => "zero",
        1 | 2 | 3 => "small",
        4..=9 => "medium",
        k if k < 0 => "negative",
        _ => "large",
    }
}

fn ends(xs: [i32]): i32 {
    match xs {
        [] => 0,
        [only] => only,
        [first, .., last] => first + last,
    }
}

fn double(value: Option<i32>): i32 {
    let Option.Some(n) = value else { return 0 }
    n * 2
}

fn main() {
    println("{area(&Shape.Rect { w: 2.0, h: 3.0 })} {area(&Shape.Circle(1.0))} {area(&Shape.Dot)}")
    println("{kind(2)} {kind(7)} {kind(-1)} {ends([1, 2, 3][0..3])} {double(Option.Some(4))}")
    let found = 'outer: loop {
        for i in 0..10 {
            if i * i > 50 {
                break 'outer i
            }
        }
    }
    println("{found}")
}
```

- A `match` must be exhaustive. Prefer naming every variant of your own enum
  over `_`, so that a new variant is a compile-time error where it matters.
- `let ... else` must leave the block (`return`, `break`, `continue`, or a panic).
- Matching through a reference is `match *r`; the bindings are views of the
  matched value unless the part is `Copy`.

## Leaving Out the Type Name

A leading dot means "the type this place expects". It works for an annotated
`let`, an argument, a return value, a field, and an assignment. It does not work
beside `==` or as the start of a method chain.

```carrot
enum Color: Copy, Eq {
    Red,
    Green,
}

struct Point: Clone, Debug, Default {
    x: i32,
    y: i32,
}

fn origin(): Point {
    .{ x: 0, y: 0 }
}

fn main() {
    let names: List<String> = .new()
    let favorite: Color = .Green
    let moved = Point { x: 5, ..origin() }
    println("{names.len()} {favorite == Color.Green} {moved:?}")
}
```

## Default and Named Arguments

```carrot
fn connect(host: str, port: u16 = 8080, tls: bool = false): String {
    "{host}:{port} tls={tls}"
}

fn main() {
    println(connect("localhost"))
    println(connect("localhost", tls: true))
}
```

Positional arguments come first; after one named argument, every later one is
named. Defaults are evaluated once, at compile time.

## Numbers

- A literal has no suffix: write `5 as u8`, or annotate the place.
- Lengths and indexes are `usize`; mixing integer types needs `as`.
- Overflow panics in a debug build and wraps in a release build. Say what you
  mean with `checked_add` (an `Option`), `wrapping_add`, or `saturating_add`.
- `as` between numbers truncates or extends and never fails.

## Extension Methods and Operators

`fn Type.name(self, ...)` adds a method to any type, visible in the declaring
module and in modules that import it. Operators are interfaces: `Add`, `Sub`,
`Mul`, `Neg`, `Index`, and so on.

```carrot
struct Meters: Copy, Clone, Debug {
    value: i32,
}

Meters: Add {
    fn add(&self, other: &Meters): Meters {
        Meters { value: self.value + other.value }
    }
}

fn i32.meters(self): Meters {
    Meters { value: self }
}

fn main() {
    let mut total = 3.meters() + 4.meters()
    total += 1.meters()
    println("{total:?}")
}
```

## Printing Your Own Types

Derive `Debug` for `{x:?}`. Implement `Display` for `{x}`:

```carrot
struct Version {
    major: u32,
    minor: u32,
}

Version: Display {
    fn fmt(&self, f: &mut Formatter) {
        f.write_str("v{self.major}.{self.minor}")
    }
}

fn main() {
    println("{Version { major: 0, minor: 12 }}")
}
```

## Generics and Interfaces

- Bounds go after a colon (`<T: Shape + Clone>`) or in a `where` clause.
- Type arguments follow the name directly, with no turbofish:
  `parse_all<i32>(text)`, `List<i32>.new()`.
- `impl I` in a return type hides one concrete type. `any I` holds different
  types behind one interface (a heap box, dynamic dispatch).
- Interfaces can have default methods, associated types, and associated
  constants. An interface whose methods all have default bodies can be derived
  by listing it after `:`.
- Implementations are explicit: `Type: Interface { ... }`.

```carrot
interface Named {
    fn name(&self): String

    fn greet(&self): String {
        "hi {self.name()}"
    }
}

struct Dog {
    label: String,
}

Dog: Named {
    fn name(&self): String {
        self.label.clone()
    }
}

struct Stack<T> {
    items: List<T>,
}

Stack<T> {
    fn new(): Stack<T> {
        Stack { items: List<T>.new() }
    }

    fn push(&mut self, item: T) {
        self.items.push(item)
    }

    fn peek(&self): Option<&T> {
        self.items.last()
    }
}

fn greet_all<T>(all: [T]) where T: Named {
    for one in all {
        println(one.greet())
    }
}

fn main() {
    let mut dogs = Stack<Dog>.new()
    dogs.push(Dog { label: String.from("rex") })
    greet_all(dogs.items.as_slice())
    if let Option.Some(top) = dogs.peek() {
        println(top.name())
    }
}
```

## Compile-Time Code

There are no macros and no `comptime` keyword. A `const` initializer runs in the
compiler and may call ordinary pure functions. An `if` whose condition uses only
constants, `target`, `build`, or `features` keeps one branch; both branches are
still type-checked. `const assert` fails the build. `embed("file")` reads a file.

```carrot
fn squares(): [u32; 8] {
    let mut table = [0 as u32; 8]
    for i in 0..8 {
        table[i as usize] = (i * i) as u32
    }
    table
}

const SQUARES: [u32; 8] = squares()
const assert(SQUARES[7] == 49)

fn separator(): str {
    if target.os == target.Os.Windows { "\\" } else { "/" }
}

fn main() {
    println("{SQUARES[3]} {separator().len()} debug={build.debug}")
}
```

`static NAME: T = ...` is one read-only global of plain data. A `static mut`
needs `unsafe` for every access and cannot be borrowed (`E0304`); prefer passing
a `Shared<Mutex<T>>` or an atomic.

## Reflection and Annotations

`Type.fields`, `Type.variants`, and `Type.methods` list a type's parts. A `for`
written directly over one is unrolled at compile time, so `x.{f.name}` reads the
field and `f.Type` is its type. An `annotation` declares typed metadata, read
with `has<A>()` and `get<A>()`. This is how `args`, `db`, and `turnip` work.

```carrot
annotation column on field {
    name: str,
}

struct User {
    #[column("user_id")] id: i32,
    email: String,
}

User {
    fn label(&self): String {
        "{self.id}"
    }
}

fn describe<T>(x: &T): List<String> {
    let mut out = List<String>.new()
    for f in T.fields {
        if implements<f.Type, Display>() {
            let key = match f.get<column>() {
                Option.Some(c) => String.from(c.name),
                Option.None => String.from(f.name),
            }
            out.push(format("{}={}", key, x.{f.name}))
        }
    }
    out
}

fn main() {
    let user = User { id: 7, email: String.from("a@example.test") }
    println(describe(&user).join(", "))
    for m in User.methods {
        println("{} takes {} parameters", m.name, m.arity)
    }
}
```
