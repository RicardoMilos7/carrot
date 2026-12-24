# Standard Library, Official Packages, and C FFI

Look up exact signatures in the [standard library API](https://ricardomilos7.github.io/carrot/api/)
(or offline with `carrot std`) instead of guessing them.

## Prelude and Core Types

Available everywhere without imports:
- `Option<T>`, `Result<T, E>`, `Result<T>` (`AnyError`)
- `String`, `str`, `List<T>`, `Map<K, V>`, `Set<T>`, `Deque<T>`
- `Heap<T>`, `Shared<T>`
- `Ordering`, `Reverse<T>`
- `print`, `println`, `eprint`, `eprintln`, `format`, `panic`
- `assert`, `assert_eq`, `assert_ne`

## Standard Library Modules

Reach `std` modules by name (no `carrot.toml` entry required):

| Module | Key Items |
| --- | --- |
| `io` | `read_to_string(path)`, `write_file(path, text)`, `stdin()` (`read_to_string()`, `read_line()`, `is_terminal()`), `stdout()`, `stderr()` |
| `rw` | `Read`, `Write`, `Seek`, `BufRead`, `BufReader`, `BufWriter`, `Cursor`, `copy` |
| `fs` | `File`, `OpenOptions`, `read`, `write`, `append`, `exists`, `read_dir`, `read_dir_entries` (`DirEntry`), `create_dir_all`, `walk`, `metadata` |
| `time` | `Duration`, `Instant`, `SystemTime`, `DateTime`, `sleep` |
| `random` | `Random.seeded(seed)`, `Random.from_entropy()` |
| `env` | `args()` (program name first), `get(name)` (an `Option<String>`), `set`, `remove`, `current_dir`, `set_current_dir` |
| `process` | `exit`, `run`, `Command`, `Stdio`, `Output` |
| `mem` | `swap`, `replace` |
| `iter` | `Iterator<T>`, `Iterable<T>`, `FromIterator<T>`, `collect` |
| `task` | `spawn`, `scope`, `yield`, `with_timeout`, `CancellationToken`, `JoinHandle`, `Scope` |
| `thread` | `spawn`, `scope`, `pool(n)`, `available_parallelism`, `ThreadLocal`, `Thread` |
| `channel` | `Channel<T>` (`send`, `recv`, `try_send`, `try_recv`, `close`), `select` |
| `sync` | `Mutex<T>`, `RwLock<T>` |
| `atomic` | `AtomicBool`, `AtomicI32`, `AtomicI64`, `AtomicUsize`, ... |
| `concurrency` | `WorkerPool`, `TaskGroup`, `Semaphore`, `Barrier`, `Broadcast`, `Watch`, `OnceCell`, `TokenBucket`, `RetryPolicy` |
| `net` | TCP and UDP sockets, addresses |
| `path`, `glob` | path parts and joins; file patterns |
| `encoding`, `bytes` | hexadecimal, base64, URL encoding; shared byte buffers |
| `cstring`, `dylib` | `CString` for C calls; loading a library at run time |
| `parallel` | `par_iter`, `par_iter_mut`, `par_into_iter`, `par_range` |
| `alloc` | `Allocator`, `Global`, `Arena` |
| `serialize` | `Serialize`, `Deserialize`, `DeError` |

See [Parallel Execution and Blocking I/O](./parallel-execution.md) for when to
use `parallel`, `task`, or `thread` and how to batch file work.

## Closures, Iterators, and Existentials

- A closure passed where a function type is expected (an adapter, `sort_by`,
  a `Fn` parameter) infers its parameter and result types: `|x| x * 2`. A
  closure stored in a plain `let` needs them written: `|x: i32| x * 2`, or
  `|x: i32|: i32 { x * 2 }`. See
  [Collections, Iteration, and Sorting](./collections-and-iteration.md) for
  the item types an adapter passes.
- `Iterable` collections (`List`, slices, arrays, `Map`, ranges) support lazy
  adapters directly (`map`, `filter`, `take`, `enumerate`, `rev`, `fold`,
  `sum`, `any`, `all`) and materialize with `.to_list()` or `.collect<List<T>>()`.

```carrot
interface Describable {
    fn describe(&self): String
}

struct Item {
    label: String
}

Item: Describable {
    fn describe(&self): String { self.label.clone() }
}

fn make_item(label: String): impl Describable {
    Item { label: label }
}

fn main() {
    let nums = [1, 2, 3, 4, 5]
    let evens = nums.iter()
        .filter(|x: &i32|: bool { *x % 2 == 0 })
        .map(|x: i32|: i32 { x * 10 })
        .collect<List<i32>>()
    println("{evens:?}")

    let one = make_item(String.from("one"))
    println(one.describe())

    let mut items = List<any Describable>.new()
    items.push(Item { label: String.from("alpha") })
    for it in items {
        println(it.describe())
    }
}
```

- Use generics (`fn f<T: I>(x: &T)`) or `impl I` for static dispatch (one
  concrete type).
- Many `std` and package readers borrow: `map.get(&key)`, `list.contains(&x)`,
  `json.to_string(&value)`.
- Use `any I` for heterogeneous collections or branches returning different
  concrete types.

## Official Packages

Load any bundled official package with `use <name>`—do **not** add it to
`carrot.toml`:

The table in [SKILL.md](../SKILL.md) maps a need to a package; the
[API](https://ricardomilos7.github.io/carrot/api/) has every signature. Pages here:

- [Web applications with Turnip](./web-turnip.md)
- [HTTP client and server, databases](./http-and-databases.md)
- [User interfaces with Radish](./ui-radish.md)
- [Command-line programs with `args`](./cli-programs.md)

Notes on some of the others:

- `json`: `to_string(&v)`, `to_string_pretty(&v)`, `from_str<T>(text)`; the type
  derives `Serialize` and `Deserialize`. `toml`, `yaml`, `csv`, and the rest use
  the same derives.
- `tls`: SChannel on Windows (nothing to install); OpenSSL 3 on Linux and macOS.
- `sqlite` links the system's SQLite library.
- `regex`: linear time, so untrusted patterns cannot hang it.
- `crypto`, `x509`: experimental, not a security claim.

## C FFI (`c`)

- Declare one function with `c fn name(...): T`, or several in `c { ... }`.
  Allowed types: integers, floats, `CPtr<T>`, function pointers, and structs and
  unions declared `: C`.
- Calls to `c` functions must be inside `unsafe { ... }`. Keep that block small,
  inside a safe wrapper.
- A `str` is not NUL-terminated. Make a `CString`, and keep it in a `let` while C
  uses its pointer.
- A `: C` struct cannot hold a view or an owning type (`E0120`).
- Gate OS-specific symbols with `if target.os == target.Os.Linux` (a
  compile-time condition).

```carrot
use std.cstring.CString

c fn strlen(text: CPtr<CChar>): usize

c {
    fn abs(n: i32): i32
}

fn c_len(text: str): usize {
    let owned = CString.from(text)
    unsafe { strlen(owned.as_ptr()) }
}

fn main() {
    println("{c_len("carrot")} {unsafe { abs(-42) }}")
}
```

- Link a library in `carrot.toml`: `[link] libs = ["z"]`, or per platform in
  `[target.unix.link]`.
- `carrot bindgen header.h` writes the declarations from a C header.
- A `c fn` **with a body** exports a Carrot function to C.
- `carrot interop --lang python` (or `javascript`, `csharp`, `swift`, `kotlin`)
  generates typed bindings for annotated functions.
