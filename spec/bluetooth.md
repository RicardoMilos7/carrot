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
  errors are propagated, not retried as another form of write. The package
  does not initiate pairing.
- **BTLE5. Not shipped.** Windows/macOS backends, async task parking, event
  streams, notifications, and hardware-specific controls remain follow-ups.

Verification: `carrot test packages/bluetooth` covers AD, UUIDs, and path bounds.
`packages/bluetooth/fixtures/check_mock.sh carrot` uses real sd-bus messaging
against a synthetic BlueZ service on container loopback. It never uses the
system bus or a radio.
