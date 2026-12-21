# HTTP response fixtures

- **HM1.** Capturing is an explicit opt-in operation. A fixture preserves
  status, optional Content-Type and a bounded binary response body; request
  data, cookies and authentication headers are not recorded.
- **HM2.** Loading and saving both reject an invalid version, status, header,
  Base64 payload or oversized decoded body. The loader reads at most its
  fixture limit plus the single byte needed to distinguish overflow.
- **HM3.** Saving writes to a staging file in the existing destination
  directory and publishes atomically without replacing an existing entry.
  Racing writers cannot both win. Invalid or interrupted staging never
  exposes a partial fixture at the destination.

- **HM4.** An explicit forbidden route matches before positive rules, so an
  overlapping broad rule cannot hide a request that should never occur.

Run `carrot test --offline --lib packages/httpmock` for the HTTP loopback
capture/replay, malformed fixture, racing publishers and no-replace checks.
