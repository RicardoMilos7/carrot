# Python interop for Carrot

## Importing a PyPI dependency

Declare the distribution and a pinned CPython release in `carrot.toml`.
The key is the Carrot import name; `module` is the actual Python import path.

```toml
[foreign.pypi]
click = { version = "8.5.1", python = "3.12.16", module = "click.utils" }
```

```sh
carrot fetch
export CARROT_PYTHON=/absolute/path/to/python3.12
carrot run --locked --offline
```

```carrot
use click.get_app_dir

fn main(): Result<()> {
    println(get_app_dir("Carrot Docs".to_string(), roaming: false)?)
    Result.Ok(())
}
```

Check in `carrot.foreign.lock`. `carrot fetch` resolves wheel dependencies, checks
SHA-256 and wheel RECORD hashes, and prepares generated types, hover documentation,
and definition links for the editor. It neither runs the interpreter nor imports
wheel code. Building checks or prepares the same files. Python is started only if
the application calls Python. Set an absolute `CARROT_PYTHON` or configure an
absolute `interpreter` path in the declaration. Before loading the adapter, it
checks that the interpreter is the exact configured CPython patch release.
Dependencies are staged under the project's generated cache, without installing
them into the system interpreter or running wheel startup hooks. Keep that
cache with the application, or prepare and build it in its deployment directory.

The generated API covers public function declarations in selected `.pyi` stubs
or inline `py.typed` modules: booleans, signed 64-bit integers, finite floats,
strings, bytes, lists, string-keyed maps, nullable values, unit and async functions.
Fixed Python tuples of two to four values map to Carrot tuples. Homogeneous
`tuple[T, ...]`, `set[T]` and `frozenset[T]` use a Carrot list with the original
Python collection shape restored before the call. Scalar set results are sorted
deterministically, and duplicate elements in incoming sets are refused.
Explicitly typed module `Final[T]` constants get readers such as `get_limit()`;
the interpreter reads the value only at application runtime, never during binding
generation.
Unions of distinct runtime shapes use generated enums, for example
`PyUnionIntOrString.Int(7)` for `int | str`. Results are tagged by their exact
Python type, not coerced or tested in declaration order. Overlapping shapes such
as `list[int] | list[str]` are not guessed. Supported `@overload` declarations
get named entry points, for example `choose_by_int` and `choose_by_string`; each
keeps its own return type and source location. Incompatible return types for the
same arguments are skipped rather than chosen arbitrarily.
Simple dataclass, required-field TypedDict and NamedTuple values map to Carrot
records with typed fields. Constructors are used only during an explicit runtime
call; only values cross the bridge. Trailing numeric/boolean and simple nullable
defaults are projected when the declaration supplies a known literal. Unsupported
declarations are noted in the generated source, not guessed. For a JSON-compatible public function typed as
`Any` or absent from the stubs, use the generated `alias.call<Args, ResultType>`
with explicitly declared Carrot types. Callbacks and generators do not cross the one-shot process bridge. Objects are
not JSON values: live instance methods use a separate, owned session instead.

Pure-Python wheels are supported by default on x86-64/ARM64 desktop targets.
For native Linux/macOS wheels explicitly list compatible `wheel_tags` in
preference order, followed by `py3-none-any`. A compiler cannot infer the target's
deployed C library or macOS version. The initial resolver accepts stable numeric
releases and evaluates version ranges, extras, and supported target markers.
It rejects source distributions, package build scripts, direct URL dependencies,
and metadata it cannot safely interpret. If a separate stub distribution ships
your package's PEP 561 declarations, name it explicitly with
`stubs = "types-project==1.2.3"`; its wheel and dependency graph are verified
and pinned like the runtime distribution. `extras = ["name"]` selects optional
dependencies. `exclusions = ["dependency-name"]` removes explicitly named
transitive requirements; only do this if your code does not need those imports.
The lock checks identity and integrity, not package safety: Python imports and
calls still execute trusted code at runtime.

The [FastAPI social-feed example](https://github.com/RicardoMilos7/carrot/tree/main/examples/foreign-social/fastapi) calls
FastAPI from Carrot, then uses a generated Python client to call Carrot from an
actual ASGI endpoint. Run `python3 examples/foreign-social/check_fastapi.py
--carrot /absolute/path/to/carrot --python /absolute/path/to/python3.12` from the
repository root to verify both directions, HTTP, Unicode, and input validation.

### Live Python classes

For a statically declared constructor and methods, the generated class owns one
CPython worker. Each method or property accesses the same object. There are no
copyable integer handles or implicit transfers to other workers.

```toml
[foreign.pypi]
packaging = { version = "25.0", python = "3.12.16", module = "packaging.version" }
```

```carrot
use packaging.Version

fn main(): Result<()> {
    let mut version = Version.open("1!3.12.0rc1+platform".to_string())?
    println(version.get_public()?) // 1!3.12.0rc1
    version.close()?
    Result.Ok(())
}
```

A declared `@property name` maps to `get_name()` and an explicitly annotated
setter to `set_name(value)`. Annotated attributes have getters. A class that
declares both synchronous context hooks also exposes `enter(...)`; its
`__enter__` must return the same instance and `close()` invokes `__exit__`
exactly once. For `open(...)`, `close()` calls the declared zero-argument
Python `close` method if available. Dropping the owner terminates its worker;
call `close()` explicitly when Python cleanup needs to run. The default method
deadline is ten seconds, adjustable with `set_timeout`. A timeout terminates the
worker and the instance cannot be reused or replayed.

For generated registry functions and live sessions, set
`CARROT_PYTHON_TIMEOUT_MS` to a positive integer in the range 1 through 600000
(milliseconds) to configure the default. This includes cold interpreter
startup, constructor execution, default method waiting, and explicit session
cleanup. An invalid value fails with `PythonError.InvalidTimeout` rather than
disabling the deadline. The default stays 10000 milliseconds when the setting
is absent. Explicit `set_timeout` and `call_with_timeout` values still apply
to the individual operations they configure.

Live objects are distinct from typed record values. Only directly declared,
annotated synchronous methods and properties are projected; inheritance-only
methods, object-returning methods, class/static methods, callbacks and async
methods requiring a persistent event loop are not projected. Python code
remains trusted; isolation controls Python startup and bridge resources, not
what installed application code is allowed to do.

## Carrot calls Python (local modules)

Call ordinary Python functions with Carrot types. For a trusted local file
`text_tools.py`:

```python
def summarize(*, title: str, values: list[int]) -> dict:
    return {"title": title.upper(), "total": sum(values)}
```

```carrot
use python.Module
use std.time.Duration

struct SummaryArgs : Serialize {
    title: String,
    values: List<i32>,
}

struct Summary : Deserialize {
    title: String,
    total: i32,
}

fn main(): Result<()> {
    let tools = Module.open("/usr/bin/python3", "/home/me/text_tools.py")?
    let summarize = tools.function<SummaryArgs, Summary>("summarize")?
    let report = summarize.call_with_timeout(
        &SummaryArgs { title: "raíces".to_string(), values: List<i32>.from([5, 7]) },
        Duration.from_secs(5),
    )?
    println(report.title) // RAÍCES
    println(report.total) // 12
    Result.Ok(())
}
```

A record (or map with string keys) supplies Python keyword arguments; a list
supplies positional arguments. Use an empty list for a zero-argument function.
You can bind multiple functions from one module with different argument and
return types. The adapter handles the JSON wire format, including nested
records/lists, strings, booleans, finite numbers and optional values. A Python
return value that cannot be encoded as JSON, such as a function or a cyclic
list, produces `PythonError.ResultEncoding`. Valid JSON that does not match
the selected Carrot type produces `PythonError.ResultType`. Exceptions from
the Python function remain `PythonError.Raised`. Python annotations serve as
documentation; they are not needed to call the function and are not inspected.

Each call opens a fresh process, so Python state is not shared across calls.
Set an optional trusted dependency directory on the module **before** binding
its functions:

```carrot
let mut tools = Module.open("/usr/bin/python3", "/home/me/text_tools.py")?
tools.set_import_root("/home/me/python-deps")?
```

### Raw bytes or UTF-8 text

Install CPython yourself, then pass absolute paths to that interpreter and the
trusted local Python source file. Each call starts a fresh process. The entry
point is a single explicit public callable with a `bytes → bytes` contract.
For example, in `text_tools.py`:

```python
def upper(payload: bytes) -> bytes:
    return payload.decode("utf-8").upper().encode("utf-8")
```

```carrot
use python.Function

fn main(): Result<()> {
    let upper = Function.open("/usr/bin/python3", "/home/me/text_tools.py", "upper")?
    println(upper.call_text("raíces")?)
    Result.Ok(())
}
```

`call` takes and returns raw bytes, preserving NUL; `call_text` checks the
returned UTF-8. All methods reject request or response wire payloads larger than 1 MiB. The package hands the
module a private temporary byte file, uses fixed argv without a shell, and
discards child standard streams instead of buffering them. The temp directory
is removed when the call returns. A raised exception is reported as a typed
error without copying traceback text into the caller. Missing callables,
unsupported results, and invalid UTF-8 have separate errors.

The selected Python module is trusted executable code, not sandboxed input.
It can use the current user's filesystem, environment, subprocesses and
network. Calls are synchronous. For bounded waits, use `call_with_timeout`
or `call_text_with_timeout`, passing a `std.time.Duration`. On expiration, the
adapter reports `PythonError.TimedOut`, terminates the owned subprocess group
or job, and reaps the direct worker before removing the temporary transfer files.
This is not containment for processes that escape the group. The original
`call` and `call_text` methods have no timeout. Interpreter isolation disables
user/site startup and ambient import paths for the entry point. If your adapter
imports sibling modules or a local package, explicitly opt in with
`upper.set_import_root("/home/me/python-deps")?` on a mutable `Function`.
This appends one existing absolute directory to the worker's import path;
`clear_import_root()` removes it. No `.pth` files are processed. Install any
dependencies yourself and preserve their expected package layout. This API
doesn't evaluate Python expressions or expose live Python object pointers. To convert
other application types, write a local adapter that translates the agreed
byte payload. Annotations in the example are ordinary Python annotations;
there is no automatic ABI derivation from them.

Run the offline smoke program with a caller-provided absolute interpreter. It
requires the interpreter to work and fails rather than silently skipping the
checks. The unit test separately checks configuration and launch errors without
requiring CPython.

```sh
carrot test --offline packages/python
carrot run --offline packages/python/examples/inbound_smoke.ct -- "$(command -v python3)"
```

## Python calls Carrot

### Named exports from Carrot

The standard-library Python frontend in `packages/python/runtime/carrot_exports.py`
binds the named functions in a version-1 Python export schema to its compiled
Carrot dispatcher. Put that frontend on your Python import path and pass
absolute paths to the runner and schema generated for a `#[python]` module:

```python
from carrot_exports import load

carrot = load("/home/me/build/summary_runner", "/home/me/build/summary_exports.json")
total = carrot.sum_values([5, 7], offset=3)
```

Calls take ordinary positional and keyword arguments. The frontend exposes the
schema's parameter names and common Carrot types through `inspect.signature`
and Python type annotations. Carrot validates argument types while decoding
the request and returns standard Python numbers, strings, bools, lists, and
dictionaries. No manually encoded JSON or adapter function is needed to call
a generated export. Calls use a fresh subprocess with no shell, a 1 MiB JSON
limit per direction, and a 10-second default timeout that you can override
with `load(..., timeout=2.0)`. Timeout handling reaps the direct subprocess,
not arbitrary descendants. Choose a trusted runner, since it executes with
your own account's permissions.

`python3 packages/python/examples/generated-exports/frontend_smoke.py` tests
the frontend against a small stand-in dispatcher on a POSIX host. This test
does not exercise the compiler's annotation generator itself.

### Native extension with the CPython Stable ABI

The Linux example builds a local [CPython Limited API](https://docs.python.org/3/c-api/stable.html)
wheel tagged `cp310-abi3`. Its C adapter obtains a borrowed byte span using
the Limited API, calls a small Carrot static library, copies the result to
Python bytes, then releases the Carrot-owned allocation through the exported
Carrot free function even if Python allocation fails. The shim maps an
oversize Carrot status to `ValueError` without crossing the ABI with an exception.
No interpreter internals or objects are passed to Carrot.

From the repository root, with a local C compiler, the first CPython's headers,
setuptools, wheel and pip (22.3+) already installed, you can build one local
wheel and verify it against any supplied interpreters. The script uses a new
temporary directory, does not install into the interpreters themselves, and
does not fetch dependencies:

```sh
packages/python/examples/abi3-wheel/verify.sh /absolute/path/to/python3.12 /absolute/path/to/python3.13
```

For a manual single-interpreter build:

```sh
example="$PWD/packages/python/examples/abi3-wheel"
work="$(mktemp -d)"
carrot build --offline --lib "$example/carrot" -o "$work/libcarrot_bytes.a"
cp "$example/"{adapter.c,setup.py} "$work/"
(
    cd "$work"
    CARROT_ABI3_LIBRARY="$work/libcarrot_bytes.a" python3 setup.py bdist_wheel
    python3 -m pip --disable-pip-version-check install --no-index --no-deps \
        --target "$work/site" dist/*.whl
    PYTHONPATH="$work/site" python3 "$example/smoke.py"
)
```

The same Linux x86-64 wheel was installed offline into fresh CPython 3.12 and
3.13 targets; each exercised the exact size limit, invalid types, embedded NUL
and non-UTF-8 data, and hundreds of repeated allocations. The wheel is
host-specific, not tagged for manylinux or cross-platform distribution.
The Carrot-to-Python smoke tests also passed on both interpreters on Linux.
Windows and macOS have not been verified.
