# serial

This #1347 checkpoint supplies owned, reactor-backed serial ports for the
Linux and macOS termios ABIs, plus a Win32 communications backend. It enumerates candidate device paths without
opening them, sets the common speed/data-bit/parity/stop/flow settings, and
supports exclusive opening, queue clearing, draining, and a break. Reads and
writes implement the standard interfaces and use their configured timeouts.

Set exclusivity when opening. Only explicit tty paths are accepted; the OS
still enforces device permissions. Windows requires exclusive opening. USB metadata,
modem control lines, queue counters, and platform-specific Unix custom baud rates
are not implemented. The Linux PTY regression verifies traffic in both directions
and a read timeout. The Windows x64/ARM64 and macOS ARM64 consumer paths type-check;
Windows virtual ports and macOS hardware were not tested. See the [Win32 timeout
contract](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-commtimeouts).

    carrot test packages/serial
