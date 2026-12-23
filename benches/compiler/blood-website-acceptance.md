# Website example acceptance for the Blood-inspired changes

**635 of 635 distinct website example labels passed.** The website and its official packages were
at `745bd7292461a8abed656117275bbb499e7212a8`; the Linux x86-64 CI-profile compiler was built at
`9e77200fd270a6754d5af53b4798603befcb0b89` with LLVM 23.1.9 (binary SHA-256
`13cd42e930e96039a6e845ece1c228194ae432910eddfae7c71b7cee5a4131b1`). Bun 1.4.4 and Node
24.24.0 used the frozen website dependencies. This records coverage across runs, **not one clean
cold invocation**, a performance benchmark, or acceptance of changes after these revisions.

| Canonical checker input | Distinct passing labels |
| --- | ---: |
| Console programs with expected output and exit status | 16 |
| Standalone snippet | 1 |
| Native example files/projects (compile checks, not window launches) | 80 |
| Mobile counter project: Android/Android emulator/iOS/iOS simulator (target checks) | 4 |
| Guide and reference Carrot blocks | 519 |
| Embedded source programs used on the site | 15 |

The repository checker chooses whether to compile, execute, test, or pass an annotated example
through the Radish CLI. In particular, headless Radish guide examples run their assertions;
explicit `no-run` native windows only compile. Neither the browser target checks nor the four
mobile checks here establish real browser, GPU, emulator, or physical-device behavior.

## Reproduce

Build the compiler as in `.github/workflows/website.yml` (`cargo build --profile ci`), or use the
pinned compiler above. In the website source checkout, with the normal native link dependencies
(including the SQLite development linker name) available:

```sh
export CARROT=/absolute/path/to/the/ci/carrot
export CARROT_PACKAGES="$PWD/packages"
export CARROT_HOME="$(mktemp -d)"
export CARROT_JOBS=1
cd website
bun install --frozen-lockfile
bun run check:examples
```

A particular source or documentation block can be selected with
`bun run check:examples --filter 'src/content/docs/radish/docs/audio.md:10'`.
The canonical input set has SHA-256
`763d4bee1e07cb77c9fede3cae42887d432df48408c9af7c74624304a538b52a` (sorted UTF-8 source
labels, one per line, including a final LF).

## How the constrained run was reconciled

* The unfiltered checker reached the 466th label, with **463 passes and three initial failures**,
  before it was stopped to avoid repeatedly rebuilding a cold UI archive past the watchdog. The
  only failures in that prefix were `examples/turnip-bookshelf.ct`, `radish/docs/audio.md:10`, and
  `radish/docs/data.md:43`. Generated compiler caches were bounded between compiler invocations;
  the source programs, compiler binary and expected results did not change.
* Bookshelf's first link could not find `-lsqlite3` on the minimal host. Supplying the linker name
  for the host's real `libsqlite3.so.0` produced the expected **2,867-byte** output and exit 0.
* Audio and Data hit the 180-second cold native Radish watchdog. With a 600-second cap, Audio
  passed on its own in **219.523 s**, including **216.390 s** generating the native Radish library.
  This is shared-host retry evidence, not a benchmark. Data passed with the same checks intact.
* The checker was run on the **171** still-unverified labels (including Bookshelf and Data) with
  verdict-cache reuse disabled and the longer native Radish watchdog, without changing its test
  bodies, expected outputs, target selection or assertions. It reported **all 171 passed**. An
  outer, local shell wrapper reported a syntax error after that final checker verdict; this last
  shell run did not exit cleanly. The label receipts were reconciled independently: **463 + 1 +
  171 = 635**, disjoint, with no missing or unexpected labels.

## Later API and static-site snapshot

At website/package revision `09b147566f99c03bf9d366688cf450c58974a8f9`,
`bun run api-docs` with the feature-enabled Linux x86-64 compiler `ae0d9a593386` generated the
embedded standard library and **117/117 official package references**: **12,812 HTML files**.
The Radish re-export targets, search aliases and handbook checks ran as part of this gate. The
compiler binary SHA-256 was `68fd4ea9d96fd2beb145ae7746db228675de7c653739e007de4761956d86df56`.

The subsequent `/carrot/` static build generated 113 error pages and 27 lint pages, built the
native Radish CLI and validated **11/14 release `wasm32-browser` apps**, through
`delivery-calendar`; each produced the expected Wasm magic/version and a JavaScript loader.
Local verification was deliberately stopped before compiling `chart-canvas` so CI could take
over. The remaining three demos, Astro/Pagefind build, full built-site link sweep, and subsequent
navigation/switcher checks were **not verified in this run**. No real-browser or GPU test is
implied, and this is not a passing receipt for the complete website workflow.
