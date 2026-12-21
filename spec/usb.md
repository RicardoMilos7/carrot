# USB host devices

Stage 3 issue #1345. USB support is a synchronous host binding, not USB gadget
emulation or a class driver.

- **USB1. Backend.** The package loads system libusb 1.0 at runtime on Linux,
  macOS, and Win64. A missing backend is explicit. Choosing a non-system
  library is unsafe because the caller vouches for its trust and ABI.
- **USB2. Descriptors.** Portable parsers bound their reads to the declared
  lengths, validate configuration/interface/endpoint structure, and decode
  USB strings as UTF-16LE. Unknown class descriptors are skipped. A device
  snapshot carries its bus/address/speed and owned descriptor fields, not a
  borrowed libusb pointer.
- **USB3. Ownership.** A device open revalidates its snapshot. The handle
  owns its libusb context; it releases active interface claims before it
  closes. Mutating configuration and reset require no active claims; changing
  an alternate setting requires the interface to be claimed.
- **USB4. Transfers.** Control, bulk, and interrupt operations are bounded
  and require a nonzero timeout. Read/write directions and endpoint IDs are
  validated. Transfer buffers remain alive during the synchronous call and
  only the reported prefix is returned. Native error results are not retried
  automatically.
- **USB5. Task parking.** A `Worker` owns the handle on a dedicated native
  thread and parks Carrot tasks on bounded channels. Every command owns its
  request and reply channel; an abandoned reply cannot be consumed by a
  later request. Dropping the worker closes the command queue. Outstanding
  native buffers remain owned by the worker through completion. Explicit
  close waits until the handle is released. Worker transfers require a
  timeout of 1–60,000 milliseconds.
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
- **USB7. Not shipped.** Isochronous I/O and automatic kernel-driver
  detachment are follow-ups. The verification fixture contacts no device.

Verification: `carrot test packages/usb` covers binary formats and malformed
values. `packages/usb/fixtures/check_mock.sh carrot` runs the synthetic native
transport, events, overflow, terminal errors, and lifetime checks.
