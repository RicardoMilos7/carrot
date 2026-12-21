# serial

This #1347 checkpoint supplies owned, reactor-backed serial ports for the
Linux and macOS termios ABIs, plus a Win32 communications backend. It enumerates
candidate device paths without opening them, sets the common speed/data-bit/
parity/stop/flow settings, and supports exclusive opening, DTR/RTS, modem
status, queue counts and clearing, draining, and a break. Reads and writes
implement the standard interfaces and use their configured timeouts.

Set exclusivity when opening. Only explicit tty paths are accepted; the OS
still enforces device permissions. Windows requires exclusive opening.
`port_info()` adds USB metadata on Linux when sysfs exposes it; IOKit and
SetupAPI metadata and platform-specific Unix custom baud rates are not
implemented. The PTY regression verifies traffic in both directions, queue
counts, and a read timeout. The Windows and macOS consumer paths type-check;
Windows virtual ports and macOS hardware were not tested. See the [Win32 timeout
contract](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-commtimeouts).

    carrot test packages/serial
