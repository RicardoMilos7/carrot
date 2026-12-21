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
from UTF-16LE. The synchronous calls may block their calling worker; task
parking helpers, hotplug and isochronous I/O are not included yet.

Linux fixture commands, with a synthetic libusb that never touches a device:

    carrot test packages/usb
    cc -std=c11 -Wall -Wextra -Werror -fPIC -shared packages/usb/fixtures/mock_libusb.c -o /tmp/mock_libusb.so
    carrot run packages/usb/fixtures/mock_transport.ct -- /tmp/mock_libusb.so
