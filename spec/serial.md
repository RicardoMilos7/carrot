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
  for nonstandard rates, including data and flow flags. macOS applies framing
  with termios and then asks the driver for the custom rate through
  IOSSIOSPEED, restoring the prior configuration if it is refused.
  Settings reflect the last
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
- **SR5. Metadata.** `port_info()` augments path enumeration with optional USB
  IDs, serial number, and product text. Linux reads bounded attributes from
  sysfs, macOS queries typed IOKit registry properties, and Windows joins
  present SetupAPI port records to the DOS COM names. No device is opened
  during metadata lookup. Missing properties stay absent.
- **SR6. Custom-rate verification.** The macOS CI test verifies the SDK's
  ioctl request number, then checks that a PTY either accepts the setting or
  reports refusal while retaining the last successful setting.

Verification: `python3 tests/check_serial.py` runs both build profiles. The
Linux/macOS PTY tests pass bytes in both directions, check timeout and
check that one worker can run the writer while the reader is parked. Linux
also reads back an exact custom rate using termios2. The Windows test
always checks enumeration and invalid-path rejection. Opt-in hardware
uses `CARROT_TEST_SERIAL=<port>` for TX-to-RX loopback; set
`CARROT_TEST_SERIAL_RX=<second port>` for a connected virtual pair.
No actual hardware or Windows virtual pair was run in the Linux check.
