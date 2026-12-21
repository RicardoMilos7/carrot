# SDL3 text input and window events (#1297)

The SDL3 package polls the session's event queue on its owning main
thread. A borrowing iterator provides a bounded batch. Numeric input
and window events allocate nothing. Keyboard-focused text clients
explicitly start and stop input on a live window; an input area and
horizontal caret offset are in window coordinates, not drawable pixels.
The platform can use them to position an IME candidate window or open a
software keyboard. Stale or foreign window handles cannot call SDL.

Committed text and composition text are copied from SDL before polling
another event. Payloads up to 64 KiB become owned UTF-8 strings;
malformed encoding is lossily repaired. Null and oversized payloads
produce `Other` with the native tag. A composition's range preserves
SDL's character counts and `-1` for an unspecified start or length.
The owned text makes `Event` cloneable, not copyable. Unhandled SDL
event types do not expose pointers.

A focus event identifies the SDL window and keyboard focus state.
Pixel-size changes remain distinct from logical window resizes.
Mouse-wheel events normalize `SDL_MOUSEWHEEL_FLIPPED` to the ordinary
scroll direction while preserving fractional deltas and pointer position.

The native dummy-video fixture injects real SDL3 events, checks owned
Unicode and composition ranges, validates structure offsets against
upstream headers, and queries the native input area. Platform-specific
IME behavior and physical input need separate desktop testing.
