# macOS adapter-state backend

The CoreBluetooth adapter-state probe reports the virtual system adapter only.
It does not scan, connect, transfer attributes, list controllers or
reveal a hardware Bluetooth address. Linux radio operations are separate.

No Bluetooth permission request is made by this probe. It reads
[CBManager.authorization](https://developer.apple.com/documentation/corebluetooth/cbmanager/authorization-swift.type.property)
before creating a manager. Undetermined, denied, and restricted authorization
become Unauthorized. Previously authorized apps must also provide a nonempty
NSBluetoothAlwaysUsageDescription; without it the probe returns an error.
CoreBluetooth's initialization power alert is explicitly disabled.

When authorized, the backend creates a CBCentralManager on a dedicated serial
queue and reads its [reported state](https://developer.apple.com/documentation/corebluetooth/cbmanager/state).
The settling poll can return Unknown or Resetting at its deadline. No device
or security state is inferred from a missing response. The deadline bounds
polling after construction, not OS framework initialization or teardown.

Only short synchronous libdispatch thunks borrow the call's FFI context.
Each thunk is finished before it returns to Carrot. No delegate or persistent
callback is installed. The manager is released on its queue before the queue
and the dynamic library handles are dropped. Timer waits use Carrot sleep.

Verification: unit tests cover raw authorization and manager-state mapping,
including invalid values. The package should type-check with
`carrot check --offline --tests --target x86_64-apple-darwin packages/bluetooth`
and the matching `aarch64-apple-darwin` command. Neither is a live macOS radio
or TCC verification; confirm real missing-permission, powered-off and
previously-authorized powered-on behavior in a signed Mac app before
claiming those paths have run on hardware.

## Owned CoreBluetooth scan

The scan operation is separate from the adapter-state probe:

```carrot
use bluetooth.{CoreBluetooth, ScanFilter}

fn scan() {
    if let Result.Ok(events) = CoreBluetooth.scan_events(ScanFilter.new(), 2000, 32) {
        if let Option.Some(report) = events.recv() {
            println("discovered {}", report.id)
        }
        let _ = events.stop()
    }
}
```

CoreBluetooth uses a per-application peripheral UUID, not the over-the-air
address. Name prefix and service filters apply to the advertised fields.
RSSI, TX power, manufacturer data, service data, UUIDs, and connectability
are optional when not supplied by the operating system. There is no
Bluetooth Classic, peripheral mode, pairing UI, or automatic fallback.

Start creates a dedicated native worker and a CoreBluetooth serial dispatch
queue. Native callbacks retain immutable advertisement records in a fixed
ring and signal a waiting worker. The worker copies records into owned Carrot
values before delivery. Both queues are bounded; overflow terminates the scan with
`BluetoothError.Limit`. Waits on `recv` and `recv_timeout` park Carrot tasks.
Closing the stream or dropping the handle requests stop; `stop` also waits
for the cleanup result. The callback context is revoked on the serial queue
before releasing the delegate and manager. An OS action blocked inside
manager construction/teardown is not timed out by this package.

### Optional real Mac smoke test

Check that the toolchain builds `fixtures/live_corebluetooth.ct` in debug
and release. To test a live radio, put the resulting binary in a signed Mac
application bundle, with `CFBundleExecutable`, `CFBundleIdentifier`, and a
nonempty `NSBluetoothAlwaysUsageDescription` in its Info.plist. Use a host
application with a normal OS-granted Bluetooth authorization. The fixture
does not initiate the permission request or modify any device. On a
powered-on Mac near an advertising peripheral, verify that it prints a
CoreBluetooth identifier and then exits successfully. Verify the denied
authorization, adapter-off, and missing usage-description outcomes separately.
Cross-target object builds exercise both Darwin ABIs, not CoreBluetooth TCC
or a physical radio.

## Owned CoreBluetooth GATT session

Connect with a peripheral ID obtained from a scan in the **same app**.
Keep each discovered attribute handle: the same service or characteristic UUID
can appear twice, so operations are scoped to a session and use the exact
attribute rather than a global UUID lookup.

```carrot
use bluetooth.{BluetoothError, CoreBluetooth, Uuid, uuid16}

fn battery(peripheral: Uuid): Result<Option<u8>, BluetoothError> {
    let mut link = CoreBluetooth.connect(peripheral, 5000, 32)?
    let mut level = Option<u8>.None
    for service in link.services()?.into_iter() {
        if service.uuid == uuid16(0x180f) {
            for characteristic in link.characteristics(&service)?.into_iter() {
                if characteristic.uuid == uuid16(0x2a19) {
                    let bytes = link.read_characteristic(&characteristic)?
                    if bytes.len() == 1 {
                        level = Option.Some(bytes[0])
                    }
                }
            }
        }
    }
    link.close()?
    Result.Ok(level)
}
```

Discovery, reads, and writes are serialized on the OS delegate queue; callers
wait for a private result channel, not on their task worker. Native delegates
correlate each completion with its operation and attribute and wake the worker
through a dispatch semaphore. Late responses after
a timeout cannot satisfy another operation: the connection is canceled and
must be reopened. Database invalidation also requires rediscovery in a new
session. Write-without-response waits until CoreBluetooth accepts new data;
success means that CoreBluetooth accepted the write, not delivery. The worker
does not retry a write it handed to the OS. Apple's individual write lengths
are returned by `write_limits`; the OS does not expose the raw negotiated MTU.
Callbacks and pending output use bounded queues.

`set_notifications` is the CoreBluetooth interface to client configuration.
Updates appear as owned values on the same connection event stream as connect
and disconnect. CoreBluetooth uses the same value callback for a read and a
notification; unsubscribe before reading a notifying characteristic. A
descriptor read accepts raw bytes, converts Apple strings to UTF-8, and
translates known 16-bit numeric values to little endian. Unrecognized value
representations are reported as unsupported rather than being guessed.
ATT permission and encryption-related failures are reported as access denied.
The library does not request authorization or start a pairing flow itself.
Apple controls the behavior when an already authorized host accesses a
peripheral that requires a bond.

The fixture `fixtures/live_corebluetooth_gatt.ct` takes the same app's
CoreBluetooth peripheral UUID as its command-line argument, enumerates
services/characteristics/descriptors, and reads Battery Level if present. For
full hardware validation, use a peripheral you control with separate readable,
writable, and notifiable attributes; verify both write modes, notification
ordering and cancellation, remote disconnect, waiting for write readiness,
and that a timed-out request cannot complete a later operation. Neither the
Darwin cross-object builds nor the radio-free Darwin runtime fixture exercise
TCC, an adapter, or a remote device.
