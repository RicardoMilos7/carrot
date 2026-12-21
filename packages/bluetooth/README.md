# bluetooth

Parse Bluetooth Low Energy advertising data and 16-, 32-, or 128-bit UUIDs.
The decoder accepts reassembled payloads up to 1,650 bytes, rejects malformed
element lengths, and skips unknown data types. The complete name takes
precedence over a shortened name. Service and manufacturer data are owned
bytes; conversion to text is only applied to the advertised name.

This checkpoint is the portable data layer of #1346. It does not configure a
radio, scan for devices, or implement an operating-system GATT backend.

Run the fixture tests with `carrot test packages/bluetooth`.
