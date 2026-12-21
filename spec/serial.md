# Native serial ports

Stage 3 issue #1347. A port is a single owner of its native handle and closes
it on drop.

- **SR1. Opening.** Enumerate candidate tty or COM names without opening them.
  Unix open requires an explicit tty, does not acquire a controlling
  terminal, and optionally requests exclusivity. Windows validates a COM
  number rather than accepting arbitrary device namespace paths; Windows COM
  opens are exclusive. Neither path bypasses OS device permissions.
- **SR2. Configuration.** Baud, five to eight data bits, parity, one or two
  stop bits, and no/software/hardware flow control map to native settings.
  An open port's exclusivity is immutable. Unsupported speeds or settings
  fail rather than falling back silently. Settings reflect the last
  successful configuration request, not exact hardware characteristics.
- **SR3. I/O.** Reads and writes implement `Read` and `Write`. Unix descriptors
  are nonblocking; the standard reactor waits when the operation would block.
  Windows synchronous I/O and queue draining run on the helper pool from
  tasks. Read/write timeouts are bounded separately. Clear and break are
  explicit operations.
- **SR4. Not shipped.** USB metadata, modem control lines, queue-length
  reporting, and Unix-specific arbitrary baud mechanisms are not exposed yet.

Verification: `carrot test packages/serial` drives a Linux/macOS test PTY where
available; the Windows case checks enumeration and refusal of an invalid
device name without opening hardware. A Windows virtual pair and macOS
hardware have not been verified by the cloud run.
