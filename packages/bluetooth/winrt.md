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
