# usb

A bounded USB descriptor reader and USB host binding for #1345. The native
transport normally loads a system libusb 1.0 at runtime (Linux, macOS or Win64); it
returns an explicit missing-backend error instead of adding a link-time
requirement. USB permissions and drivers are still managed by the host OS.
`Context.open_library` is unsafe because the caller vouches for the ABI and
trust of a non-system library.

### Optional native link

The `linked` feature instead resolves the reviewed libusb 1.0 declarations
at link time. To opt in, use a checkout or installed package path explicitly:

```toml
[dependencies]
usb = { path = "/path/to/packages/usb", features = ["linked"] }
```

By default, plain `use usb` still uses runtime lookup and needs no SDK at
build time. With `linked`, the target linker must find libusb's development
library (`libusb-1.0` on Linux/macOS, or the `libusb-1.0.lib` import library
on Windows). If your linker needs a search path, use its ordinary mechanisms,
such as `LIBRARY_PATH` or `LIB`. A linked shared library must also be available
at runtime; linking does not imply bundling. `Context.open_library` always
uses the caller's explicit dynamic library even in a linked build. Both
providers share the same descriptor, transfer and lifetime checks.

The private ABI declarations are generated from the reviewed
[libusb 1.0 API subset](bindings/libusb10.h). Regenerate or compare the
checked-in modules with no downloads:

    python3 packages/usb/bindings/regenerate.py --carrot /path/to/carrot --check

Omit `--check` to rewrite them. The native fixture checks that the linked
path reaches a synthetic SDK, not a physical USB device.

Device snapshots own their data. Open a selected snapshot with `Device.open()`
or pass it to `Context.open_device()` to reuse a context. The bus, address and
header must still match. Re-enumerate after unplugging; a snapshot does not
establish a physical device's identity. The handle owns its context and
releases claimed interfaces before closing. Synchronous
control, bulk, and interrupt transfers require an explicit nonzero timeout;
they own their buffers until the call returns.

Use `Context.configuration_descriptor(device, index)` to read a configuration
and its interfaces and endpoints by zero-based index without opening a
handle. It copies libusb's cached descriptor, so it does not send a USB
control request or claim an interface. The device snapshot must still
match. If the provider lacks the cached descriptor functions, the call
returns `Unsupported` instead of opening the device.

```carrot
use usb

fn first_config(context: &usb.Context, device: usb.Device): Result<usb.Configuration, usb.UsbError> {
    context.configuration_descriptor(device, 0)
}
```

`DeviceHandle.configuration_descriptor` reads the descriptor from an
already opened device; `parse_configuration` reads bounded raw bytes.
`DeviceHandle.device_descriptor` reads the standard device header. Use
`string_languages` to discover advertised LANGIDs and `string_descriptor`
to decode a localized UTF-16LE string. These descriptor reads do not
claim interfaces or select a configuration.

Use `Context.port_path(device)` to copy the root-port route without opening
the device. Pass that route to `Context.open_device_at` or
`Context.open_worker_at` to require both the descriptor snapshot and the
exact route to match before native open. Older libraries that do not
export the route API return Unsupported for these operations; the ordinary
open methods are unaffected. A port route identifies a location, not a
specific peripheral.

### From tasks

Direct `DeviceHandle` methods wait on the calling thread. Use `usb.Worker.open`
with a selected snapshot, `Worker.open_by_ids` for the first matching VID/PID,
or `Context.open_worker` to consume an existing context. Opening, descriptor
reads, configuration, interface management, and transfers then run on the
same dedicated native thread; only the calling task waits. `Worker.start` can
also take ownership of an already-open handle. Use `begin_read`,
`begin_write`, `begin_control_in`, or `begin_control_out` for an owned
request you can wait on later. Dropping a request asks libusb to cancel
it. If you drop or close the worker with a request still active, the
request completes with `UsbError.Cancelled` when native cancellation wins
the race. It may instead finish normally; cancellation cannot undo bytes
already moved. Every submitted transfer keeps its handle and buffer
until libusb's completion callback. `drop(worker)` does not wait on a
task thread; `worker.close()` parks until the worker has released its
device. Descriptor and device management operations still drain.
An older provider missing the async transfer API reports `Unsupported`
for worker transfers, without silently using a non-cancellable operation.

```carrot
use usb

fn read_or_close(worker: usb.Worker): Result<List<u8>, usb.UsbError> {
    let mut active = worker
    let pending = active.begin_read(false, 0x81, 64, 250)?
    active.close() // Requests cancellation and waits for native release.
    pending.wait()
}
```

```carrot
use usb

fn read_status(selected: usb.Device): Result<List<u8>, usb.UsbError> {
    let mut device = usb.Worker.open(selected)?
    // These example numbers describe a known interface and bulk endpoint.
    device.configure(1)?
    device.claim(0)?
    let data = device.bulk_read(0x81, 64, 250)
    device.close()
    data
}
```

Call `configuration_descriptor` first if you need to inspect a device's
configuration or endpoints. No worker operation auto-detaches a driver.

On Linux, `DeviceHandle.kernel_driver_active` queries driver state and
`detach_kernel_driver` explicitly detaches an interface's host driver
before claiming it. Release the claim before calling
`reattach_kernel_driver` to restore it, or let handle drop attempt it
after releasing claims. A handle only restores drivers it detached.
Set the configuration first; resetting or reconfiguring a handle while
it owns a detach is rejected. Automatic detachment is never enabled.
These operations return Unsupported when the platform or libusb lacks
the capability.

For an already configured and claimed isochronous interface, use
`DeviceHandle.isochronous_read` or `isochronous_write` with packet sizes.
A batch accepts up to 1024 packets, 1 MiB, and a 1–60,000 ms timeout. The
read result owns the full receive buffer, with batch and per-packet status
and offsets. Short packets do not shift later packets. The overall batch
can complete even if an individual packet timed out. These direct methods
wait for libusb on the calling thread. The parallel methods on `Worker`
park only the calling task. The `begin_isochronous_*` variants return an
owned request that can be waited on later; dropping the request or the
worker asks libusb to cancel active work. Native buffers and the device
stay owned through completion, including cancel/error paths. Some
platforms and device drivers reject isochronous endpoints; open libusb
support does not guarantee hardware support.

`Context.watch_hotplug(options)` consumes a dedicated libusb context and
returns a stream of arrival/removal notifications on Linux and macOS,
when the installed libusb advertises the capability. Windows returns
Unsupported. `HotplugOptions` filters by vendor/product ID and can include
already attached devices. `next()` parks tasks, and events contain an owned
device descriptor, not a handle or stable device identity. A burst can
overflow the bounded queue; `RescanRequired` signals the caller to refresh
using `usb.devices()`. Initial notifications can be duplicated when the
backend is asked to include existing devices. Call `close()` to wait for
callback deregistration and context release.

Check recorded keyboard, storage and composite audio descriptors plus the
synthetic libusb transport, without enumerating or opening physical devices:

    python3 tests/check_usb.py --carrot /path/to/carrot

`packages/usb/src/descriptor_fixtures/README.md` lists the original captures. Windows runs the portable parser suite; the synthetic dynamic
library builds on Linux and macOS. To opt in to a hardware smoke test,
set `CARROT_TEST_USB` to an explicit four-digit hexadecimal `VID:PID` and
connect only one matching test peripheral. The test reads the device and
first configuration descriptors. It never changes configurations, claims
interfaces, detaches drivers, resets devices, or sends output data.

### Linux virtual Gadget Zero

On a disposable Linux runner that already has the `dummy_hcd` host
controller and the standard `g_zero` gadget loaded, give the runner account
access to the virtual USB device node, then run:

    CARROT_TEST_USB_EMULATOR=1 python3 tests/check_usb.py --carrot /path/to/carrot --emulator-only --require-emulator

The check selects exactly one virtual `0525:a4a0` Gadget Zero from the kernel's
bound `dummy_hcd` sysfs topology, not from VID:PID alone. It checks the
complete canonical path and requires libusb to report the same route before
opening the device. It verifies
descriptors, the source/sink control write and read-back, and bulk loopback
on the loopback configuration. It attempts to restore the initial
configuration, never detaches a driver, and never starts or provisions
the emulator. Use an isolated, unshared fixture so no other client issues
control requests or claims the loopback interface during the exchange.

The disposable Linux CI runner enables this check and reports a skip when
the virtual gadget is absent. The local verification command reports a skip
unless explicitly enabled;
`--require-emulator` turns absent provisioning into a failure. A configured
fixture's build, permission, descriptor or transfer error fails the check.
`python3 tests/test_usb_emulator_gate.py` tests selection without touching USB.

The separate GitHub-hosted Linux check attempts to provision this fixture
only when both kernel modules are available and no USB device controller is
already present. It grants the runner access to the verified virtual node
only, runs both profiles, and removes the modules it loaded on exit.
Normal developer checks never provision the emulator.

The mock holds native open and bulk calls until a second task releases them
on a one-worker scheduler. It also checks hotplug, typed descriptor and driver
operations, the isochronous ABI, per-packet results, and cancellation and
transfer ownership. The isochronous lifecycle runs with Carrot's checking
allocator; the mock separately counts native cancellation and deallocation
and checks Linux kernel-driver restore order. It also
checks hotplug capability/registration
errors, overflow recovery, ordered error
delivery, explicit shutdown and drop, and context lifetime. Hardware
discovery and real unplug behavior need platform-specific verification.
