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
dedicated, privately opened bus. macOS/Windows central providers are not
included yet (#1346).

- [BlueZ adapter and discovery API](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Adapter.rst)
- [systemd sd-bus message API](https://www.freedesktop.org/software/systemd/man/latest/sd_bus_message_read_basic.html)

Run `carrot test packages/bluetooth` for portable decoding and API examples.
Use `python3 tests/check_bluetooth.py --carrot carrot` for the host probe;
add `--release` for that profile. On Linux, add `--require-private-bus` to
require the synthetic BlueZ service on an isolated loopback bus. By default,
the validator never uses the system bus or a radio. Linux developers can
explicitly set `CARROT_TEST_BLUETOOTH` to a test peripheral's six-octet address
to scan for and read that device's Battery Level, if available. The private
bus does not emulate a Bluetooth controller.

Adapter-state queries also have a native default-radio probe on Windows
(WinRT) and macOS (CoreBluetooth). The Darwin probe observes an already
authorized app and does not request access. These probes are not native
scanning or GATT clients; discovery, connection, and GATT operations remain
Linux BlueZ-only. Native non-Linux runtime and radio tests are pending.
