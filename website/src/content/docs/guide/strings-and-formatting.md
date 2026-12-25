---
title: Strings and formatting
description: String and str, building text, interpolation, format specifiers, and printing.
---

Carrot has two text types. A `String` owns its characters and can grow. A `str` is a read-only view of text that lives
somewhere else, such as a string literal or a `String` owned by someone else.

```carrot
fn shout(text: str): String {
    let mut out = String.from(text)
    out.push_str("!")
    out
}

fn main() {
    let owned = String.from("hi")
    println(shout(owned))
    println(shout("lit"))
}
```

A function that only reads text takes a `str`. A `String` is passed to it as is, because a `String` can be viewed as a
`str` without copying. A literal such as `"lit"` is a `str`.

Small owned strings can keep their UTF-8 bytes directly in the owner: up to 23 bytes on 64-bit targets
or 11 on 32-bit targets. Beyond that, the same type grows onto the heap. This is measured in **bytes**,
not characters, and is not an ABI to reproduce in C. `as_str()` borrows without copying either way;
finish using that view before you mutate or move its owner. For a NUL-terminated pointer to pass to C,
use an owned `CString` for the duration of the call instead of treating a `String` as a C buffer.

## Building text

| To | Use |
| --- | --- |
| Make a `String` from a `str` | `String.from(text)` |
| Make an empty `String` | `String.new()` |
| Add text to the end | `s.push_str(text)`, or `s.push(c)` for one `char` |
| Get a view for reading | `s.as_str()` |
| Measure | `s.len()` (in bytes, for UTF-8 text) |
| Trim, change case | `s.trim()`, `s.to_lowercase()`, `s.to_uppercase()`, `s.make_ascii_lowercase()` |
| Split | `s.split(",")`, `s.split_whitespace()`, `s.lines()` (lazy iterators of `str` views; `.collect<List<String>>()` for owned strings) |
| Look at characters | `s.chars()`, a lazy iterator over the characters (`to_char_list()` for a list) |
| Test | `s.contains("x")`, `s.starts_with("x")` |

```carrot
fn main() {
    let text = "  alpha, beta, gamma  "
    for part in text.trim().split(", ") {
        println("[{part}]")
    }
    let mut line = String.new()
    line.push_str("count: ")
    line.push_str(3.to_string())
    println(line)
}
```

A `String` and a `str` compare directly, in either order, with `==`, `!=`, `<`, `<=`, `>`, and `>=`. The comparison is by
the bytes of the text:

```carrot
fn main() {
    let name = String.from("ana")
    if name == "ana" {
        println("found ana")
    }
    if name < "bob" {
        println("ana sorts before bob")
    }
}
```

Two `String` values, or two `str` values, compare the same way. Other pairs of different types do not compare.

To join text, `String + str` returns a new `String` that holds both. Both operands stay usable:

```carrot
fn main() {
    let first = String.from("Carrot")
    let greeting = first + " language"
    println("{greeting} and {first}")
}
```

`str + str` and `String + String` are errors. For two `String` values, write `s + t.as_str()`. `+=` is not available for
text; use `push_str`.

Slicing a string with `s[a..b]` panics when an end falls inside a multi-byte character. `s.get(a, b)` returns `Option.None` in
that case instead.

## Interpolation

A string literal can contain `{...}`. Each hole is an expression, and its value is written into the string. A literal with at
least one hole is a `String`; a literal with no hole is a `str`:

```carrot
fn main() {
    let name = "Carrot"
    let version = 2
    println("Hello, {name} version {version + 1}!")
    println("{name.len()} letters")
}
```

Write `{{` and `}}` for literal braces. A hole can call functions and methods. The compiler checks every hole, so a name that
does not exist is an error, not an empty string at run time.

## Format specifiers

After a colon inside a hole, a specifier controls how the value is written:

```carrot
fn main() {
    let price = 3.14159
    let n = 42
    let code = 255
    let bits = 5
    let sign = -3
    println("[{price:.2}]")
    println("[{n:>6}] [{n:<6}] [{n:^6}]")
    println("[{n:06}] [{code:x}] [{bits:b}]")
    println("[{sign:+}]")
}
```

| Specifier | Effect |
| --- | --- |
| `:.2` | Two digits after the decimal point (floats), or at most two characters (text) |
| `:>6`, `:<6`, `:^6` | Right, left, or center alignment in a field six characters wide |
| `:06` | Pad a number with zeros to six characters |
| `:+` | Show the sign of a number, even when it is positive |
| `:x`, `:X`, `:o`, `:b` | Hexadecimal, upper-case hexadecimal, octal, and binary for integers |
| `:#x`, `:#b` | The same, with the `0x` or `0b` prefix |
| `:?` | The debug form, which quotes strings and shows structure |

The compiler rejects a specifier that does not make sense for the value, such as hexadecimal for a `str`.

## Printing

| Function | Writes to | Newline |
| --- | --- | --- |
| `print(...)` | standard output | no |
| `println(...)` | standard output | yes |
| `eprint(...)`, `eprintln(...)` | standard error | no, yes |
| `format(...)` | a new `String`, and prints nothing | no |

```carrot
fn main() {
    let label = format("{:>4}|{:<4}|", 1, 2)
    println(label)
    println("{:?} is a debug string", "quoted")
}
```

Use `{:?}` to see a value the way the compiler sees it. Many standard types, and any type that derives `Debug`, have a debug
form:

```carrot
struct Point: Debug {
    x: i32
    y: i32
}

fn main() {
    let p = Point { x: 1, y: -2 }
    println("{p:?}")
}
```

To control how your own type prints with `{}`, implement the `Display` interface. Its `fmt` method writes into a
`Formatter` with `write_str`:

```carrot
struct Point {
    x: i32
    y: i32
}

Point: Display {
    fn fmt(&self, f: &mut Formatter) {
        f.write_str("<{self.x}, {self.y}>")
    }
}

fn main() {
    println("point {Point { x: 3, y: 4 }}")
}
```

## Reporting output errors

Use `stdout()` when the caller needs to know whether a report reached its destination.
`print` and `println` are best effort. A buffered write may succeed and the final
`flush` may report `IoErrorKind.BrokenPipe` (for example, when a pipeline's reader exits).

```carrot
fn write_report(): Result<(), IoError> {
    let mut out = stdout()
    out.write_all("Résultat: 日本語\n".as_bytes())?
    out.flush()
}
```

A Windows console displays UTF-8 text without changing its code page. Redirection to
a file or pipe preserves the original bytes, including NUL and non-UTF-8 binary data.
Standard error follows the same console/redirection rule but is unbuffered.

Standard output collects small writes in a 64 KiB buffer. Data at least that large is not copied:
the buffered bytes go out first, then the data in one write. For blocks larger than 64 KiB, wrap
`stdout()` in a `BufWriter` with the capacity you want:

```carrot
use std.rw.{BufWriter, Write}

fn write_numbers(): Result<(), IoError> {
    let mut out = BufWriter.with_capacity(1048576, stdout())
    for i in 0..100000 {
        out.write_line("{i}")?
    }
    out.flush()
}
```

`print` does not use that buffer, so call `out.flush()` before printing with it again.

## Inspecting strings in a Windows debug build

Build with `carrot build -g` on MSVC. In Visual Studio or WinDbg, the embedded Natvis formatter
shows the UTF-8 text of an owning `String` whether it fits inline or lives on the heap. Expand the
value to see its logical byte length and capacity; the raw three-word storage is not always a pointer,
length and capacity.
