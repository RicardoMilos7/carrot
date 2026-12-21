# bluetooth

Parse Bluetooth Low Energy advertising data and 16-, 32-, or 128-bit UUIDs.
The decoder accepts reassembled payloads up to 1,650 bytes, rejects malformed
element lengths, and skips unknown data types. The complete name takes
precedence over a shortened name. Service and manufacturer data are owned
bytes; conversion to text is only applied to the advertised name.

## Scan from a task

`bluetooth.Scan` gives Linux, Windows, and macOS one discovery API. Pass a
selected record from `bluetooth.adapters(timeout_ms)`. On Linux it selects a
BlueZ adapter; on Windows and macOS the OS watcher owns adapter selection.
The name filter is a case-sensitive prefix and a nonempty service filter
matches any listed advertised UUID. `recv_timeout` distinguishes no report
within the interval (`Empty`) from a finished stream (`Closed`); call `stop`
to get any terminal error, including queue overflow.

```carrot
use std.channel.TryRecv
use bluetooth.{AdapterInfo, BluetoothError, Scan, ScanEvent, ScanFilter, ScanReport, uuid16}

fn first_battery_report(adapter: &AdapterInfo): Result<Option<ScanReport>, BluetoothError> {
    let filter = ScanFilter { name_prefix: Option.None, services: List.from([uuid16(0x180f)]) }
    let scan = Scan.start(adapter, filter, 2000, 32)?
    let found = match scan.recv_timeout(time.Duration.from_secs(1)) {
        TryRecv.Value(ScanEvent.Advertisement(report)) => Option.Some(report),
        _ => Option.None,
    }
    scan.stop()?
    Result.Ok(found)
}
```

The report keeps the native `PeripheralId`: a BlueZ object path for
`Bluez.connect`, a WinRT address with its address type for
`WinrtDevice.with_device`, or a CoreBluetooth UUID for `CoreBluetooth.connect`.
`ScanReport.address()` is optional and is never a substitute for the native
identifier. BlueZ can emit link transitions in the scan stream; WinRT and
CoreBluetooth emit link transitions on their connection sessions instead.
A report may reflect coalesced OS data, not a unique over-the-air packet.

## Use an owned GATT session

Pass a scan report's `PeripheralId` to `GattConnection.connect` to establish
a GATT session on its worker. On Linux this opts in to a device-wide BlueZ
connection, then waits for service discovery within the supplied timeout;
use `GattConnection.open` to adopt a peer that is already connected and
resolved instead. Windows and macOS open a native session for either method.
BlueZ may choose the bearer on dual-mode hardware; the portable API never
chooses it for the caller. Timeouts, close, and drop never call BlueZ's
device-wide `Disconnect`; if the app needs to close the shared link explicitly,
use `Bluez.disconnect` through `Bluez.on_worker`. Neither method asks for pairing.

Each request parks its calling task while the backend runs. Keep the
exact attributes returned by discovery: two services with the same UUID
can be different instances, and attributes cannot be reused on another
session. Reopen and rediscover after a link loss. Characteristic and
descriptor values are bounded to 512 bytes. ATT *request* and *command*
write modes do not substitute for each other. Use `link.limits(&characteristic)?`
to read the native transport limits: BlueZ and WinRT may report an ATT MTU;
CoreBluetooth exposes maximum request/command payloads instead. A raw MTU
is not a write-payload ceiling and the API never uses it to invent one.
On Linux, `link.bluez_notifications(&characteristic, 32)?` returns the
same owned value stream as `Bluez.notifications` without exposing a native
path. It has a separate worker, so GATT calls can continue while it is
open. Call `stop` to release the subscription and report its final status;
it is independent of the GATT connection and never disconnects the
device. On Windows, `link.winrt_notifications(&characteristic, mode, 32)?`
opens a stream of owned values and link events while normal GATT calls
continue. Its registration stays on the owning COM worker, and closing
the GATT session also closes this stream. Use `stop` to check stream
cleanup, including callback overflow. Only one stream per GATT connection
is supported; don't subscribe to that characteristic through another
client at the same time. macOS uses the read-only Apple event receiver
described below.

```carrot
use bluetooth.{BluetoothError, GattConnection, PeripheralId, uuid16}

fn battery_level(id: PeripheralId): Result<Option<u8>, BluetoothError> {
    let mut link = GattConnection.connect(id, 5000)?
    for service in link.services()?.into_iter() {
        if service.uuid() != uuid16(0x180f) {
            continue
        }
        for item in link.characteristics(&service)?.into_iter() {
            if item.uuid() == uuid16(0x2a19) {
                let bytes = link.read_characteristic(&item)?
                link.close()?
                return Result.Ok(if bytes.len() == 1 { Option.Some(bytes[0]) } else { Option.None })
            }
        }
    }
    link.close()?
    Result.Ok(Option.None)
}
```

## Linux BlueZ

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

## Linux virtual HCI end-to-end gate

Use a disposable Linux runner with no physical Bluetooth adapters, two
already powered btvirt adapters, and a private bluetoothd connected to a
runner-owned Unix D-Bus socket. The socket must be immediately inside a
private directory (mode 0700). Provision the adapters and daemon in an
isolated guest, not on a developer host. The fixture build needs a C compiler
and libsystemd; the live check also uses Python D-Bus (dbus) and PyGObject (gi).

Pass the names of the virtual central and peripheral in that order. Pass
the PID of the **private** bluetoothd process, not the PID of the bus daemon.
For example, with `private_bluez_pid` from the process you provisioned:

    CARROT_TEST_BLUETOOTH_VHCI=hci0:hci1 \
      CARROT_TEST_BLUETOOTH_VHCI_BUS=/path/to/private/bus.sock \
      CARROT_TEST_BLUETOOTH_VHCI_DAEMON_PID="$private_bluez_pid" \
      python3 tests/check_bluetooth.py --carrot /path/to/carrot --virtual-hci-only --require-virtual-hci

The harness refuses physical HCI devices and non-private bus sockets. It
confirms that the already-running daemon owns `org.bluez` without activating
it, and rejects changes to the socket, controllers, or service owner during
the run. It records an LE advertisement, opens a portable `GattConnection`
on the resolved link, and verifies GATT discovery, binary read/write, and
byte-for-byte notifications. It also checks that a separate session rejects
the old attribute handle and that closing a client leaves the independently
owned subscription alive. The scripted peripheral registers its application
and advertisement on the other virtual controller. The harness does not
create HCI controllers, start or reconfigure bluetoothd, or power adapters.

Without explicit provisioning the check reports a skip.
The --require-virtual-hci flag makes missing prerequisites fail. Once the fixture
is present, build, registration, connection or data errors fail rather
than skip. Add --release for the release profile. In ordinary Linux CI,
`--build-virtual-hci-only` compiles and links the shim and central in both
profiles without opening a bus or using controllers; it is not a live pass.
The topology, socket, and daemon-owner self-tests also run without a radio.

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

On macOS, with a portable `GattConnection`, take its single
`take_apple_events()` receiver before calling
`set_apple_notifications(characteristic, true)`. The read-only receiver
reports link changes and typed updates for the exact characteristic; it
does not keep the connection open. Read the bounded stream while updates
are enabled, and disable updates before discarding the receiver or reading
the subscribed characteristic directly. CoreBluetooth shares one native
callback for notifications and read replies, so the connection rejects a
direct read while that characteristic is subscribed.

The CI probe builds the platform-specific smoke examples without opening either
radio. Opt-in Windows hardware testing uses an explicit six-octet test
peripheral through `CARROT_TEST_BLUETOOTH`. The Windows live fixture
also accepts `--owned-watch` to test a Battery Level stream alongside a
read. On macOS, `tests/check_bluetooth.py --prepare-macos-app` builds the
fixture. Its explicit `--macos-app` mode validates and runs the signed,
already authorized fixture from the [platform guide](corebluetooth.md).
Neither native
backend runs pairing UI or claims physical-device verification from a build.
