# bluetooth

Parse Bluetooth Low Energy advertising data and 16-, 32-, or 128-bit UUIDs.
The decoder accepts reassembled payloads up to 1,650 bytes, rejects malformed
element lengths, and skips unknown data types. The complete name takes
precedence over a shortened name. Service and manufacturer data are owned
bytes; conversion to text is only applied to the advertised name.

The Linux `Bluez` central loads the system sd-bus library at runtime. It can
snapshot adapters and known devices, start/stop an LE discovery session,
connect/disconnect an explicitly selected device, inspect managed GATT
objects, and read/write characteristics and descriptors. Filter LE discovery
with `ScanFilter` and inspect matching devices with `devices_matching`; BlueZ
may merge radio filters across applications, so filtering cached results is a
separate step. Cached advertisements include RSSI, TX power, service UUIDs,
and manufacturer/service data when BlueZ supplies them. The `services`,
`characteristics`, and `descriptors` methods follow explicit GATT parent paths;
characteristic snapshots include available flags and optional MTU. Writes can
request acknowledgement or use a command. Calls have a finite
timeout and may block their calling worker. Importing the package does not
contact the service. Use `Bluez.notifications` on a connected characteristic
for a bounded stream of owned value updates; BlueZ uses this property for
notifications, indications, and successful reads. The stream parks the
calling task and uses a separate worker-owned bus. Call `stop()` to release
the subscription and report its final status, including queue overflow.
Use `Bluez.scan_events` to receive filtered live advertisement updates and
adapter-local connection/disconnection events. BlueZ may coalesce radio
packets, so an event represents its latest cached advertising properties.
The older synchronous methods still block their calling worker.
macOS/Windows central providers are not included yet (#1346).

- [BlueZ adapter and discovery API](https://github.com/bluez/bluez/blob/master/doc/org.bluez.Adapter.rst)
- [systemd sd-bus message API](https://www.freedesktop.org/software/systemd/man/latest/sd_bus_message_read_basic.html)

Run `carrot test packages/bluetooth` for the portable fixtures. On Linux,
`packages/bluetooth/fixtures/check_mock.sh carrot` starts a synthetic BlueZ
service on an isolated loopback bus to check the native method and codec
round-trip. It never uses the real system bus or a radio.
