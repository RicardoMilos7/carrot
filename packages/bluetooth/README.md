# bluetooth

Parse Bluetooth Low Energy advertising data and 16-, 32-, or 128-bit UUIDs.
The decoder accepts reassembled payloads up to 1,650 bytes, rejects malformed
element lengths, and skips unknown data types. The complete name takes
precedence over a shortened name. Service and manufacturer data are owned
bytes; conversion to text is only applied to the advertised name.

Use `bluetooth.adapters(timeout_ms)` for worker-backed adapter state. The Linux
`Bluez` central loads the system sd-bus library at runtime. It can
snapshot adapters and known devices, start/stop an LE discovery session,
connect/disconnect an explicitly selected device, inspect managed GATT
objects, and read/write characteristics and descriptors. Filter LE discovery
with `ScanFilter` and inspect matching devices with `devices_matching`; BlueZ
may merge radio filters across applications, so filtering cached results is a
separate step. Cached advertisements include RSSI, TX power, service UUIDs,
and manufacturer/service data when BlueZ supplies them. The `services`,
`characteristics`, and `descriptors` methods follow explicit GATT parent paths;
characteristic snapshots include available flags and optional MTU. Writes can
request acknowledgement or use a command. `AccessDenied` reports a BlueZ
authorization refusal that may require pairing in the operating system; the
package does not initiate pairing. Calls have a finite
timeout and may block their calling worker. Importing the package does not
contact the service. Use `Bluez.notifications` on a connected characteristic
for a bounded stream of owned value updates; BlueZ uses this property for
notifications, indications, and successful reads. The stream parks the
calling task and uses a separate worker-owned bus. Call `stop()` to release
the subscription and report its final status, including queue overflow.
Use `Bluez.scan_events` to receive filtered live advertisement updates and
adapter-local connection/disconnection events. BlueZ may coalesce radio
packets, so an event represents its latest cached advertising properties.
The older synchronous methods still block their calling worker; use
`Bluez.on_worker` to run a task-parking sequence of those operations on a
dedicated, privately opened bus.

- [BlueZ adapter and discovery API](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Adapter.rst)
- [systemd sd-bus message API](https://www.freedesktop.org/software/systemd/man/latest/sd_bus_message_read_basic.html)

Run `carrot test packages/bluetooth` for portable decoding and API examples.
Use `python3 tests/check_bluetooth.py --carrot carrot` for the host probe;
add `--release` for that profile. On Linux, add `--require-private-bus` to
require the synthetic BlueZ service on a private Unix bus. By default,
the validator never uses the system bus or a radio. Linux developers can
explicitly set `CARROT_TEST_BLUETOOTH` to a test peripheral's six-octet address
to scan for and read that device's Battery Level, if available. The private
bus does not emulate a Bluetooth controller.

## Native Windows and macOS central

- **Windows WinRT** (see `packages/bluetooth/winrt.md`): scan for advertisements, open an explicitly
  selected address, discover services, read and write characteristics and
  descriptors, and receive value and connection events. The worker-owned
  session queries the OS-reported MTU.
- **macOS CoreBluetooth** (see `packages/bluetooth/corebluetooth.md`): use the OS-issued peripheral
  identifier, not a MAC address. The scan and GATT sessions run callbacks on
  a dedicated dispatch queue and expose bounded, task-parking event streams.
  Read/write and notifications require an already authorized host, and the
  API reports write limits instead of inventing an MTU.

The CI probe builds the platform-specific smoke examples without opening either
radio. Opt-in Windows hardware testing uses an explicit six-octet test
peripheral through `CARROT_TEST_BLUETOOTH`. macOS physical tests require the
signed, authorized fixture app described in the platform guide. Neither native
backend runs pairing UI or claims physical-device verification from a build.
