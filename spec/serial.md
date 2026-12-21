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
  fail rather than falling back silently. Linux uses one termios2 request
  for nonstandard rates, including data and flow flags. Settings reflect the last
  successful configuration request, not exact hardware characteristics.
- **SR3. I/O.** Reads and writes implement `Read` and `Write`. Unix descriptors
  are nonblocking; the standard reactor waits when the operation would block.
  Windows synchronous I/O and queue draining run on the helper pool from
  tasks. Read/write timeouts are bounded separately. Clear and break are
  explicit operations.
- **SR4. Lines and queues.** DTR and manual RTS, CTS/DSR/RI/CD status, and
  input/output queue counts use native APIs. Manual RTS is rejected when
  hardware flow control owns it. Drivers without modem lines can refuse
  those requests. Windows queue counts acknowledge pending communications
  errors as a side effect of the Win32 status API.
- **SR5. Metadata.** `port_info()` augments path enumeration with optional
  Linux USB IDs, serial number, and product text. It reads size-bounded
  attributes from the tty's sysfs ancestry without opening the device.
  Windows and macOS return paths without those fields.
- **SR6. Not shipped.** Windows SetupAPI and macOS IOKit enumeration
  metadata and the macOS arbitrary-baud fallback are not exposed yet.

Verification: `python3 tests/check_serial.py` runs both build profiles. The
Linux/macOS PTY tests pass bytes in both directions, check timeout and
check that one worker can run the writer while the reader is parked. Linux
also reads back an exact custom rate using termios2. The Windows test
always checks enumeration and invalid-path rejection. Opt-in hardware
uses `CARROT_TEST_SERIAL=<port>` for TX-to-RX loopback; set
`CARROT_TEST_SERIAL_RX=<second port>` for a connected virtual pair.
No actual hardware or Windows virtual pair was run in the Linux check.
