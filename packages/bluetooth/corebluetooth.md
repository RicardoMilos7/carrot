# macOS adapter-state backend

The CoreBluetooth adapter probe reports the virtual system adapter only.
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
