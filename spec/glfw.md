# GLFW context and rendering targets (#1301)

A main-thread GLFW session owns the native library and window records. A
window identifier is valid only while its record is present in that session.

`create_gl_window` requests a minimum OpenGL major/minor version. A Core or
Compatibility profile requires 3.2+, and a forward-compatible context
requires 3.0+. Other version and platform restrictions are left to GLFW
and reported as a native error. Each window starts with fresh hints.
`create_window` keeps the defaults for both OpenGL and no-context windows.

`gl_version` reports the OpenGL version actually created, and refuses a
window without OpenGL. `framebuffer_size` reports pixels for either window
type; logical size can differ on a scaled display. `swap_interval` delegates
to the current context and preserves GLFW errors. The driver may override
a swap interval request.

`gl_proc_address` takes a nonempty printable ASCII function name of up to
256 bytes. It returns an optional opaque address for the current context,
or a GLFW error. It is unsafe to call the address without checking feature
support and using the exact native signature, or to reuse it across context
changes, context destruction or library termination.

The Null-platform example checks pixel dimensions and the error paths
without a display. The OpenGL example checks a real 3.3+ core context,
loads native functions and verifies exact pixel readback. A software
display run is distinct from verification on a hardware driver.
