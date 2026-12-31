# Serialization

Stage 3's serialization framework (issues #297, #298, #299, and #300). This page settles the data model a format sees, the two
sides (`Serialize`/`Deserialize` and the format-side `Serializer`/`Deserializer`), the error type and its path, the
zero-copy story, and the compiler-generated derives. The framework core is ordinary Carrot in `std/src/serialize.ct`;
the format packages (json, toml, csv, yaml, xml) are ordinary packages under `packages/` that implement only the
format side.

The rule IDs are SER1-SER16, by the convention of the other stage pages. The tests are in `tests/s3_serialize/`. The
`Serialize`/`Deserialize` derives are specified and implemented here (SER12). The rest of the page is true of the
code in `std/src/serialize.ct` today.

## SER1. The data model

A format sees one of twelve shapes. They are the whole vocabulary; there is no generic "value" tree and no schema
object.

| Shape | Data |
| --- | --- |
| unit | nothing |
| bool | `false` or `true` |
| signed integer | the value, and the width it was written with (i8, i16, i32, i64, or isize) |
| unsigned integer | the value, and the width (u8, u16, u32, u64, or usize) |
| float | the value, and the precision (f32 or f64) |
| char | one Unicode scalar value |
| string | a run of UTF-8 text |
| bytes | a run of bytes |
| sequence | a length and that many values, in order |
| map | a length and that many `(String, value)` entries, in order |
| struct | a type name, a length, and that many `(String, value)` fields, in order |
| enum variant | a type name, a variant name, the variant's declaration index, and a payload of zero or more values, in order |

The width is part of the call, not of a single "integer" shape, so a binary format can write an `i32` in four bytes
and a JSON format can write every integer as a JSON number. A format may reject a shape or a width it cannot
represent and report it as a `DeError` (SER9); the framework does not force every shape on every format.

A variant's payload is a sequence of values. A unit variant has an empty payload, a tuple (newtype) variant has one or
more values, and a struct variant's fields are written **positionally in declaration order** (their names are not
part of the payload in v1; named variant fields are deferred, SER16). The declaration index is the variant's position
in the `enum` declaration, from 0; it is metadata a format such as a binary encoding may use.

## SER2. Which Carrot type is which shape

| Carrot type | Shape |
| --- | --- |
| `()` | unit |
| `bool` | bool |
| `i8`, `i16`, `i32`, `i64`, `isize` | signed integer, at that width |
| `u8`, `u16`, `u32`, `u64`, `usize` | unsigned integer, at that width |
| `f32`, `f64` | float, at that precision |
| `char` | char |
| `str`, `String` | string |
| `List<u8>` (and `[u8]` as a view argument) | bytes |
| `List<T>` for any other `T` | sequence |
| `Set<T>` | sequence in unspecified iteration order; duplicate values are a decode error |
| `Map<String, V>` | map |
| a struct | struct |
| an enum | enum variant |
| `Option<T>` | enum variant: type `Option`, `Option.Some` (index 0) with one payload value, `Option.None` (index 1) with none |
| `Result<T, E>` | enum variant: type `Result`, `Result.Ok` (index 0) with one payload value, `Result.Err` (index 1) with one |
| a tuple `(A, B)`, `(A, B, C)`, `(A, B, C, D)` | sequence of its parts, in order |
| an array `[T; N]` | sequence of its `N` elements, in order; also `[u8; N]`, which is not bytes |
| a reference or slice (`&T`, `&mut T`, `[T]`) | not serializable (E0120 at a derive; a hand-written impl cannot name it in a field) |
| `any I`, a closure, `Heap<T>` | not serializable in v1 (SER16) |
| `Map<K, V>` where `K` is not `String` | rejected when the impl is written (SER7) |

The mapping is a property of the type's implementation, not of the shape vocabulary: a type that is not in this table
participates by implementing `Serialize`/`Deserialize` by hand (SER12). Every type in the table above, except a
reference, a slice, `Heap<T>`, and an `any` type, implements both interfaces without an impl block, when its
parts do (SER14), with one exception: `str` implements `Serialize` only, because a reader returns an owned `String`. A struct or enum does not: it has an impl block or a derive. An impl block selects the shape by
calling the matching helper (SER14), and a derived impl calls the scalar helpers directly and writes the container
shapes out itself (SER12). A format may narrow the mapping: JSON has no
integer width (every integer is one JSON number) and no char (a char is a one-character JSON string); TOML has no unit
and no top-level scalar; CSV has only flat records of scalars (`packages/csv/README.md` has its rules, including the
incremental `StreamReader` over a `Read`). Those choices belong to the format package and are
reported as a `DeError` when a value cannot be written. The in-memory CSV reader and writer may both opt in to
`use_blank_single_nulls()`: a blank one-column record represents null
and a quoted empty field represents empty text. The default dialect and
the streaming reader still skip blank records. The CSV package's opt-in
parallel batch helpers (`to_string_par`, `from_str_par` and their `_with`
forms) preserve serial output, record order, and every serial `DeError`'s
line, column, record index, and field path.

`Set<T>` decodes each element through the ordinary sequence reader directly into
the default-allocated set. A duplicate is rejected at its zero-based index;
the decoder's usual sequence and element limits still apply. Sets with any
allocator can be written. For stable ordering, sort the elements in a `List`
and serialize that list, rather than relying on hash-table iteration order.

## SER3. The two sides

`std.serialize` declares the user-facing interfaces:

```
interface Serialize {
    fn serialize<S: Serializer>(&self, s: &mut S): Result<(), DeError>
}

interface Deserialize {
    fn deserialize<D: Deserializer>(d: &mut D): Result<Self, DeError>
}
```

`Serialize::serialize` borrows the value (`self`) and borrows the serializer exclusively for the call (`mut s`). It
writes exactly one value and returns `Result.Ok(())`. `Deserialize::deserialize` is an associated function: an impl block for
`T` returns `Result<T, DeError>`, and a call is written `T.deserialize(&mut d)`. Both methods are generic over the
format type, so dispatch is static and a format is monomorphized like any other generic argument. The interfaces are
ordinary `std` interfaces; a user or a package writes an impl block by hand, and the compiler generates one for a
type that derives the interface (SER12). The built-in types implement the interfaces without a block (SER14).

A generic type adds one bound per type parameter, as every derive does:

```
Syslog<T>: Serialize where T: Serialize { ... }
Syslog<T>: Deserialize where T: Deserialize { ... }
```

## SER4. `Serializer`: how a format writes

A format implements `Serializer`. Every method takes `&mut self` (the format is state) and returns `Result<(), DeError>`.

```
interface Serializer {
    fn serialize_unit(&mut self): Result<(), DeError>
    fn serialize_bool(&mut self, value: bool): Result<(), DeError>

    fn serialize_i8(&mut self, value: i8): Result<(), DeError>
    fn serialize_i16(&mut self, value: i16): Result<(), DeError>
    fn serialize_i32(&mut self, value: i32): Result<(), DeError>
    fn serialize_i64(&mut self, value: i64): Result<(), DeError>
    fn serialize_isize(&mut self, value: isize): Result<(), DeError>

    fn serialize_u8(&mut self, value: u8): Result<(), DeError>
    fn serialize_u16(&mut self, value: u16): Result<(), DeError>
    fn serialize_u32(&mut self, value: u32): Result<(), DeError>
    fn serialize_u64(&mut self, value: u64): Result<(), DeError>
    fn serialize_usize(&mut self, value: usize): Result<(), DeError>

    fn serialize_f32(&mut self, value: f32): Result<(), DeError>
    fn serialize_f64(&mut self, value: f64): Result<(), DeError>

    fn serialize_char(&mut self, value: char): Result<(), DeError>
    fn serialize_str(&mut self, value: str): Result<(), DeError>
    fn serialize_bytes(&mut self, value: [u8]): Result<(), DeError>

    fn begin_seq(&mut self, len: usize): Result<(), DeError>
    fn end_seq(&mut self): Result<(), DeError>

    fn begin_map(&mut self, len: usize): Result<(), DeError>
    fn map_key(&mut self, key: str): Result<(), DeError>
    fn end_map(&mut self): Result<(), DeError>

    fn begin_struct(&mut self, name: str, len: usize): Result<(), DeError>
    fn struct_field(&mut self, name: str): Result<(), DeError>
    fn end_struct(&mut self): Result<(), DeError>

    fn begin_variant(
        &mut self,
        type_name: str,
        variant: str,
        index: usize,
        arity: usize): Result<(), DeError>
    fn end_variant(&mut self, arity: usize): Result<(), DeError>
}
```

- A scalar method writes exactly one value. A sequence is `begin_seq(len)`, then one `serialize`-call per element,
  then `end_seq()`. A map is `begin_map(len)`, then for each entry `map_key(key)` followed by the value's
  `serialize`, then `end_map()`. A struct is `begin_struct(name, len)`, then for each field `struct_field(name)`
  followed by the value's `serialize`, then `end_struct()`.
- A variant is `begin_variant(type_name, variant, index, arity)`, then `arity` payload values, then
  `end_variant(arity)`. `arity` is `0` for a unit variant.
- `len` and `arity` are exact. A format that writes a length prefix uses them; a format that does not (JSON, the
  test format) ignores them. An implementation that writes a different number of elements than it announced is a
  bug in that implementation; the framework does not check it.
- The methods must be called in the structure above. In particular `map_key` comes immediately before the value it
  names and `struct_field` immediately before the field's value. The test format's writer checks this and reports a
  `DeError` for a violation; other formats may rely on it.

## SER5. `Deserializer`: how a format reads

A format implements `Deserializer`. The data type drives the parse: it asks the deserializer for the next token and
builds itself. Every method takes `&mut self` and returns a `Result`.

```
interface Deserializer {
    fn deserialize_unit(&mut self): Result<(), DeError>
    fn deserialize_bool(&mut self): Result<bool, DeError>

    fn deserialize_i8(&mut self): Result<i8, DeError>
    fn deserialize_i16(&mut self): Result<i16, DeError>
    fn deserialize_i32(&mut self): Result<i32, DeError>
    fn deserialize_i64(&mut self): Result<i64, DeError>
    fn deserialize_isize(&mut self): Result<isize, DeError>

    fn deserialize_u8(&mut self): Result<u8, DeError>
    fn deserialize_u16(&mut self): Result<u16, DeError>
    fn deserialize_u32(&mut self): Result<u32, DeError>
    fn deserialize_u64(&mut self): Result<u64, DeError>
    fn deserialize_usize(&mut self): Result<usize, DeError>

    fn deserialize_f32(&mut self): Result<f32, DeError>
    fn deserialize_f64(&mut self): Result<f64, DeError>

    fn deserialize_char(&mut self): Result<char, DeError>
    fn deserialize_str(&mut self): Result<String, DeError>
    fn deserialize_bytes(&mut self): Result<List<u8>, DeError>

    fn begin_seq(&mut self): Result<(), DeError>
    fn has_next_seq_element(&mut self): Result<bool, DeError>
    fn end_seq(&mut self): Result<(), DeError>

    fn begin_map(&mut self): Result<(), DeError>
    fn has_next_map_entry(&mut self): Result<bool, DeError>
    fn map_key(&mut self): Result<String, DeError>
    fn end_map(&mut self): Result<(), DeError>

    fn begin_struct(&mut self, name: str): Result<(), DeError>
    fn has_next_field(&mut self): Result<bool, DeError>
    fn field_name(&mut self): Result<String, DeError>
    fn end_struct(&mut self): Result<(), DeError>

    fn begin_enum(&mut self, name: str): Result<(), DeError>
    fn variant_name(&mut self): Result<String, DeError>
    fn begin_variant_payload(&mut self, arity: usize): Result<(), DeError>
    fn variant_payload_field(&mut self, index: usize): Result<(), DeError>
    fn end_variant_payload(&mut self, arity: usize): Result<(), DeError>
}
```

- `begin_seq()` consumes the sequence's opening; `has_next_seq_element()` answers whether another element follows and
  consumes the separator between elements; `end_seq()` consumes the closing. A reader loops
  `while has_next_seq_element()? { element }`. The same shape is used for maps (`begin_map`, `has_next_map_entry`,
  `map_key`, `end_map`) and structs (`begin_struct`, `has_next_field`, `field_name`, `end_struct`).
- `begin_struct(name)` and `begin_enum(name)` are given the expected type name; a self-describing format checks it and
  reports a mismatch, and a format without type names ignores it.
- An enum reader calls `begin_enum(type_name)`, then `variant_name()`, then
  `begin_variant_payload(arity)`, then `variant_payload_field(i)` and one value for each payload index
  `i` from 0 to `arity - 1`, then `end_variant_payload(arity)`. `variant_payload_field(0)` consumes nothing;
  a later index consumes the separator before its value. The writer needs no matching call because it places the
  separator itself.
- A missing value (the input ends, a sequence ends early, a field value is absent) is reported by the method that
  needed it, as a `DeError` with the format's line and column (SER10).
- `fn unknown_field(&self, name: str): DeError` is an extension method with a default. It returns
  `unknown_field(name)` with no position; a format that knows where the field name just read by `field_name()` starts
  overrides it to attach that line and column (SER6, SER10).

The framework provides free functions that wrap each scalar and the built-in containers, so an impl block and the
generated derives call the same code (SER14):

```
fn serialize_bool<S: Serializer>(s: &mut S, value: bool): Result<(), DeError>          // and one per scalar
fn deserialize_bool<D: Deserializer>(d: &mut D): Result<bool, DeError>                 // and one per scalar
fn serialize_list<T: Serialize, S: Serializer>(value: &List<T>, s: &mut S): Result<(), DeError>
fn deserialize_list<T: Deserialize, D: Deserializer>(d: &mut D): Result<List<T>, DeError>
fn serialize_map<V: Serialize, A: Allocator, S: Serializer>(value: &Map<String, V, A>, s: &mut S): Result<(), DeError>
fn deserialize_map<V: Deserialize, D: Deserializer>(d: &mut D): Result<Map<String, V>, DeError>
fn serialize_option<T: Serialize, S: Serializer>(value: &Option<T>, s: &mut S): Result<(), DeError>
fn deserialize_option<T: Deserialize, D: Deserializer>(d: &mut D): Result<Option<T>, DeError>
fn serialize_result<T: Serialize, E: Serialize, S: Serializer>(value: &Result<T, E>, s: &mut S): Result<(), DeError>
fn deserialize_result<T: Deserialize, E: Deserialize, D: Deserializer>(d: &mut D): Result<Result<T, E>, DeError>
fn serialize_tuple2<A: Serialize, B: Serialize, S: Serializer>(value: &(A, B), s: &mut S): Result<(), DeError>
fn deserialize_tuple2<A: Deserialize, B: Deserialize, D: Deserializer>(d: &mut D): Result<(A, B), DeError>
// tuple3 and tuple4 likewise; serialize_bytes and deserialize_bytes exist for the bytes shape
```

## SER6. Structs, fields, and the three field errors

A struct is three calls: `begin_struct(name, len)`, one `struct_field(name)` + value for each field, and
`end_struct()`. The names are the field names as written, and a derived impl writes them in declaration order. There
is no field index in the data model; a format that numbers fields uses its own counter.

A derived reader accepts the fields in **any order**: it reads `field_name()`, matches the name against the
declaration, deserializes the value with the matching field's type, and remembers that the field was seen. After
`has_next_field()` is false it checks that every field was seen. A hand-written impl may do the same or may require
declaration order; nothing in the interface forces either.

A field written `Option<T>` may be left out: a derived reader gives it `Option.None` (issue #2054). A format that writes
`Option.None` by omitting the field, as TOML does, therefore reads back what it wrote, and a format that writes a null
still reads the null. The rule looks at the type as it is written, so it does not see through a type alias. A
`#[default]` on the field or the struct wins over it, and a field with `#[deserialize_with]` or `#[with]` is still
required, because only its reader knows what an absent value means. The fields of a struct variant that is read by name
follow the same rule; a positional payload always has every value.

The three failures have fixed messages and are produced by helpers in `std.serialize`:

| Situation | Message | Helper | Path |
| --- | --- | --- | --- |
| a name that is not a field | `unknown field '<name>'` | `d.unknown_field(name)` (default `unknown_field(name)`) | extended with that field |
| a field that appears twice | `duplicate field '<name>'` | `duplicate_field(name)` | extended with that field |
| a field that never appeared and is not an `Option<T>` | `missing field '<name>'` | `missing_field(name)` | not extended |

The path of an unknown or duplicate field includes the field name, because the name was read. A missing field's path
is the struct's own path: the caller that reads the struct extends the error with the field or index that holds the
struct. A derived reader reports the first violation in input order.

The derived reader asks the format for the unknown-field error with `d.unknown_field(name)`. The default
implementation returns the free `unknown_field(name)` error with no position, so a format without source positions
(or a hand-written impl calling the helper) reports just the message. A format that knows where the field name starts
overrides `Deserializer.unknown_field` and returns `DeError.syntax("unknown field '<name>'", line, column)` at the
first character of the name; JSON does this, so an unknown field there reads
`line L, column C: unknown field '<name>' at <path>`. A duplicate field detected by a format (JSON's reader) likewise
carries the position of the repeated name; a missing field has no field name to point at and stays unpositioned.

## SER7. Sequences, maps, and string keys

A sequence is `begin_seq(len)` / elements / `end_seq()`. A list is written by `serialize_list` and read by
`deserialize_list`; a tuple and an array use the same shape. An element failure is extended with its index
(`DeError.index(i)`), both by `deserialize_list` and by a derived container reader.

A map is `begin_map(len)` / (`map_key(key)`, value) / `end_map()`. **Map keys are `String` in v1.** `map_key` takes a
`str` and the reader returns a `String`, so a format writes the key as a string shape and reads it back as one. An
impl block for a `Map<K, V>` whose `K` is not `String` is rejected when it is checked: the compiler has no
`Serialize` for `K`, and the helper is typed `Map<String, V>`. Other key types (integers, enums, a `Map` of a user
key) are deferred (SER16); a map with a non-string key is not representable in JSON or TOML anyway.

A map value failure is extended with its key (`DeError.key(k)`), both by `deserialize_map` and by a derived container
reader. Map iteration order is unspecified, so a writer that wants deterministic text sorts its keys itself; the
framework does not.

## SER8. Enums and externally tagged variants

The default representation is **externally tagged**: the variant name is the tag and the payload is beside it. An
enum writer calls `begin_variant(type_name, variant, index, arity)`, writes the payload values, and calls
`end_variant(arity)`. A unit variant has `arity` 0. A derived writer uses the variant's declaration order for the
index and writes its fields in declaration order.

An enum reader calls `begin_enum(type_name)`, reads `variant_name()`, then `begin_variant_payload(arity)`, then
`variant_payload_field(i)` and value `i` for each payload index, then `end_variant_payload(arity)`. It matches the
name against the declaration; a name it does not know is
`unknown variant '<name>' of <Type>` (`unknown_variant(type_name, name)`). A payload value failure is extended
with its position and then the variant name. A tuple variant uses its payload index
(`DeError.index(i).variant(name)`), so its payload paths look like `Shape.Circle[0].x`. A struct variant names its
field even though the payload is written positionally (`DeError.field(field).variant(name)`), so a failure in
`D { x: u32 }` is `D.x`, not `D[0]`. `Option` is transparent in paths: its reader adds no `Some` variant segment
and no payload index, so a failure inside an `Option<B>` at field `v` is `v.s`; JSON writes `Some` as the payload
itself and `None` as `null`, so there is no variant name in the text. An unknown `Option` variant name is reported
by `unknown_variant` without extending the path with the name.

Because v1 writes a variant's payload positionally, a struct variant loses its field names in the payload (SER1).
Formats that need named variant fields are deferred (SER16); the error path uses the declaration's field names even
though the payload carries no names.

## SER9. Errors with a path

There is one error type for both sides:

```
struct DeError {
    message: String
    path: String
}
```

`message` is the format's or the data model's description; `path` is the location of the offending value inside the
value being written or read, built from the outside in. `path` is empty when the error is at the value itself.

The operations that extend a path take the error by ownership and return a new one. Each prepends its segment to the
existing path:

| Operation | Segment | Example |
| --- | --- | --- |
| `e.field("port")` | `port` | `port` |
| `e.index(2)` | `[2]` | `[2].port` |
| `e.key("host")` | `["host"]` | `["host"].port` |
| `e.variant("Circle")` | `Circle` | `Circle.x` |

The separator is chosen from the segment being prepended and the existing path: a field or variant name uses `.`
unless the existing path begins with `[`, an index or key adds nothing before a path that already begins with `[`.
Unwinding a value therefore composes to `config.servers[2].port`, `table["host"].name`, and `Shape.Circle[0].x`.
A key containing `"` or `\` is escaped in the path with the same rules as text (SER13), so the path is unambiguous.

The path is attached where the failure is caught, not where it is raised: a reader that reads a field wraps the
error the field produced with `e.field(name)`, a sequence reader wraps with `e.index(i)`, a map reader with
`e.key(k)`, and a variant reader with `e.index(i).variant(name)`. An error that the reader itself raises (a syntax error, a
missing field) is wrapped by its caller the same way. A hand-written impl does the wrapping explicitly; a generated
impl receives the wrapping code (SER12).

`DeError` is an error type: it implements `Display` and the `std.Error` marker, so it boxes into the dynamic `AnyError`
and `?` converts it in a `fn main(): Result<()>`. `Display` writes `message`, then ` at ` and the path when the path
is non-empty:

```
syntax error: expected a number at config.servers[2].port
```

`e.to_string()` is that text. `DeError.new(message)` makes an error with an empty path, and
`DeError.syntax(message, line, column)` makes one whose message starts with `line L, column C: ` (SER10).

## SER10. A format's own syntax errors

A format reports a syntax error of its input with `DeError.syntax(message, line, column)`, which produces the message
`line <line>, column <column>: <message>`. Lines and columns are 1-based; a column counts Unicode scalar values, not
bytes. The format raises the error where it sees the problem, with an empty path, and the enclosing readers attach
the path as they unwind (SER9). The two compose without a second message field:

```
line 1, column 47: expected a number at config.servers[2].port
```

A format that reads bytes rather than text (a binary format) has no line or column; it uses `DeError.new`.

A format that knows where the field name it just read starts reports an unknown field with `DeError.syntax` too,
through its `Deserializer.unknown_field` override (SER6); the line and column are those of the first character of
the name.

## SER11. Zero-copy views

Version 1 produces **owned** values. A struct field cannot be a view (`spec/grammar.md`; E0120), a `List` cannot hold
one, and a function cannot return a view derived from a deserializer it consumed, so a deserialized `String` is a new
`String` and a bytes field is a `List<u8>`. The interfaces reflect that: `deserialize_str` returns `String` and
`deserialize_bytes` returns `List<u8>`, not `str`/`[u8]`.

The places where a borrowed view helps are kept:

- `TextDeserializer.new(text)` copies the input once into the `String` it owns, because the reader is a value that
  outlives the call. `from_text` therefore makes one copy of the input text; the values it builds own their own
  storage.
- `TextDeserializer.remaining(&self): str` exposes the unread part of the input as a `str` view, so a caller that wants
  to inspect or hand off the rest of a document does not copy it.
- A format may expose a `str` accessor on a value it has already read (for example a map value that is known to be a
  string) as an ordinary method on its own type; the framework's interfaces do not carry it.

Deferred: borrowed `&str`/`&[u8]` outputs, `Cow`-like types, `from_bytes` without a copy, and deserializing into a type
whose fields are views. Those need a view type that can live in a struct, which the language does not have.

## SER12. The derives

The interfaces are ordinary `std` interfaces, so a user writes an impl block by hand (SER3). For a type that wants the
standard representation, the compiler generates the two impl blocks, the same way it generates `Debug`
(`spec/derives.md`):

```
struct Server: Serialize, Deserialize {
    host: String
    port: u16
}
enum Shape: Serialize, Deserialize { Circle(f64), Empty }
```

`: Serialize, Deserialize` is a **built-in derive**, not a user `derive` declaration. It must be, because of two
language facts:

- an impl block's type must be a struct or enum of the package (`crates/carrot_sema/src/impls.rs`), so `std` cannot
  write `impl i32: Serialize` or `impl List<T>: Serialize`; the compiler must provide those impls itself (SER14);
- a user `derive` is checked as ordinary Carrot in the module of the applied type, and reflection has no way to
  construct a struct from a compile-time field list (`x.{name}` reads a field, it does not build one). The derive for
  `Deserialize` must synthesize the field reads and the constructor, which only the compiler can do.

The derives are implemented in two places. `serialize` and `deserialize` are flags on `tir::Derives`
(`crates/carrot_tir/src/defs.rs`), read by `BUILTIN_DERIVES` and `parse_derives`
(`crates/carrot_sema/src/derives.rs`). `expand_derives` (`crates/carrot_syntax/src/derive.rs`) generates one impl
block per name as ordinary Carrot source text and parses it with the same parser as a hand-written block, so a derived
impl is indistinguishable from a written one.

The generated impls are:

- `Name<A, B>: Serialize where A: Serialize, B: Serialize`, and the same with `Deserialize`; each type parameter gets
  one bound, and a const parameter gets none.
- `fn serialize<__S: Serializer>(&self, s: &mut __S): Result<(), DeError>` and
  `fn deserialize<__D: Deserializer>(d: &mut __D): Result<Self, DeError>`. The method's format parameter is always
  `__S`/`__D`, never `S`/`D`: the checker currently lets a method's generic parameter shadow an impl parameter of the
  same name, so a field of the type's own `D` parameter would bind the wrong one. Fixing the scoping is a compiler
  change, not a serialization one.
- A struct writer emits `begin_struct(name, N)`, then `struct_field(name)` and the value of each field in declaration
  order, then `end_struct()`.
- An enum writer emits a `match self` with one arm per variant: `begin_variant(type_name, variant, index, arity)`,
  the payload values (a unit variant has none; a struct variant's fields are written positionally in declaration
  order), then `end_variant(arity)`.
- A struct reader holds every field as an `Option<T>` (there is no default value to hold an unread field of any type),
  loops on `has_next_field()`/`field_name()`, reports `duplicate_field(name)` for a repeated name and
  `d.unknown_field(name)` for an unknown one (SER6), calls `end_struct()`, reports `missing_field(name)` for each
  remaining `Option.None` in declaration order (a field of type `Option<T>` takes `Option.None` instead, SER6), and
  builds the value. A field value's error is wrapped with `.field(name)`.
- An enum reader calls `begin_enum(name)` and `variant_name()`, then one branch per variant:
  `begin_variant_payload(arity)`, `variant_payload_field(i)` and value `i`, `end_variant_payload(arity)`, and the
  constructor. A tuple variant's payload value's error is wrapped with `.index(i).variant(name)`; a struct
  variant's with `.field(field).variant(name)`, using the field's deserialized name (SER8); an unknown name is
  `unknown_variant(type_name, name)`. The `Option` reader adds no `.variant("Some")` around its payload error and no
  variant segment to an unknown name (SER8).
- A field's type decides the reader and writer. `bool`, every integer and float width, `char`, `String`, unit, and
  `List<u8>` call their helper (`serialize_i32`, `serialize_str`, `serialize_bytes`, `deserialize_i32`, ...); a type
  path (a user type, a type alias, or a type parameter) calls `value.serialize(&mut s)` or
  `Type.deserialize(&mut d)`. The built-in containers (`List`, `Map<String, V>`, `Option`, `Result`, and tuples of
  2-4) are written out recursively by the generator instead of through the SER14 helpers, because those helpers
  require their element or part type to implement the interface and the compiler does not provide the primitive
  impls yet. The generator issues the same serializer calls and reads the same shapes, so the representation is
  identical; a list element's error is extended with `.index(i)`, a map value's with `.key(k)`, an `Option` payload
  error without a variant segment (SER8), and a fixed-arity sequence consumes the separator its format places
  between values.

The fields' requirement is not checked yet: `check_derives` does not add `Serialize`/`Deserialize` to its requirement
list. The built-in types implement the interfaces now (SER14), so the check can be added without a blocker; the
generated body is correct for every field today because it calls that field's helper directly. That check and the
switch of the container paths back to the SER14 helpers are the next phase. The requirement will then be the same as
`Debug`: a non-generic type's field must implement the interface (E0130 at the field), and a generic type gets one
`where P: Serialize` / `P: Deserialize` per type parameter.

A hand-written impl may do anything the interfaces allow: a different field order, a renamed field, a different
number representation, a map with another key type (when a future interface supports it), or a completely different
representation. The only requirement is that the impl calls the serializer/deserializer methods in the structure of
SER4-SER8.

## SER13. The test format

`std.serialize` also provides a tiny human-readable format, so the framework can be exercised and a failure can be
inspected before a real format exists. It is not a production format and it is not a package: it lives in `std` with
the interfaces. It is also the format the conformance tests use.

```
value    := unit | bool | integer | float | char | string | bytes | sequence | map | struct | variant
unit     := "()"
bool     := "true" | "false"
integer  := ["-"] digit+
float    := integer [ "." digit+ ] [ ("e" | "E") ["+" | "-"] digit+ ]
          | ["+" | "-"] ("inf" | "infinity" | "NaN" | "nan")      // any letter case
char     := "'" { escape | any character but "'" or "\" } "'"
string   := '"' { escape | any character but '"' or "\" } '"'
bytes    := "[" [ u8 { "," u8 } ] "]"                 // the same text as a sequence of u8
sequence := "[" [ value { "," value } ] "]"
map      := "{" [ string ":" value { "," string ":" value } ] "}"
struct   := name "{" [ name ":" value { "," name ":" value } ] "}"
variant  := name "." name [ "(" [ value { "," value } ] ")" ]

escape   := "\n" | "\r" | "\t" | "\\" | "\0" | "\"" | "\'"
```

`name` is `[A-Za-z_][A-Za-z0-9_]*`. Whitespace (space, tab, line feed, carriage return) is allowed between tokens
and is ignored; no trailing comma is accepted. The output of the writer is the canonical spacing below; the reader
accepts any spacing.

| Value | Writer output |
| --- | --- |
| unit, bool | `()`, `true`, `false` |
| integers | decimal with a leading `-` for a negative signed value |
| floats | the shortest text that reads back as the same value (`1.5`, `2`, `inf`, `NaN`); a negative zero loses its sign |
| char | `'x'`, with the escapes above |
| string | `"text"`, with the escapes above |
| bytes | `[1, 2, 3]` |
| sequence | `[1, 2]` (empty: `[]`) |
| map | `{ "a": 1, "b": 2 }` (empty: `{}`) |
| struct | `Point { x: 1, y: 2 }` (empty: `Point {}`) |
| variant | `Shape.Circle(1.5)`, `Shape.Empty` |

The parser reads the number with the grammar above; the integer or float reader decides whether the token is valid
(a `u8` reader rejects `-1`). A float reader also accepts the non-finite words `inf`, `infinity`, and `nan` in any
letter case, with an optional sign, which is what the writer emits and what `f64.parse` accepts. The char reader
requires exactly one character and the string reader decodes escapes;
an unknown escape is an error. The reader does not accept a type name that differs from the expected struct or enum
name. It reports an unterminated string, a missing token, a bad escape, a trailing comma, a number that does not
parse, and trailing text after the value, each with `line` and `column` (SER10).

The public surface is:

```
struct TextSerializer {
    fn new(): TextSerializer
    fn finish(self): String
}

struct TextDeserializer {
    fn new(text: str): TextDeserializer
    fn remaining(&self): str
    fn end(&mut self): Result<(), DeError>       // no non-whitespace text left
}

fn to_text<T: Serialize>(value: &T): Result<String, DeError>
fn from_text<T: Deserialize>(text: str): Result<T, DeError>
```

`to_text` writes the value and returns the text; `from_text` reads a value, requires the whole input to be consumed,
and returns it. The format treats a map's entries in iteration order, which is unspecified; a test that compares text
uses at most one entry, or compares values instead.

## SER14. The built-in helper functions

`std.serialize` provides one free function per shape. They are what a hand-written impl calls when a field is a
primitive, and what the compiler's generated impls call; having them in `std` means the generated code is small and
the same code is exercised by the tests.

```
fn serialize_unit<S: Serializer>(s: &mut S): Result<(), DeError>
fn serialize_bool<S: Serializer>(s: &mut S, value: bool): Result<(), DeError>
fn serialize_i8/i16/i32/i64/isize<S: Serializer>(s: &mut S, value: T): Result<(), DeError>
fn serialize_u8/u16/u32/u64/usize<S: Serializer>(s: &mut S, value: T): Result<(), DeError>
fn serialize_f32/f64<S: Serializer>(s: &mut S, value: T): Result<(), DeError>
fn serialize_char<S: Serializer>(s: &mut S, value: char): Result<(), DeError>
fn serialize_str<S: Serializer>(s: &mut S, value: str): Result<(), DeError>
fn serialize_bytes<S: Serializer>(s: &mut S, value: [u8]): Result<(), DeError>
fn serialize_list<T: Serialize, S: Serializer>(s: &mut S, value: &List<T>): Result<(), DeError>
fn serialize_map<V: Serialize, A: Allocator, S: Serializer>(s: &mut S, value: &Map<String, V, A>): Result<(), DeError>
fn serialize_option<T: Serialize, S: Serializer>(s: &mut S, value: &Option<T>): Result<(), DeError>
fn serialize_result<T: Serialize, E: Serialize, S: Serializer>(s: &mut S, value: &Result<T, E>): Result<(), DeError>
fn serialize_array<T: Serialize, const N: usize, S: Serializer>(s: &mut S, value: &[T; N]): Result<(), DeError>
fn serialize_tuple2/3/4<...>(mut s: S, value: (..)): Result<(), DeError>

fn deserialize_unit<D: Deserializer>(d: &mut D): Result<(), DeError>
fn deserialize_bool<D: Deserializer>(d: &mut D): Result<bool, DeError>
fn deserialize_i8/i16/i32/i64/isize<D: Deserializer>(d: &mut D): Result<T, DeError>
fn deserialize_u8/u16/u32/u64/usize<D: Deserializer>(d: &mut D): Result<T, DeError>
fn deserialize_f32/f64<D: Deserializer>(d: &mut D): Result<T, DeError>
fn deserialize_char<D: Deserializer>(d: &mut D): Result<char, DeError>
fn deserialize_str<D: Deserializer>(d: &mut D): Result<String, DeError>
fn deserialize_bytes<D: Deserializer>(d: &mut D): Result<List<u8>, DeError>
fn deserialize_list<T: Deserialize, D: Deserializer>(d: &mut D): Result<List<T>, DeError>
fn deserialize_map<V: Deserialize, D: Deserializer>(d: &mut D): Result<Map<String, V>, DeError>
fn deserialize_option<T: Deserialize, D: Deserializer>(d: &mut D): Result<Option<T>, DeError>
fn deserialize_result<T: Deserialize, E: Deserialize, D: Deserializer>(d: &mut D): Result<Result<T, E>, DeError>
fn deserialize_array<T: Deserialize, const N: usize, D: Deserializer>(d: &mut D): Result<[T; N], DeError>
fn deserialize_tuple2/3/4<...>(mut d: D): Result<(..), DeError>
```

Every writer takes the serializer first and the value second, the order `serialize_i32(&mut s, self.port)` and
`serialize_list(&mut s, self.items)` share. Every reader takes only the deserializer: a reader's element type comes
from the expected type of the call or from a value the caller names. The checker infers a function's type arguments
from an expected type only when the two spellings match exactly, so a reader whose result is used with `?` needs the
annotation on the call rather than on the `?` result:

```
let read: Result<List<Leaf>, DeError> = deserialize_list(&mut d)
let items = match read { Result.Ok(value) => value, Result.Err(e) => return Result.Err(e.field("items")) }
```

A hand-written impl that wraps the error itself does not need `?` at that step; the generated impls write the
container shapes out, so they do not depend on this (SER16).

### Built-in types (issue #853)

A built-in type implements `Serialize` and `Deserialize` without an impl block, so a manual impl delegates to it
instead of calling a helper by hand. The rule is the table of SER2, read with the exceptions it names: a type
implements an interface when each of its parts does, so `List<Leaf>` implements `Serialize` when `Leaf` does, and
`Map<String, V>` when `V` does. The types are the unit, `bool`, the integers and floats, `char`, `String`, `List`,
`Map<String, V>` (with the global allocator), `Option`, `Result`, arrays, and tuples of two to four parts. `i128` and
`u128` do not implement either interface because the data model has no 128-bit integer (`spec/int128.md`, I128-14).
`str` implements `Serialize` only.

Two forms are written by a program:

- `value.serialize(&mut s)` writes a value of a built-in type. The checker lowers it to the standard library's helper
  for the type's shape, `__serialize_<shape>` (a receiver-first form of the helper of SER14, as `value.debug(&mut f)`
  reaches `__debug_*`), so the representation is the one that helper writes.
- `T.deserialize(&mut d)` reads a value of a built-in type. The checker lowers it to the `deserialize_<shape>` helper
  with the expected type `Result<T, DeError>`, so the helper's type arguments come from `T`, and `List<Leaf>.deserialize(&mut d)?`
  needs no annotation on the call. A string is read by `deserialize_str`.

A generic function whose bounds are `Serialize` or `Deserialize` accepts a built-in type, and inside it the call
`value.serialize(&mut s)` or `T.deserialize(&mut d)` reaches the same helpers once the type is known. A built-in type
that does not meet the rule is refused like any other type that does not implement an interface (E0141 at a generic
call, E0003 for an argument written without its `&mut`). The rule in a `Map` is the one of SER7: a key that is not `String` is
not serialized.

```
struct Color { red: u8, green: u8, blue: u8 }

Color: Deserialize {
    fn deserialize<D: Deserializer>(d: &mut D): Result<Self, DeError> {
        let s = String.deserialize(&mut d)?
        match Color.from_hex(s.as_str()) {
            Option.Some(color) => Result.Ok(color),
            Option.None => Result.Err(DeError.new(format("Invalid hex color: {s}"))),
        }
    }
}

Color: Serialize {
    fn serialize<S: Serializer>(&self, s: &mut S): Result<(), DeError> {
        self.to_hex().serialize(&mut s)
    }
}
```

The derive does not use these forms for a container field yet: it writes the container shapes out (SER12). Its scalar
and string fields call the helpers as before.

The error helpers are public too: `unknown_field(name)`, `duplicate_field(name)`, `missing_field(name)`, and
`unknown_variant(type_name, variant)`. `DeError` itself provides `new`, `syntax`, `field`, `index`, `key`, and
`variant`.

A tuple reader calls `has_next_seq_element()` before each part: that call consumes the separator between two parts,
and a sequence that ends early has to be reported as a missing element (`expected N elements in a tuple`), not as
whatever the format would parse next (SER7). The writer needs no such call, because it places the separators itself.

An array reader takes exactly `N` elements (issue #2122). It collects them in a list of capacity `N` and moves the list's
storage into the array, so `T` needs no default value. A sequence that ends early is `expected N elements in an array, found
K`, and one that goes on is `expected N elements in an array, found more`, reported at the first extra element without reading
it; the elements read before an error are dropped. An element's own error carries its index (SER9). `[T; 0]` is the empty
sequence. A derived impl reads and writes an array field, a payload value, and an array inside another container through these
two helpers, and the length may be a const parameter of the type.

The list and map readers `deserialize_list` and `deserialize_map` extend an element's error with its index and a
value's with its key exactly as the derived readers do (SER7); `deserialize_option` adds no variant segment (SER8).

## SER15. Errors in the format packages

A format package implements `Serializer` for its writer and `Deserializer` for its reader and nothing else. It does not
declare a second error type: every failure is a `DeError`, built with `new` for a value-level rejection (a float that
JSON cannot represent exactly, a TOML table that cannot hold a mixed array) and with `syntax` for malformed input.
The path is attached by the data type's impls (SER9), so a format never sees the path of the value it is writing
unless the impl gives it a path through the error it returns. A reader with source positions may override
`Deserializer.unknown_field` so the framework's unknown-field error carries the name's line and column (SER6). A
format that wants to reject a shape does so from the method for that shape; the format package's own tests pin its
messages, the way the test format's messages are pinned here.

A reader of nested input recurses once per level, so it bounds the depth: `json.Parser` refuses more than 100 nested
arrays and objects. `Parser.limit_depth(n)` changes that, and `Parser.limit_stack(bytes)` also refuses a level that
would take the reader's stack use past `bytes`, measured as it goes, for types whose `deserialize` needs large frames.

## SER16. Not yet

These are deferred and are not to be implemented early:

- The derive's field requirement, and the derive's switch back to the helpers for its container fields (SER12). Until
  they land, the derive writes the built-in container shapes out itself and the scalars call their helpers.
- Arrays of `List`-like views.
- Map keys other than `String` (SER7), including integer and enum keys.
- Borrowed outputs (`&str`, `&[u8]`), `#[borrow]`, `from_bytes` without a copy, and zero-copy map values (SER11).
- `Heap<T>`, `any I`, and closures (SER2).
- `#[remote]` (deriving for a type defined in another module or package).
- A reflection-based structural fallback serializer (`Type.fields` at run time), a binary encoding, and a schema.
- Inferring a generic function's type arguments through `?` and through a nested expected type: today
  `deserialize_list(&mut d)?` cannot infer its element type, which is why SER14's reader pattern annotates the call's
  own `Result`. When the checker infers it, the pattern shrinks to one line.
- Correct generic-parameter scoping in the checker: a method's generic parameter currently shadows an impl parameter
  of the same name (SER12). Until that is fixed, a hand-written generic impl should not name the receiver parameter
  `D` (or `S` for `Serialize`) when it calls `D.deserialize` on a field of that type; the generated impls use
  collision-free names.

## SER17. Derive annotations (issue #1325)

`std.serialize` declares annotations (RFL16-RFL17) that customize the generated `Serialize` and `Deserialize` impls for
structs, enums, fields, and variants.

### Container annotations (`struct`, `enum`)

| Annotation | Target | Behavior |
| --- | --- | --- |
| `#[rename("name")]` | `struct`, `enum` | Override the type's serialized and deserialized name. `#[rename_serialize("name")]` and `#[rename_deserialize("name")]` override one direction. |
| `#[rename_all("style")]` | `struct`, `enum` | Apply a case convention (`lowercase`, `UPPERCASE`, `PascalCase`, `camelCase`, `snake_case`, `SCREAMING_SNAKE_CASE`, `kebab-case`, `SCREAMING-KEBAB-CASE`) to every field (on a struct) or variant (on an enum). |
| `#[rename_all_fields("style")]` | `enum` | Apply a case convention to every struct variant's field names. |
| `#[deny_unknown_fields]` | `struct`, `enum` | Explicitly reject unknown fields on deserialize (also the default behavior in SER6). |
| `#[default]` / `#[default("fn")]` | `struct` | Any missing field on deserialize is filled from `Self.default()` (or `fn()`). |
| `#[tag("field")]` | `enum` | Internally tagged representation: serialized as a struct with a `field` string tag and the variant's named fields. |
| `#[content("field")]` | `enum` (requires `#[tag]`) | Adjacently tagged representation: serialized as a struct with the tag field and a `field` content field (omitted for unit variants). |
| `#[untagged]` | `enum` (conflicts `#[tag]`) | Untagged representation: writes the variant payload directly without a tag; on deserialize, tries each variant in order and reports `data did not match any variant of <Type>` (or the `#[expecting]` text) if none matches. |
| `#[transparent]` | `struct` | A struct with exactly one non-skipped field serializes and deserializes directly as that field's type. |
| `#[from("Type")]` | `struct`, `enum` | Deserialize as `Type` and convert via `Self.from(value)`. |
| `#[try_from("Type")]` | `struct`, `enum` | Deserialize as `Type` and convert via `Self.try_from(value)`, mapping `Result.Err(e)` to `DeError.new(e.to_string())`. |
| `#[into("Type")]` | `struct`, `enum` | Convert via `Type.from(self)` and serialize that value. |
| `#[expecting("msg")]` | `struct`, `enum` | Custom expecting text used in error messages when deserialization fails. |
| `#[bound("clause")]` | `struct`, `enum`, `field` | Override the generated `where` clause bounds on the derived impl (`#[bound_serialize("...")]` and `#[bound_deserialize("...")]` override one direction). |
| `#[variant_identifier]` / `#[field_identifier]` | `enum` | Deserialize the enum directly from a string (`d.deserialize_str()`) matching variant names (with an optional `#[other]` catch-all variant). |

### Field annotations (`field`)

| Annotation | Behavior |
| --- | --- |
| `#[rename("name")]` | Override the field's name (`#[rename_serialize]`, `#[rename_deserialize]` per direction). |
| `#[alias("name")]` | Repeatable. Extra field names accepted on deserialize; primary name is used on serialize. |
| `#[default]` / `#[default("fn")]` | Missing field on deserialize takes `Default.default()` or `fn()`. |
| `#[skip]` | Neither written nor read; initialized on deserialize from `#[default]` or `Default.default()`. |
| `#[skip_serializing]` | Omitted on serialize; still read on deserialize. |
| `#[skip_deserializing]` | Written on serialize; not read on deserialize (initialized from `#[default]` or `Default.default()`). |
| `#[skip_serializing_if("fn")]` | Calls `fn(self.field): bool`; if `true`, omits the field on serialize. |
| `#[flatten]` | Serializes/deserializes a struct or `Map<String, V>` field's entries inline into the parent struct. |
| `#[serialize_with("fn")]` | Calls `fn(self.field, &mut s): Result<(), DeError>` to serialize the field. |
| `#[deserialize_with("fn")]` | Calls `fn(&mut d): Result<T, DeError>` to deserialize the field. |
| `#[with("mod")]` | Shorthand for `#[serialize_with("mod.serialize")]` and `#[deserialize_with("mod.deserialize")]`. |
| `#[getter("fn")]` | Calls `fn(&self)` to obtain the value to serialize. |

### Variant annotations (`variant`)

| Annotation | Behavior |
| --- | --- |
| `#[rename("name")]` | Override the variant's name (`#[rename_serialize]`, `#[rename_deserialize]` per direction). |
| `#[rename_all("style")]` | Apply a case convention to this struct variant's fields. |
| `#[alias("name")]` | Repeatable. Extra variant names accepted on deserialize. |
| `#[skip]`, `#[skip_serializing]`, `#[skip_deserializing]` | Skip the variant in one or both directions. |
| `#[other]` | Catch-all unit variant that absorbs any unknown variant name on deserialize. |
| `#[untagged]` | This variant has no tag. |
| `#[serialize_with("fn")]`, `#[deserialize_with("fn")]`, `#[with("mod")]` | Custom serializer/deserializer for the variant. |

### Settled decisions

1. **Function and type references** are passed as string literals in annotations (matching RFL16's compile-time const
   types). The generated impl emits direct calls (`fn(self.field)`, `fn(self.field, &mut s)`, `fn(&mut d)`), so the
   type checker verifies signatures and generic arguments with ordinary type errors (`E0003`, `E0004`).
2. **Conversions (`#[from]`, `#[try_from]`, `#[into]`)** use associated methods `Self.from(v)`, `Self.try_from(v)`,
   and `Target.from(self)`, matching Carrot's standard `Type.from(...)` convention.
3. **Enum representations**: externally tagged remains the default (SER8). `#[tag("t")]` writes a struct containing
   `t` plus the variant's named fields; `#[tag("t"), content("c")]` writes a struct containing `t` and (for non-unit
   variants) `c`; `#[untagged]` writes the payload directly and on deserialize tries each variant in order.
4. **Bounds**: by default the derive adds `P: Serialize` / `P: Deserialize` for each type parameter `P` (SER12).
   `#[bound("...")]` (or `#[bound_serialize]` / `#[bound_deserialize]`) replaces the generated `where` clause.
5. **Duplicate names and invalid annotations**: unknown case conventions, duplicate serialized or deserialized field or
   variant names (after `rename`, `rename_all`, and `alias`), invalid `#[transparent]`, conflicting representation
   annotations, invalid `#[other]`, and empty paths are compile-time errors (`E0291`).
6. **Named payload fields for struct variants**: struct variants in `#[tag]`, `#[tag] + #[content]`, and `#[untagged]`
   enums serialize as structs with named fields (respecting `#[rename_all_fields]`, `#[rename_all]`, `#[rename]`,
   `#[alias]`, `#[default]`, and `#[skip]`). Externally tagged struct variants remain positional for compatibility with
   SER8, but their error paths name the fields (SER8).

## SER18. JSON document values and JSON Pointer (issue #1790)

The typed helpers (`to_string`, `to_string_pretty`, `from_str`, and the parallel helpers) stay unchanged. For programs
that inspect part of a document whose shape is not known at compile time, the `json` package also provides an owned
document/value tree and a **read-only** RFC 6901 JSON Pointer API. Document mutation and RFC 6902 JSON Patch are
deliberately left for a separate decision.

The public surface (re-exported from `use json`) is:

```
struct Limits : Copy, Clone, Eq, Debug {
    max_bytes: usize
    max_depth: usize
    max_nodes: usize
}
Limits.default()                                      // 4 MiB, depth 100, 100000 nodes
Limits.new(max_bytes: usize, max_depth: usize, max_nodes: usize): Limits

struct Number : Clone, Eq, Debug
Number.text(&self): str
Number.as_i64(&self): Option<i64>                     // plain integer token that fits i64
Number.as_u64(&self): Option<u64>                     // non-negative plain integer token that fits u64
Number.as_f64(&self): Option<f64>                     // finite parsed double, or None

enum ValueKind : Copy, Clone, Eq, Debug { Null, Bool, Number, String, Array, Object }
enum Value : Clone, Eq, Debug {
    Null
    Bool(bool)
    Number(Number)
    String(String)
    Array(List<Value>)
    Object(List<(String, Value)>)
}
Value.kind(&self): ValueKind
Value.is_null(&self): bool
Value.as_bool(&self): Option<bool>
Value.as_str(&self): Option<str>
Value.as_number(&self): Option<Number>
Value.as_array(&self): Option<List<Value>>
Value.as_object(&self): Option<List<(String, Value)>>
Value.get(&self, key: str): Option<Value>
Value.pointer(&self, pointer: str): Result<Option<Value>, PointerError>

struct Document : Clone, Eq, Debug
Document.parse(text: str): Result<Document, DeError>
Document.parse_with_limits(text: str, limits: Limits): Result<Document, DeError>
Document.root(&self): &Value
Document.pointer(&self, pointer: str): Result<Option<Value>, PointerError>

fn parse_document(text: str): Result<Document, DeError>
fn parse_document_with_limits(text: str, limits: Limits): Result<Document, DeError>
fn write_value(value: &Value, limits: Limits = Limits.default()): Result<String, DeError>

error enum PointerError : Clone, Eq, Debug {
    InvalidPointer(String)
    InvalidEscape(String)
    InvalidIndex(String)
}
fn pointer_tokens(pointer: str): Result<List<String>, PointerError>
```

Settled rules:

- **Bounds.** `Document.parse` uses `Limits.default()`: at most 4 MiB (4194304 bytes) of input, nesting depth 100, and
  100000 value nodes. The root array or object has depth 1, so a depth limit of `d` allows `d` nested arrays/objects;
  a scalar root has no container depth. Every parsed value — scalar or container, the root included — counts as one
  node. Exceeding the byte, depth, or node limit is a `DeError`, never a panic or an unbounded allocation; the depth
  limit also bounds the parser's recursion.
- **Duplicate keys.** Duplicate object member names are rejected by document parsing with `DeError.syntax` (message
  `duplicate key '<name>'` at the second name's line and column), matching the typed reader. Object members are kept in
  source order, so pointer lookup sees each name at most once.
- **Numbers are not coerced to `f64`.** A `Value.Number` keeps the exact JSON number lexeme (`Number.text()`). `1`,
  `1.0`, `1e0`, and `-0` stay distinct, a value wider than 64 bits is kept without loss, and the JSON grammar accepts
  `1e999` even though it is not a finite `f64`. `as_i64` and `as_u64` accept only a plain integer token (no fraction or
  exponent) that fits the requested range; `as_u64` rejects a leading minus. `as_f64` parses the text as a double and
  returns `None` when it is not finite. The parser never chooses a Carrot numeric type on its own.
- **Bounded writing.** `write_value` emits compact JSON in the value's existing object order. It retains numbers'
  original lexemes and uses the ordinary JSON escaping rules for strings. Whitespace and the original choice of string
  escape spelling are not preserved. Byte limits count escaped output, node limits count the root and every child,
  and custom nesting is capped at 256 for the writer. Application-constructed objects with duplicate names are rejected,
  as are invalid UTF-8 strings. On failure it returns no partial document.
- **Pointer syntax (RFC 6901).** The empty pointer `""` is the root value. Every non-empty pointer must begin with
  `/`; splitting the rest on `/` yields reference tokens, where `"/"` is one empty-name token and `"//"` is two. Each
  token is decoded in one left-to-right pass: `~1` becomes `/`, `~0` becomes `~`, and any other `~` (including a
  trailing one) is `PointerError.InvalidEscape`. For example `~01` decodes to `~1`, not `/`. `pointer_tokens` exposes
  the same tokenization and decoding.
- **Evaluation.** Objects are searched by decoded key; arrays require the RFC 6901 array-index grammar `0` or a
  non-zero digit followed by digits. A leading zero (`01`, `00`), a sign (`+1`, `-1`), or any other non-digit is
  `PointerError.InvalidIndex`. `-` is the (nonexistent) element after the last array element and resolves as missing;
  an index at or beyond the array length also resolves as missing, and an index too large for `usize` is validated
  digit by digit and resolves as missing. Traversing into a scalar or `null` resolves as missing.
- **Missing versus JSON null.** Resolution returns `Result<Option<Value>, PointerError>`: `Ok(None)` means the path
  does not exist, while `Ok(Some(Value.Null))` means the path exists and its value is JSON `null`. `Value.get` has the
  same distinction. Syntax errors (`InvalidPointer`, `InvalidEscape`, `InvalidIndex`) are `Err` and are distinct from
  a well-formed pointer that names nothing.
- **Read-only.** There is no insert, remove, replace, or pointer-writing API, no mutation of a parsed `Document`, and
  no RFC 6902 operation evaluation. Values and documents are ordinary owned values that may be cloned by the caller.

Tests: the `test` items in `packages/json/src/document.ct` (run by `carrot test packages/json` and
`carrot_test_driver check_source_tests`) cover root and empty-key pointers, `~1`/`~0` and invalid escapes, array
indices including leading zeros and `-`, missing versus JSON `null`, duplicate keys, exact number text and accessors,
the byte/depth/node limits, and parser line/column errors. The doc examples in the same file and the package's
`docs/packages/json.md` reference are checked by `carrot test --doc packages/json` and `check_package_docs`.

## Tests

`tests/s3_serialize/`:

| Test | Rules |
| --- | --- |
| `all_scalars` | SER1-SER5, SER14: unit, every integer width, both floats, char, string, and bytes round-trip |
| `scalars` | SER1-SER6, SER9, SER13, SER14: a struct of scalars round-trips, including the non-finite floats |
| `nested` | SER1, SER5, SER7, SER13: nested sequences and a map with string keys |
| `enum_hand` | SER1, SER5, SER8, SER13: a hand-written enum impl for a unit, a tuple, and a two-field variant |
| `error_path` | SER6, SER9, SER10: the path in a nested error and the missing/unknown field messages |
| `error_path_details` | SER6, SER7, SER8, SER9, SER10: JSON paths through lists, maps, options, and struct variants, and unknown fields with line and column |
| `derive_struct` | SER2, SER12: a derived struct of mixed scalars round-trips, and its text is pinned |
| `derive_enum` | SER8, SER12: derived unit, tuple, and struct variants round-trip |
| `arrays` | SER2, SER12, SER14: arrays of scalars, records, and arrays, empty arrays, a const-parameter length, the length errors, and the drops after one |
| `derive_generic` | SER12, SER14: a generic derived type, nested derived user types, and every container shape |
| `derive_tuple_fields` | SER7, SER12, SER14: tuples in struct fields, options, lists, and nested tuples round-trip through JSON, and a short tuple reports the missing part |
| `derive_errors` | SER6, SER8, SER12: the derived unknown/missing/duplicate field messages and an unknown variant |
| `derive_option_missing` | SER6: an absent `Option<T>` field is `None`, a `#[default]` wins, and a field with its own reader is still required |
| `builtin_impls` | SER3, SER7, SER14: a manual impl delegates to `String` (the newtype of issue #853), the built-in types satisfy the bounds of `to_text`/`from_text`, and `List<i32>.deserialize(&mut d)` reads a list |
| `builtin_methods` | SER2, SER14: `value.serialize(&mut s)` and `T.deserialize(&mut d)` on the scalars, `Map<String, V>`, a tuple, and `List<u8>` |
| `builtin_map_key` | SER7, SER14 (compile-fail, E0141): a `Map` with non-`String` keys does not implement `Serialize` |
| `builtin_serialize_mut` | SER3, SER14 (compile-fail, E0003): `value.serialize(s)` without `&mut` |
| `tuple_hand` | SER7, SER14: `serialize_tuple2`/`deserialize_tuple2` in a hand-written impl, and the short-sequence error |
| `json/` | SER1-SER10 in JSON (`packages/json`): a round trip, the pretty form, and the error message of malformed input |
| `toml/` | SER1-SER10 in TOML (`packages/toml`, spec/toml.md): the canonical form, a datetime, and the reader's errors |
| `xml/` | SER1-SER10 in XML (`packages/xml`): the element mapping, the DOM and its namespaces, a refused DOCTYPE, and inputs a fixture cannot hold |
| `yaml/` | SER1-SER10 in YAML (`packages/yaml`): a round trip, aliases and their bound, a refused tag, and the error message of malformed input |

`tests/json/` holds the format package's own fixtures (`roundtrip`, `pretty`, and one malformed document per file in
`bad`, each with its `.expected` message); `carrot_test_driver check_json` runs them against the package. `tests/toml/` does the
same for TOML (`roundtrip`, `spans`, `bad`, `config`, and `write`), and `carrot_test_driver check_toml` runs it. `tests/yaml/` and
`carrot_test_driver check_yaml` do the same for `packages/yaml`, whose safe YAML subset is listed in its README.
`tests/xml/` and `carrot_test_driver check_xml` do the same for `packages/xml`, whose mapping of types to elements is in its README.
