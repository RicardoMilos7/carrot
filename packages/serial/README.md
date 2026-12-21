# serial

This #1347 checkpoint supplies owned, reactor-backed serial ports for the
Linux and macOS termios ABIs, plus a Win32 communications backend. It enumerates
candidate device paths without opening them, sets the common speed/data-bit/
parity/stop/flow settings, and supports exclusive opening, DTR/RTS, modem
status, queue counts and clearing, draining, and a break. Reads and writes
implement the standard interfaces and use their configured timeouts.

Set exclusivity when opening. Only explicit tty paths are accepted; the OS
still enforces device permissions. Windows requires exclusive opening.
`port_info()` reads optional USB metadata from Linux sysfs, Windows SetupAPI, and the
[macOS IOKit registry](https://developer.apple.com/library/archive/documentation/DeviceDrivers/Conceptual/WorkingWSerial/WWSerial_SerialDevs/SerialDevices.html).
Linux uses termios2 for custom rates; macOS requests custom rates through
IOSSIOSPEED. These require support from the serial driver. The PTY regressions verify traffic
in both directions, queue counts, a read timeout, and single-worker
reactor progress. The Windows and macOS consumer paths type-check;
Windows virtual ports and macOS hardware were not tested. See the [Win32 timeout
contract](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-commtimeouts).

    python3 tests/check_serial.py --carrot /absolute/path/to/carrot

For a real loopback, set `CARROT_TEST_SERIAL` to an explicitly connected port.
Set `CARROT_TEST_SERIAL_RX` as well for a paired receiver (for example com0com).
The optional test sends eight known binary bytes and does not discover attached hardware.
