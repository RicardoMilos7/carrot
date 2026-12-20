# window_handles

Platform window descriptors without a native runtime dependency. The
`window` package re-exports these types and can obtain checked, live handles
from its native event loop. This package does not create, retain or validate a
native window. A descriptor alone does not grant permission to access one.
