# Lua embedding (#1300)

The official package loads the matching Lua 5.4 shared library and owns a
single-threaded state. Copy results before resuming the VM; no native
handles or temporary byte pointers are exposed. A normal call returns
detached typed values. The VM runs trusted application code and is not
sandboxed. Base library functions are opt-in.

Both source evaluation and named function invocation use the protected
text loader and Lua protected call. A named call accepts a dot-separated
path of ASCII identifiers, never a Lua expression. Arguments are carried
through validated Lua literals: hexadecimal integer bit patterns, typed
floating-point expressions, escaped byte strings, and explicit key-value
table entries. The protected Lua parser and call own all allocating Lua
operations. A nil or NaN table key is rejected before entering the VM.

Returned data and call assembly are limited by depth (16), value count
(4,096), and text/value bytes (1 MiB). Hexadecimal byte encoding counts
toward that text limit. Table keys and values are copied, not interned
across calls. Error and overflow paths restore the VM stack for reuse.
