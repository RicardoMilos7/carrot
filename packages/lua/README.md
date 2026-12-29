# Lua 5.4

An owned, synchronous Lua 5.4 interpreter for trusted application scripts. The
state closes on drop and does not expose a raw pointer. Chunks are loaded in
text-only mode and invoked with Lua's protected call. The evaluator copies
nil, booleans, integers, numbers, byte strings and tables into bounded Carrot
values, including byte strings containing zero bytes. Unsupported values, nested cycles and script failures return errors without
leaving values on the VM stack. String runtime errors include a Lua traceback;
the debug library itself is not exposed to application scripts.

```carrot
use lua.State

fn evaluate(): Result<()> {
    let mut vm = State.open()?
    let values = vm.evaluate("return 6 * 7")?
    println(format("{:?}", values))
}
```

Runtime prerequisite: Lua 5.4 with the upstream default 64-bit integer and
double number ABI. The default names are `liblua5.4.so.0` (Linux),
`liblua.5.4.dylib` (macOS), and `lua54.dll` in the Windows system directory.
Deployments can choose a trusted absolute library path with `unsafe
State.open_path(path)`. The package does not search for an arbitrary relative
DLL, download a library or use LuaJIT.

Use State.call for an existing Lua global function or a dot-separated
table member. Pass detached Value arguments and get detached return
values back. Integers retain all 64 bits, byte strings can contain NULs
or invalid UTF-8, and tables use typed entries. Function names are ASCII
identifier paths, not Lua snippets. Invalid table keys or inputs above
the conversion budget return errors.

Use `vm.evaluate_named("rules.lua", source)` to label in-memory code in
syntax errors and tracebacks (for example `rules.lua:3:`). This does not
read the named file. Labels are limited to 48 UTF-8 bytes and may not
contain ASCII control characters.

No Lua standard libraries are exposed by default. Enable `StandardLibrary.Math`, `String`, `Table`, `Utf8` or `Coroutine` individually with `vm.enable_library(...)`; a repeat preserves the original library table. This does not load base, OS, I/O, debug or the module loader. Call
`vm.enable_base_library()` for base functions such as `pcall`, `type`, and
`error`. The base library also includes `loadfile` and `dofile`, so enable
it only for trusted application scripts. **This is not a sandbox:** even a
VM without libraries can consume unbounded memory or CPU time.

The private raw declarations
are generated from `packages/lua/bindings/lua54.h` with `carrot bindgen`
and formatted with `carrot fmt`. The generator needs the local C header
include directories, e.g. `-I "$(cc -print-file-name=include)"` on GCC.

### Process-isolated Carrot callbacks

A Carrot panic aborts only its worker process, not Lua or the host.
Build the optional native bridge against the exact shared Lua library
used by the state. Load it with State.load_worker_bridge, then call
State.register_worker with a Lua identifier, a trusted absolute
executable, and a timeout. The executable calls run_callback_worker
with its full argv and a Carrot function. Lua sees a synchronous function
taking and returning one binary string, each at most 64 KiB.

A returned error, worker panic, and deadline failure all become Lua
errors with tracebacks. Avoid direct foreign-frame panic recovery:
the Carrot runtime aborts rather than unwinds. The bridge raises Lua
errors only after the Carrot host trampoline has returned. Re-registering
the same name is safe even if Lua retained the earlier callable.

Processes launch with a private temporary directory and direct argv, not
a shell. They retain the user's ordinary OS privileges, so register only
trusted executables. This API contains panics but is not a security sandbox.

With Lua 5.4 development headers and library installed on Linux:

    cc -std=c17 -fPIC -shared $(pkg-config --cflags lua5.4) packages/lua/native/worker.c $(pkg-config --libs lua5.4) -o /tmp/lua-worker.so
    carrot build packages/lua/examples/callback_worker.ct -o /tmp/lua-callback
    /tmp/lua-callback /absolute/path/to/liblua5.4.so.0 /tmp/lua-worker.so

Run `carrot test packages/lua` and `carrot run packages/lua/examples/smoke.ct`.
The smoke requires the native library, verifies closures, base-library
`pcall`, traceback and recovery, then prints exactly `42`. Pass
an absolute native library path after `--` to test another installation.

To verify named calls, including both signed integer boundaries, detached
tables and byte strings, protected errors, and VM recovery:

    carrot run packages/lua/examples/call.ct -- /absolute/path/to/liblua5.4.so.0

The positive native QA gate is `bash packages/lua/tests/verify_native.sh`.
With Lua 5.4 development headers and `pkg-config`, it builds the bridge and
checks exact output in both debug and release. On Linux it also checks
one close and zero outstanding allocations per state with a custom
allocator in the real Lua VM. Run the same resource fixture with Clang
AddressSanitizer and LeakSanitizer on a supported Linux host:

    CARROT=/path/to/carrot bash packages/lua/tests/verify_native.sh --sanitize address-leak

The gate fails if LeakSanitizer cannot run; `--sanitize address` is an
explicitly address-only check for restricted local environments.
A missing runtime is a failure, not a skip. For a manually staged SDK, supply `LUA_LIBRARY`, `LUA_CFLAGS`, and
`LUA_LDFLAGS`; `CARROT` can point to an existing compiler.
