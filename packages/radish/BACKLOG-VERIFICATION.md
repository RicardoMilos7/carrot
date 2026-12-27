# Radish backlog verification

This branch builds on PR #1997. Native mobile support is out of scope.
The following checks distinguish compilation, headless behavior, and real
desktop or device verification.

## Repeatable checks

From the repository root with a matching Carrot compiler, LLVM toolchain,
and official packages available:

```sh
carrot check --offline packages/radish/examples/native_counter.ct
carrot check --offline --tests packages/radish/examples/branching_wizard.ct
carrot check --offline packages/radish-cli
node --test tests/radish_browser/announcements.test.mjs tests/radish_browser/rich-clipboard.test.mjs tests/radish_browser/share.mjs tests/radish_browser/example_capabilities.mjs
python3 tests/check_radish_browser.py --carrot /absolute/path/to/carrot --host-only --chromium /absolute/path/to/chromium
packages/radish-cli/tests/check_browser_helper.sh /absolute/path/to/carrot
```

The browser helper command also requires `wasm-ld` (see the browser workflow).
Run `carrot test packages/radish` and the browser checker without
`--host-only` for full coverage. The checkout reference checks, focused
model tests, and host-only tests do not replace these suites.

## Desktop and device checks

- **Windows:** Follow [the keep-awake checklist](native/validation/windows-keep-awake.md).
  Verify Shift-click across wrapped text followed by copy, using an actual
  keyboard and pointer. The platform provider is opt-in.
- **Windowed GPU:** Drive an offscreen caller-owned texture through resize,
  replacement, and device loss. Inspect frame stats after deferred submissions
  and record first paint, submission, and known interaction separately. Do not
  treat first submission as display scanout.
- **Accessibility:** Run the [branching wizard](examples/branching_wizard.md).
  Verify focus on failed validation and on Back. In a real browser with a
  screen reader, verify live-region ordering, hide/show, and teardown. A
  checked DOM update does not establish spoken output.
- **Clipboard and share:** Test rich-text read and write from trusted gestures
  in an actual supported browser. Verify that cancellation or denied
  permission does not silently copy or write. Desktop rich clipboard and share
  adapters are not covered by the browser helpers.
- **Media and workers:** The video surface takes already-decoded frames and
  does not supply a decoder or audio. Replay the local WebVTT preview and
  verify stale frames are discarded on seek. The worker request ledger does not
  supply a transport or automatically replay old work.

Record the platform, backend, and runtime version with each result. Do not
mark an unavailable adapter or a killed test as passing.

## Implementation still open

- Native child views ship an opt-in Win32 provider (`Win32ChildViewHost`);
  macOS and Linux providers remain optional follow-ups.
- Desktop rich clipboard ships an opt-in Windows CF_HTML provider
  (`DesktopRichClipboard`); macOS and Linux HTML providers remain optional
  follow-ups. Browser adapters are opt-in and require a trusted user gesture.
- The video surface and WebVTT preview need a decoder and an audio pipeline
  for standalone playback.
- The PDF exporter covers bounded Latin text and vector primitives, not
  general font embedding or document export.

These are follow-up implementation items, not just missing test results.
