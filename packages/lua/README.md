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

No Lua standard libraries are exposed by default. Call
`vm.enable_base_library()` for base functions such as `pcall`, `type`, and
`error`. The base library also includes `loadfile` and `dofile`, so enable
it only for trusted application scripts. **This is not a sandbox:** even a
VM without libraries can consume unbounded memory or CPU time.

Carrot callback registration is not yet provided. The private raw declarations
are generated from `packages/lua/bindings/lua54.h` with `carrot bindgen`
and formatted with `carrot fmt`. The generator needs the local C header
include directories, e.g. `-I "$(cc -print-file-name=include)"` on GCC.

### Protected Carrot callbacks

The callback part of #1300 is not implemented. Carrot panics abort the process
without unwinding or running drops, including inside a `c fn` (see
[DR10](../../spec/memory-rules.md#9-drop-dr) and the [C ABI](../../spec/stdlib.md#c-bridge)).
Lua's protected call catches Lua errors, not a Carrot process abort. It is also
unsafe to call an error-raising Lua operation while a Carrot callback is live:
a Lua nonlocal jump would skip the callback's Carrot cleanup.

A synchronous callback API can first support explicit, recoverable failures:
a callback receives detached arguments and returns a typed result. An ABI
trampoline must let the Carrot callback return normally before allocating Lua
values or raising a Lua error. Input extraction, registration, and traceback
creation also need protected host-side boundaries. The state should retain
callback userdata until Lua cannot call it, including any references retained
by scripts, and release it exactly once at teardown. Callback copying should
honor the same byte, depth, and value limits as evaluation.

A real panic-to-Lua-error conversion needs a new, recoverable Carrot panic
boundary or process isolation; a `Result.Err` is not a panic and must not be
advertised as catching one. Before exposing this API, verify callback success
and failure with real Lua 5.4, traceback and stack restoration after failures,
and callback userdata cleanup for both normal and partial registration. The
panic regression should run in a subprocess so a broken implementation cannot
kill the test runner.

Run `carrot test packages/lua` and `carrot run packages/lua/examples/smoke.ct`.
The smoke requires the native library, verifies closures, base-library
`pcall`, traceback and recovery, then prints exactly `42`. Pass
an absolute native library path after `--` to test another installation.

To verify named calls, including both signed integer boundaries, detached
tables and byte strings, protected errors, and VM recovery:

    carrot run packages/lua/examples/call.ct -- /absolute/path/to/liblua5.4.so.0
