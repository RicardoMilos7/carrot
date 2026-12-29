# Lua embedding (#1300)

The official package loads the matching Lua 5.4 shared library and owns a
single-threaded state. Loading rejects a different release series before
creating the VM. Copy results before resuming the VM; no native
handles or temporary byte pointers are exposed. A normal call returns
detached typed values. The VM runs trusted application code and is not
sandboxed. Base library functions are opt-in. Math, string, table, utf8 and coroutine each have an independent, idempotent opt-in that preserves VM stack and table identity.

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

## Process-isolated callbacks

The optional ABI-1 C trampoline must resolve the same Lua runtime as the
state. It protects closure creation, uses a raw global table assignment
without metamethods, and stores each callback's native context until
lua_close. Registration never executes a callback. Re-registering a
global name can leave its earlier closure live; the state retains a
bounded 256 callback contexts rather than freeing the old context early.

The Lua function takes one 64 KiB-bounded byte string. Before calling
Carrot, C allocates and roots the Lua output scratch buffer. The host
copies the input, writes it into a private temporary directory, and
starts the configured executable directly with three fixed protocol
arguments and no shell. It waits with an explicit 1–60,000 ms deadline.
A successful child returns one byte-string reply or an explicit error
through the bounded response file. Exit failures, including Carrot doing
a process panic, return an error after the child has exited. The C
trampoline turns that error into a Lua error after the Carrot frame
is gone; a Lua longjmp cannot skip Carrot destructor execution.

This design deliberately isolates the Carrot abort semantics instead
of allowing in-process unwinding. It does not sandbox a trusted worker:
the executable retains the application's ordinary OS privileges. Worker
startup cost belongs to each callback. Different structured protocols
can be carried in the opaque byte string without expanding the C ABI.

The Linux native allocator fixture uses the real Lua allocator ABI, counts
opens and closes, and checks that all blocks are released after dropping
states that have encountered Lua errors and cyclic-table conversion errors.
The positive per-package QA script additionally runs that lifecycle
executable and its allocator shim under AddressSanitizer and LeakSanitizer
in the Linux native acceptance job. Provider setup and leak-check
availability are requirements, not silent skips.
