# serial

This #1347 checkpoint supplies owned, reactor-backed serial ports for the
Linux and macOS termios ABIs. It enumerates candidate device paths without
opening them, sets the common speed/data-bit/parity/stop/flow settings, and
supports exclusive opening, queue clearing, draining, and a break. Reads and
writes implement the standard interfaces and use their configured timeouts.

Set exclusivity when opening. Only explicit tty paths are accepted; the OS
still enforces device permissions. Windows, USB metadata, modem control lines,
queue counters, and platform-specific custom baud rates are not implemented.
The Linux PTY regression verifies traffic in both directions and a read timeout;
macOS hardware was not tested.

    carrot test packages/serial
