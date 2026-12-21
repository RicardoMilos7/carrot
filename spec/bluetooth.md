# Bluetooth Low Energy central

Stage 3 issue #1346. Portable advertising data is independent of the Linux
BlueZ central.

- **BTLE1. AD decoding.** Decode length-prefixed structures in a reassembled
  packet of at most 1,650 bytes. A zero length is padding. Reject truncation
  and invalid lengths for known structures. Ignore unknown kinds. Complete
  names outrank shortened names; textual names replace malformed UTF-8.
  Service/manufacturer payloads are owned bytes.
- **BTLE2. UUIDs.** A 16- or 32-bit hexadecimal Assigned Number expands into the
  Bluetooth base UUID. Full forms use the official UUID package. Multi-byte
  advertising values use little-endian wire order.
- **BTLE3. Linux central.** Only explicit `Bluez.open` opens a system bus
  connection. The runtime-bound libsystemd backend targets `org.bluez` and
  validates canonical object paths under `/org/bluez`. Discovery requests
  select the LE transport; discovery, connection, and writes are explicit
  actions. `ScanFilter` sends UUID and prefix hints and filters the BlueZ cache
  again locally against the selected adapter, name, and advertised UUIDs.
  Managed-object snapshots are bounded and owned. Device records expose
  optional address, RSSI, TX power and service/manufacturer data where known.
  GATT records expose parent paths, characteristic flags and optional MTU.
  A method timeout
  limits a synchronous call; it does not make the worker nonblocking.
- **BTLE4. GATT.** Read and write data on explicitly selected characteristic or
  descriptor paths. Characteristic writes select request or command. Backend
  errors are propagated, not retried as another form of write. Authorization
  and authentication refusals report `AccessDenied`; BlueZ does not reliably
  distinguish "pairing needed" from a permission policy using that error.
  The package exposes the available `Paired` property but never initiates pairing.
- **BTLE5. Value stream.** `Bluez.notifications` explicitly starts a notification
  session on one selected characteristic. A worker-owned system bus installs
  a BlueZ sender and exact path match before StartNotify, and forwards owned
  `Value` changes to a bounded channel. Notification, indication and read
  updates use the same OS property; the stream does not invent a distinction.
  Full queues terminate with `Limit`; stop releases the session, and waiting on
  values or completion parks only the calling task.
- **BTLE6. Device stream.** `Bluez.scan_events` gives one owned OS worker
  its own discovery session and listens for BlueZ device object additions and
  property changes. It reads a changed device's latest properties and applies
  the requested name and service filters before sending advertisement updates.
  BlueZ may coalesce radio reports. Adapter-local Connected transitions are
  separate events and do not depend on the advertisement filter. A full
  event queue terminates with `Limit`; stop releases this scan only.
- **BTLE7. Task dispatch.** `Bluez.on_worker` runs ordinary method operations
  against a new, worker-owned bus and returns the result through a channel.
  The caller parks while the worker is in an OS call. Direct calls on an
  existing `Bluez` still use their synchronous contract.
- **BTLE8. Not shipped.** Windows/macOS providers and native virtual-controller
  integration remain follow-ups.

Verification: `carrot test packages/bluetooth` covers AD, UUIDs, and path bounds.
`python3 tests/check_bluetooth.py --carrot carrot` verifies the host boundary.
On Linux, `--require-private-bus` also demands real sd-bus messaging against a
synthetic BlueZ service on container loopback. This fixture uses no system bus
or controller. Physical discovery, connect, and optional Battery Level read
only run on Linux when an explicit `CARROT_TEST_BLUETOOTH` address is supplied.

Adapter-state queries also have a native default-radio probe on Windows
(WinRT) and macOS (CoreBluetooth). The Darwin probe observes an already
authorized app and does not request access. These probes are not native
scanning or GATT clients; discovery, connection, and GATT operations remain
Linux BlueZ-only. Native non-Linux runtime and radio tests are pending.
