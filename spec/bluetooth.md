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
- **BTLE3. Linux central.** Only explicit client operations open a system bus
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
- **BTLE8. Windows.** The WinRT provider delivers owned advertising packets,
  and opens explicitly selected device addresses in a dedicated COM apartment.
  It supports GATT discovery, characteristic and descriptor transfer, bounded
  notification and indication streams, connection changes, and optional MTU.
  Attribute handles belong to one device session; WinRT access and ATT status
  are translated without starting pairing.
- **BTLE9. macOS.** CoreBluetooth uses OS-issued peripheral identifiers and a
  serial Objective-C delegate queue. Advertisement and GATT operations copy
  native payloads into owned values. Connections serialize operations,
  reject stale attribute tokens, and expose write limits rather than MTU.
  Usage-description and OS authorization must already be present.
- **BTLE10. Verification.** `carrot test packages/bluetooth` covers advertising,
  UUID, COM event/refcount and CoreBluetooth delegate/attribute fixtures.
  `python3 tests/check_bluetooth.py --carrot carrot` checks platform boundaries
  and builds the native OS smoke examples without using a radio. Linux
  `--require-private-bus` also demands real sd-bus messaging against a
  synthetic BlueZ service on a private Unix socket, not a virtual HCI controller.
  Linux CI also builds both profiles of the virtual fixture with
  `--build-virtual-hci-only`, which never opens a bus or uses controllers.
  The separately provisioned Linux `--require-virtual-hci` gate selects two
  explicit virtual controllers, refuses any physical HCI device, and verifies
  the private socket and running BlueZ daemon's identity against the supplied
  PID. It runs LE advertising, portable GATT read/write/notification, and
  session ownership checks only against that provisioned fixture.
  It does not configure controllers or the daemon. Physical tests are explicit
  and use the platform's documented fixture. On macOS the validator can build
  an unsigned test app without a radio; the separate hardware mode validates
  the trusted local app's signature, refuses CI, and only connects to an
  explicitly selected CoreBluetooth UUID. Name-based discovery is scan-only.

- **BTLE11. Portable scan.** `Scan.start` selects the native scan stream for
  a local `AdapterInfo`. Linux selects the given HCI adapter; Windows and
  macOS use the OS-managed central. A common filter bound is 64 service UUIDs
  and a NUL-free 248-byte name prefix. The queue holds 1–256 events. Startup
  accepts 1–30,000 milliseconds without setting a lifetime limit. A Windows
  startup wait that expires requests cleanup without releasing live COM
  objects from the calling thread. `recv_timeout` distinguishes `Empty`
  from a drained `Closed`; `stop` returns the provider's final status.
  Reports keep the native peer identifier and owned advertisement data,
  with absent fields left unknown. Adapter-local scan connection events are
  BlueZ-only; other providers emit these on active GATT connections.


- **BTLE12. Portable GATT client.** `GattConnection.open` uses the selected
  `PeripheralId`. WinRT creates and releases the client on one MTA; CoreBluetooth
  uses its serialized owned connection. On BlueZ it adopts an already-connected
  peer with resolved services and releases only its local client. The separate
  opt-in `GattConnection.connect` requests BlueZ Device1.Connect if needed and
  waits for both Connected and ServicesResolved. It installs an exact-device
  property match before its first read; the connection and service discovery
  share a startup deadline on the worker. On Windows and macOS it is equivalent
  to `open`. Neither portable operation disconnects a shared BlueZ link on
  error, close, or drop; applications explicitly disconnect it using `Bluez`.
  Discovery and read/write commands are serialized and waits park the task.
  Attribute handles carry the local session and kind and preserve native
  identity, including duplicate UUIDs. Values are owned and at most 512 bytes.
  Characteristic writes distinguish request from command; portable descriptor
  writes exclude the client configuration descriptor. `limits` queries BlueZ's
  selected characteristic and WinRT's selected service for a native ATT PDU
  size if exposed. CoreBluetooth instead reports request and command payload
  sizes capped at the package's 512-byte bound. Missing values are not
  inferred or replaced with another provider's values.
  `bluez_notifications` starts the existing, separately worker-owned
  value stream using an exact session-local characteristic. The queue holds
  1–256 values of at most 512 bytes each; it can remain open while the
  GATT client runs other commands or closes. Stop only releases the
  subscription. `winrt_notifications` retains one native registration set
  per GATT connection, with a choice of notification or indication, and
  copies values and link transitions to a task-parking stream of at most
  256 events. It continues to serve GATT commands while the subscription
  is active. Stop, drop, callback fault, and GATT session close request
  owner-thread cleanup. Windows native interfaces never cross the MTA;
  async faults or removal failures surface on explicit stop.
  On macOS, `take_apple_events` gives one read-only receiver
  for the portable connection's native owned events. It must be taken before
  enabling `set_apple_notifications`. The receiver does not own the native
  registrations; the client disables them explicitly or closes the portable
  connection. Direct reads of a subscribed characteristic are rejected
  because CoreBluetooth cannot correlate their replies with a separate
  callback, and its update events do not distinguish notifications from
  indications. Normal tests verify the request queue under a single worker,
  exact write modes, and rejection of foreign attributes.
  The private BlueZ fixture also checks data transfer, the selected
  characteristic's transport limits, delivery alongside an active GATT request
  and after local GATT close, and that local release leaves the peer connected.
