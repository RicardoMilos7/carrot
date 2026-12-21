# usb

A bounded USB descriptor reader and USB host binding for #1345. The native
transport loads a system libusb 1.0 at runtime (Linux, macOS or Win64); it
returns an explicit missing-backend error instead of adding a link-time
requirement. USB permissions and drivers are still managed by the host OS.
`Context.open_library` is unsafe because the caller vouches for the ABI and
trust of a non-system library.

Device snapshots own their data. Opening a device consumes its context, and
a device handle releases claimed interfaces before closing. Synchronous
control, bulk, and interrupt transfers require an explicit nonzero timeout;
they own their buffers until the call returns. Configuration descriptors
can be parsed from bounded raw bytes, and string descriptors are decoded
from UTF-16LE. Direct methods are synchronous. Move a handle into
`usb.Worker` to park Carrot tasks on a dedicated native transfer worker.
Each request owns its bytes and a separate reply channel; dropping the
worker closes the queue without freeing an active transfer. Explicit
`close()` waits for release. Hotplug and isochronous I/O remain follow-ups.

Linux fixture commands, with a synthetic libusb that never touches a device:

    carrot test packages/usb
    cc -std=c11 -Wall -Wextra -Werror -fPIC -shared packages/usb/fixtures/mock_libusb.c -o /tmp/mock_libusb.so
    carrot run packages/usb/fixtures/mock_transport.ct -- /tmp/mock_libusb.so

The native mock also gates a transfer on a second task with only one task
worker, demonstrating that the first task parks while the mock is waiting.
