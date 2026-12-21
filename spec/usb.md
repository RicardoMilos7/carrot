# USB host devices

Stage 3 issue #1345. USB support is an owned host binding, not USB gadget
emulation or a class driver.

- **USB1. Backend.** The package loads system libusb 1.0 at runtime on Linux,
  macOS, and Win64. A missing backend is explicit. Choosing a non-system
  library is unsafe because the caller vouches for its trust and ABI.
  The opt-in `linked` package feature instead supplies the system library
  through the native `[link]` table and validated generated declarations.
  It does not silently load a different library if linking fails. An
  explicitly chosen path always remains dynamically loaded.
- **USB2. Descriptors.** Portable parsers bound their reads to the declared
  lengths, validate configuration/interface/endpoint structure, and decode
  USB strings as UTF-16LE. String descriptor zero instead yields the
  advertised 16-bit language IDs in wire order. Unknown class descriptors
  are skipped. A device
  snapshot carries its bus/address/speed and owned descriptor fields, not a
  borrowed libusb pointer.
  `Context.configuration_descriptor(device, index)` revalidates the
  snapshot and reads libusb's cached configuration by zero-based index,
  without opening a device handle or issuing a control transfer. It copies
  values within the declared descriptor length and frees the native tree
  exactly once, including on malformed output. A provider without both
  cache entry points reports Unsupported and never opens a device to
  obtain the descriptor.
- **USB3. Ownership.** A device open revalidates its snapshot. The handle
  owns its libusb context; `Device.open` opens a snapshot through the system
  backend without requiring a caller-managed context. A matching snapshot
  does not authenticate physical identity across reconnects. A handle releases
  active interface claims before it closes. Mutating configuration and reset
  require no active claims; changing
  an alternate setting requires the interface to be claimed.
  Libusb may also report the route from the bus root as at most seven
  downstream port numbers. `Context.open_device_at` and
  `Context.open_worker_at` require that exact route as well as a matching
  snapshot; if the route API is unavailable, they report Unsupported instead
  of weakening the match. A route is still a location, not device identity.
- **USB4. Transfers.** Control, bulk, and interrupt operations are bounded
  and require a nonzero timeout. Read/write directions and endpoint IDs are
  validated. Transfer buffers remain alive during the synchronous call and
  only the reported prefix is returned. Native error results are not retried
  automatically.
- **USB5. Task parking.** A `Worker` owns the handle on a dedicated native
  thread and parks Carrot tasks on bounded channels during open, configuration,
  interface management, descriptor reads and transfers. `Worker.open` opens a
  selected snapshot, `Worker.open_by_ids` opens the first matching VID/PID,
  `Context.open_worker` consumes an existing context, and `Worker.start`
  receives an already open handle. Failed opens fully release the owned
  context. The direct `DeviceHandle` APIs still wait on the current thread.
  Every command owns its request and reply channel; an abandoned reply cannot be consumed by a
  later request. Ordinary worker transfers use libusb's asynchronous
  control, bulk and interrupt operations, including the little-endian
  control setup and a data-only count. If the necessary entry points
  are missing, the worker reports Unsupported instead of issuing a
  synchronous transfer. Pending request values do not borrow the worker.
  Dropping a request, or closing or dropping its worker, requests
  cancellation. Cancellation can race with completion and is not an
  atomic rollback of transferred bytes. A queued cancelled transfer is
  not submitted. Outstanding buffers and the handle remain owned
  through callback completion even after a dispatch or cancellation
  error. Explicit close parks until release; dropping the worker
  does not wait on the calling task thread. Management and descriptor
  commands remain synchronous on the dedicated worker and drain.
  Worker transfers require a timeout of 1–60,000 milliseconds.
- **USB6. Hotplug.** `Context.watch_hotplug` consumes a dedicated context
  on Linux and macOS, given a libusb backend that advertises hotplug
  support. Windows and backends without the capability or symbols return
  Unsupported. Native callbacks copy descriptors only; no native pointer
  is exported. A 64-event channel transports events to tasks. Overflow
  or a callback descriptor-read error requires re-enumerating and is
  signaled by RescanRequired. Including attached devices can yield initial
  duplicates. Queued notifications precede an event-loop error. Explicit
  close waits for deregistration and context release; drop requests
  shutdown and lets the native thread perform cleanup.
- **USB7. Isochronous batches.** An already-configured interface can
  submit up to 1024 packets, 1 MiB, with a 1–60,000 ms timeout. Batch and
  packet completion statuses are separate. A short packet never shifts
  the offsets of later packets. A native submission is not freed until
  its callback reports completion, including after event errors and
  cancellation. Libusb or the device driver may refuse a request. The
  direct API waits on the calling thread. `Worker` parks tasks and offers
  owned isochronous requests that can outlive a borrow of the worker.
  Dropping the request or shutting down the worker cancels any in-flight
  isochronous submission and lets the worker reap the completion; queued
  cancelled requests are not submitted.
- **USB8. Kernel drivers.** Linux systems with libusb detach capability
  can query, explicitly detach and explicitly reattach an interface's
  driver. A handle records successful detaches and does not restore
  unrelated interfaces. Configuration and reset require no owned detach;
  reattachment requires a released interface. Drop releases claims
  before attempting restoration. Explicit reattach can return an OS
  error and a failed reattach leaves its ownership record intact.
  Other platforms return Unsupported; claims never detach automatically.
- **USB9. Not shipped.** Continuous isochronous streaming and automatic
  driver switching are outside this batch API. The default verification
  opens neither a physical device nor an emulated gadget.

Verification: `python3 tests/check_usb.py --carrot /path/to/carrot` runs the
portable parser suite in debug and release, including recorded keyboard, flash
storage and composite audio configurations. The [fixture sources](../packages/usb/src/descriptor_fixtures/README.md)
document the capture provenance. On Linux and macOS the same gate runs the
synthetic native transport, events, overflow, terminal errors, and lifetime
checks. The cached-descriptor fixture proves stale and out-of-range snapshots
are refused, malformed owned trees are released, missing release symbols
are rejected before allocation, and no device open happens. The ordinary and isochronous ownership and in-flight cancellation fixtures
run under the checking allocator in both profiles. The ordinary fixture
checks a dropped request, a queued request that must not submit during
close, retained buffers through a native callback, and exact teardown
after both explicit close and worker drop. There is no physical USB enumeration or transfer in the default gate.
The same profiles link a synthetic SDK with the optional feature and compare
the public descriptor's layout with the generated native record. For SDK
maintenance, `python3 packages/usb/bindings/regenerate.py --carrot /path/to/carrot --check`
detects generated declaration or link-table drift without downloading headers.
The disposable Linux CI runner checks for a preprovisioned dummy_hcd/g_zero
control and bulk fixture and skips if it is absent. A similarly provisioned
local runner can opt in with `CARROT_TEST_USB_EMULATOR=1`; use
`--require-emulator` to make missing provisioning fail. The fixture
requires the kernel's bound virtual topology and libusb's reported port
route to agree. The runner neither loads modules nor operates on physical
devices.
