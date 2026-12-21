# raylib input sampling and window lifecycle (#1296)

A session owns native raylib resources on the designated main
thread. Keyboard, mouse and gamepad queries require an open window and
read the previous native event poll. Button state distinguishes held,
pressed and released. A missing gamepad returns None, not a released
button; out-of-range keys, pads and buttons return InvalidArgument.
Mouse wheel state copies both fractional axes.

`close_window` unloads models, fonts and textures before closing the
native window. It invalidates their IDs, but retains CPU images and the
audio context. The session can create another window and upload textures
again without reusing IDs. The ordinary session destructor uses the same
close path. Drawing scope cleanup runs after explicit callback errors,
so a failed draw does not prevent the next frame.

The hidden-window conformance example checks neutral software input,
real OpenGL resource cleanup and window reopen, stale GPU resource
refusal, and recovery after a draw error using Linux Xvfb and Mesa
llvmpipe. It does not claim physical GPU, gamepad or mouse verification.
