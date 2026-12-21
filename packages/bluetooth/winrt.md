# Windows BLE central

The Windows backend uses WinRT from the operating system. There is no
dependency on a third-party DLL and no pairing UI. Importing the package
does not contact the radio. The host may not expose Bluetooth LE (for
example, a cloud VM with no controller); a missing adapter does not prove
that a peripheral is unreachable on another machine.

`WinrtDevice.with_device(address, timeout_ms, callback)` resolves the address
and requests uncached service discovery, which prompts Windows to establish
the link. Use the address type from the scanner for random addresses. GATT
services, characteristics and descriptors use session-local handles, not
just UUIDs, so duplicate UUIDs are addressable. Attribute handles must not
be persisted across reconnects. A device callback runs on a dedicated
Windows MTA worker; the calling task parks until it returns. Returning closes
this client's GATT objects before releasing the device. It cannot forcibly
disconnect other Windows clients sharing the physical link.

Characteristic reads and descriptor reads bypass the cache. Characteristic
writes explicitly choose request or command; neither mode silently retries
as the other. Reads and writes are bounded to 512 bytes. Timeouts bound
WinRT operation waits; Windows itself may still complete an operation
already dispatched before cancellation.

```carrot
use bluetooth.{BluetoothError, WinrtAddress, WinrtDevice, uuid16}

fn battery(address: WinrtAddress): Result<Option<u8>, BluetoothError> {
    WinrtDevice.with_device(address, 5000, |device| {
        for service in device.services()?.into_iter() {
            if service.uuid == uuid16(0x180f) {
                for characteristic in device.characteristics(service.handle)?.into_iter() {
                    if characteristic.uuid == uuid16(0x2a19) {
                        let value = device.read_characteristic(service.handle, characteristic.handle)?
                        return Result.Ok(if value.len() == 1 { Option.Some(value[0]) } else { Option.None })
                    }
                }
            }
        }
        Result.Ok(Option.None)
    })
}
```

The WinRT ABI uses the [Microsoft Bluetooth metadata bindings](https://github.com/microsoft/windows-rs/tree/master/crates/libs/windows/src/Windows/Devices/Bluetooth)
and [Windows buffer contract](https://learn.microsoft.com/en-us/windows/win32/api/robuffer/nn-robuffer-ibufferbyteaccess).
Native Bluetooth hardware verification is separate from target compilation.

## Advertisements and notifications

Use `WinrtScan.start(filter, capacity)` for active discovery and
`next` or `next_for` for owned advertisements. A name prefix is
case-sensitive; the service list matches any advertised UUID. A discovery
event is one OS advertisement callback, not a joined inventory entry: a scan
response can carry different data than its original report. Anonymous
advertisements without a selectable Windows address are omitted. Call
`stop` to surface asynchronous failures, including a full queue.

`WinrtDevice.notifications(service, characteristic, mode, capacity, work)`
delivers owned value updates and Windows connection transitions to a bounded
channel while `work` is active. The callback runs on the same connection
worker. Use a receive timeout when the peripheral may be quiet. The stream
selects notification or indication explicitly, closes the queue and removes
handlers on return, and then clears the characteristic configuration. Do
not overlap subscriptions to the same characteristic. The package never
initiates pairing.

To run the read-only radio smoke test, provide a known peripheral address:

```powershell
carrot run packages/bluetooth/fixtures/live_winrt.ct -- 01:23:45:67:89:AB
```

With a peripheral that emits Battery Level notifications, append `--watch`
to enable that specific subscription and require a value within 15 seconds.
No characteristic or descriptor values are written by this fixture.

Use `device.connection_events(capacity, work)` if you need link transitions
without subscribing to a characteristic. WinRT reports changes; the initial
link state is available through `connected`. GATT authentication or encryption
refusals are reported as `AccessDenied` with the ATT result when Windows
exposes it. The service and characteristic discovery/granular write APIs
require Windows 10 version 1703 or later.
