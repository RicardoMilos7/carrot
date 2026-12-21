# Lua 5.4

An owned, synchronous Lua 5.4 interpreter for trusted application scripts. The
state closes on drop and does not expose a raw pointer. Chunks are loaded in
text-only mode and invoked with Lua's protected call. The evaluator copies
nil, booleans, integers, numbers, byte strings and tables into bounded Carrot
values, including byte strings containing zero bytes. Unsupported values, nested
cycles and script failures return errors without leaving values on the VM stack.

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

No Lua standard libraries are registered. **This is not a sandbox:** execution
can consume unbounded VM memory and time. Only run code your application
trusts. Carrot callback registration and a protected traceback/bootstrap for
opening standard libraries are not yet provided. Raw declarations are maintained
under `lua.raw` for explicitly linked applications that own and check those
broader C API contracts. Regenerate the reviewed ABI subset from the repository
root with `carrot bindgen packages/lua/bindings/lua54.h --out packages/lua/src/raw.ct`
and `carrot fmt packages/lua/src/raw.ct`.

Run `carrot test packages/lua` and `carrot run packages/lua/examples/smoke.ct`.
The smoke example requires the native library and prints exactly `42`.
