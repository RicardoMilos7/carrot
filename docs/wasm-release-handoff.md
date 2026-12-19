# Release handoff: Carrot on WASI and in browsers

**Task for the agent:** Verify the Carrot WebAssembly release candidate on real installed browsers. Do not merge, publish a release, upload artifacts, change system settings, or buy anything. Use only a scratch checkout, a temporary browser profile or private window, and loopback HTTP. If an engine or SDK is missing, report that row as **blocked**, not passed. Do not weaken assertions, change expected results, or disable browser sandboxing to get green results.

**Candidate:** `dot/carrot-wasm-836-1530` in [RicardoMilos7/carrot](https://github.com/RicardoMilos7/carrot). Record the exact SHA tested. The compiler/runtime baseline that passed the local combined matrix was `477d87b4c3e4448bda13dbda03e8c7745363b1dc`. Use the latest candidate containing this handoff for testing. If a PR is available, prefer its integration commit against current `main`.

**Already verified on Linux:** the combined Wasmtime, Node and Chromium suites at the baseline SHA, and the real Firefox 162.0.1 page suite in dev and release with that compiler. Rerun Firefox on the release candidate after merging with `main`. Safari and Windows Edge are the outstanding installed-browser checks.

## 1. Prepare a clean checkout

From an existing clone:

```sh
git fetch origin main dot/carrot-wasm-836-1530
git worktree add --detach ../carrot-wasm-release origin/dot/carrot-wasm-836-1530
cd ../carrot-wasm-release
git rev-parse HEAD
git status --short
```

Build the compiler from the checked-out source with the repository's Rust and LLVM 23.1 toolchain. Follow the [build instructions](../README.md) for your OS:

```sh
cargo build --locked --profile ci -p carrot_driver
```

Use a standalone LLVM `wasm-ld` (the WASI SDK includes it). It is only a linker for the browser checks; no WASI sysroot, Wasmtime, browser driver, or Node package installation is needed for the browser-only path. Use the actual installed browser with its default protections; a different engine or version is useful evidence but does not substitute for the named browser.

## 2. Run the real-browser gate

Use this for **Safari on macOS** and **Edge on Windows**. It also works with Firefox and Chrome. The harness compiles real Carrot source, serves only its temporary fixtures over `127.0.0.1`, and launches no browser itself. It prints a new URL for each page: open each one in the browser you are verifying. A good run needs **four pages**, two each for dev and release. A page may take a moment to settle because it tests promises. Keep the terminal attached until it reports both profiles.

**macOS/Linux shell**

```sh
export CARROT_WASM_LD=/absolute/path/to/wasm-ld
python3 -u tests/check_wasm_browser_compiler.py \
  --carrot target/ci/carrot --browser-only --manual-browser
```

**Windows PowerShell**

```powershell
$env:CARROT_WASM_LD = 'C:\absolute\path\to\wasm-ld.exe'
py -3 -u tests/check_wasm_browser_compiler.py --carrot target/ci/carrot.exe --browser-only --manual-browser
```

**Headless Firefox**, when available:

```sh
python3 -u tests/check_wasm_browser_compiler.py \
  --carrot target/ci/carrot --browser-only --firefox /absolute/path/to/firefox
```

For each browser, expect both `browser compiler hello passed` and `browser API interoperability passed` in the browser pages and exit status 0 from the harness. A missing callback, timeout, browser crash, or harness error is a failure until explained. The typed page verifies scalar guest exports, raw bytes, Unicode including an embedded NUL, f64, promise completion and rejection, cancellation and late completion, DOM changes, and retaining/releasing opaque host objects. Record the engine/version, OS/architecture, and exact failing operation if any.

| Release gate | Evidence expected |
| --- | --- |
| Safari stable on macOS | Both profiles, 4/4 pages. A Linux WebKit or Playwright WebKit result is supplementary only. |
| Edge stable on Windows | Both profiles, 4/4 pages; verifies a real Windows-produced candidate when built locally. |
| Firefox stable | Both profiles, 4/4 pages. Headless Firefox is acceptable. |
| Chromium and Node | Pinned Linux CI plus the local browser compiler and host ABI suites. |
| WASI | Pinned Linux CI runs dev and release under Wasmtime; include console, exit, preopened files and exact diagnostic checks. |

## 3. Check CI before shipping

On a reviewable PR, verify required checks against current `main`, not just the old feature-branch build. See [the WASI harness](../tests/wasm/README.md) and [the browser harness](../tests/wasm_browser_compiler/README.md) for the automated Linux commands. The browser compiler suite uses real Carrot artifacts; the raw host ABI suite is extra evidence, not a substitute. See [WASI limits](../spec/wasm.md) and [browser limits](../spec/wasm-browser.md); intentionally refused features must fail with their registered diagnostics, rather than fall through to a linker error.

Return this report to Eneko or Nyom. Include logs or screenshots only when they help explain a failure; omit unrelated tabs, personal data and environment variables.

```text
Branch/commit:
Host OS + architecture:
Carrot / LLVM / wasm-ld versions:
Browser exact version:
Dev hello / dev typed / release hello / release typed: PASS / FAIL / BLOCKED
Harness exit status:
First failing command + exact error (if any):
PR required checks at tested commit: PASS / FAIL / PENDING / NOT RUN
Recommendation and any blockers:
```
