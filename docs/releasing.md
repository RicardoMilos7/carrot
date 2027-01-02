# Releasing Carrot

This page is the version and release policy for the `carrot` compiler, and the checklist that proves the pipeline
(issues #452-#456). The pipeline is implemented; **no release has been cut yet**. `carrot_test_driver check_release` runs in
every CI job and fails when the workflow, the artifacts, the installers, the checksums, or this policy regress.

## Version scheme

Carrot uses [SemVer](https://semver.org/) for the compiler: `MAJOR.MINOR.PATCH`.

- The workspace version in `Cargo.toml` (`[workspace.package] version`) is the single source of truth. A build
  prints it as the first line of `carrot --version`.
- A stable release is a tag named `vMAJOR.MINOR.PATCH`. The release workflow refuses a tag whose version does not
  equal the manifest, so tagging a commit with a stale `Cargo.toml` fails before anything is published.
- **Before 1.0** the language has no compatibility promise. A breaking change bumps `MINOR`, and a compatible
  addition or a fix bumps `PATCH`. `0.1.0` is the first published version.
- **From 1.0** a breaking change bumps `MAJOR`.
- A prerelease is a SemVer prerelease such as `0.1.0-nightly.20261118`. It sorts before the stable version and is
  never reported as the latest stable release.

**The language has no version of its own.** There is one Carrot, and a compiler release is what defines it: a package
names no language edition (issue #2114), and a one-file program and a package follow the same rules.

The channel is reported on the second line of `carrot --version` (`channel: dev|nightly|stable`). `CARROT_VERSION`
overrides the version printed (nightly builds use it), and `CARROT_COMMIT` overrides the commit, so a binary built
outside a git checkout still reports where it came from.

## Channels

| Channel | Built by | Version | Published? |
| --- | --- | --- | --- |
| `dev` | a local `cargo build`, or `carrot release` without `--channel` | the manifest version | never |
| `nightly` | the weekly schedule or a manual workflow run | `<manifest>-nightly.YYYYMMDD` | only when a manual run sets `publish`, as a prerelease |
| `stable` | a push of a `vMAJOR.MINOR.PATCH` tag | exactly the manifest version | yes |

- The scheduled workflow is a nightly **build** of all five targets. It uploads artifacts and checksums but never
  creates a release, so the schedule cannot publish by accident.
- A manual run defaults to `publish: false`. It builds, smoke-tests, verifies the checksums, writes them to the job
  summary, and uploads the bundle; that is the dry run.
- A tag push publishes. A manual run can publish a nightly or a stable release only when `publish` is explicitly
  checked.
- `install.sh` and `install.ps1` default to the stable channel and accept `CARROT_CHANNEL=nightly` with an explicit
  `CARROT_VERSION` (a nightly is never the "latest release").

## Breaking changes and packages

A change is **breaking** when it changes the meaning or validity of a program, the observable behavior of the
runtime, or the documented driver contract:

- syntax or a standard-library name is removed, renamed, or given a different meaning;
- a program that compiled and ran before no longer compiles, or produces different output;
- `carrot build`, `run`, `test`, `explain`, or `--version` changes its contract, flags, or exit statuses.

Diagnostic wording, the order of equal diagnostics, and optimization details are not covered.

A breaking change reaches every package with the compiler release that makes it; there is no edition to stay on. The
rules for one are:

1. It comes only with a release whose version says so: a `MINOR` bump before 1.0, a `MAJOR` bump from 1.0.
2. The release notes list it: the form that was removed or changed, what to write instead, and the diagnostic an old
   program gets.
3. The old form is an error with a machine-applicable suggestion whenever one edit writes the new form, so `carrot fix`
   applies it (`spec/fix.md`, FX11, FX13). When no single edit does, the notes say how to move by hand.
4. The official packages, the examples, and the guides are moved in the same release.

A package that cannot move yet keeps the older compiler: `carrot-toolchain.toml` pins one (`spec/toolchain.md`).

**Coming from edition 2024 or 2026.** Editions were removed after 0.12. Run `carrot fix --migrate` with Carrot 0.12 once
per edition (2024 to 2026, then 2026 to 2027), update the compiler, and delete the `edition` line. A manifest that
names `"2027"` keeps loading.

 Packages depend on each other by path today (`[dependencies] name = { path = ... }`), so there
is no version resolution to reconcile; when the stage 3 registry adds versions, a package will record the compiler
range it was written against, and the resolver will enforce it. Until then, a package's
`carrot.toml` names no compiler version and the release notes are the compatibility statement.

## Artifacts

Five native targets are built, each on a hosted runner of the same architecture (there is no cross-compilation):

| Target | Runner |
| --- | --- |
| `x86_64-unknown-linux-gnu` | `ubuntu-24.04` |
| `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` |
| `aarch64-apple-darwin` | `macos-15` |
| `x86_64-pc-windows-msvc` | `windows-2025` |
| `aarch64-pc-windows-msvc` | `windows-11-arm` |

Each job runs `target/release/carrot release --target <triple> --out dist` (the packager lives in the Rust
`carrot_release` crate and is the `carrot release` command), which

1. builds the compiler, the toolchain manager, and `carrot-lsp` with `cargo build --release --locked -p carrot_driver
   -p carrot_toolchain -p carrot_lsp` and the pinned toolchain; native `x86_64-unknown-linux-gnu`
   additionally includes the experimental backend via `--features carrot_driver/cranelift`;
   no other release target gains this feature;
2. checks that the binary's `--version` reports the planned version, channel, and target;
3. smoke-tests `carrot build`, `carrot run`, and `carrot test` on a small program; the Linux x86-64
   binary also runs it with `--backend=cranelift` and `--jit`; packaging the alternative backend does not
   change which backend handles optimized Carrot program builds;
4. compiles `std` and then every official package once, in the release profile, with the compiler it packages, so a
   fresh installation does not have to for a release build (`spec/ctlib.md`, CL17): a program that uses them all is
   built with `CARROT_MAKE_BUNDLE=1`, which takes a few minutes and about 4 GB of memory and streams a
   `compiling package` line naming each package as it goes; other profiles compile their own archives into the user
   cache on first use;
5. writes `carrot-<version>-<target>.tar.gz`, one archive per optional component, and their SHA-256 checksums.

The toolchain manager's `main` channel runs this same build locally from the latest commit of the main branch
(`carrot toolchain install main`, `spec/toolchain.md` TC16): it checks out that commit, builds the compiler, manager,
and language server, packages the standard library and official package bundle, components, and checksums, and
installs the result through the same verified release path as a published release. Because the manager has already
built the compiler before running it, it passes `--prebuilt` so `carrot release` packages that compiler and its
companions instead of rebuilding the running executable (which Windows cannot replace while it runs).

The toolchain manager's `main` channel runs this same build locally from the latest commit of the main branch
(`carrot toolchain install main`, `spec/toolchain.md` TC16): it checks out that commit, builds the compiler, manager,
and language server, packages the standard library and official package bundle, components, and checksums, and
installs the result through the same verified release path as a published release.

Bundled archives are read-only and keyed to the exact compiler, target, package and codegen settings. A mismatched
or unavailable compatible archive is rebuilt in the user cache, not the installed tree (`spec/ctlib.md`, CL17).
Do not set `CARROT_DIRECT_ARCHIVES` on only one side of the reproducibility comparison: the
whole-module and direct policies deliberately use distinct archive keys and may choose different member partitions.

The packager compiles the standard library and the official package bundle once each, in the release profile, without
a test pass, and prints a line as each step starts and finishes: compiling, packaging the archive, compressing it
(with the gzip level, and the final byte counts once written), and reporting the checksums. Archives compress at gzip
level 1: packaging stays fast and the archives are slightly larger than with the slow maximum-compression level. The packager streams ustar
headers, file contents and padding through a single raw-DEFLATE stream backed by fixed 64 KiB input and output buffers.
Only entry metadata scales with the file count; file data and compressed output are not held in memory. It computes the
gzip CRC-32 and ISIZE and the archive SHA-256 during writing, and publishes the completed archive by renaming a sibling
temporary file. An input read error cannot replace a previous successful archive with partial data. The packager explicitly
builds its archive seeds with LLVM: an eligible Cranelift dev executable can otherwise succeed without having
produced the std or official native archives being packaged.

To rehearse packaging memory use without compiling the entire release twice, run
`cargo test --release -p carrot_release --no-run`, then run the test executable it prints directly with
`--ignored --exact tests::release_sized_archive_memory_probe --nocapture`. Set `CARROT_RELEASE_PROBE_LIBRARIES` to
8 and then 128 in separate processes to compare peak RSS (for example with `/usr/bin/time -v` on Linux). The fixture
uses the actual `packages/` sources and synthetic 8 MiB library files; on a Linux x86-64 cloud host, a 100 MB tar and a
1.1 GB tar each stayed below 9 MiB peak RSS. The larger probe also passed with a 64 MiB address-space cap
(`MALLOC_ARENA_MAX=1` on glibc). This measures the archive writer, not the memory used to compile package libraries.

The archive is uniform across platforms (`.tar.gz`, not `.zip`) so one packaging path and one installer shape cover
all five. Its layout is:

```
carrot-<version>-<target>/
  carrot            (carrot.exe on Windows)
  carrot-toolchain  the toolchain manager, installed as the carrot proxy (spec/toolchain.md)
  LLVM-C.dll        (Windows only, beside carrot.exe)
  LICENSE           the Carrot MIT license and copyright notice
  README.md
  docs/error-codes.md
  docs/lints.md
  lib/<Draco library> (locked native Draco provider, with LICENSE-DRACO and NOTICE-DRACO.md)
  lib/carrot/       (`std` and the bundle of the official packages, checked and compiled for release, and the hash of
                    the compiler they are for; about 80 MB of the archive, 5 MB of it `std`)
  packages/         (the official packages, spec/packages.md; the compiler finds them beside itself)
```

Each target also gets the optional components of `spec/toolchain.md` (TC10) as separate archives,
`carrot-<component>-<version>-<target>.tar.gz` for `debuggers`, `docs`, `lsp`, and `std-src`, listed in the same
`SHA256SUMS`. Each component carries the notice at `share/licenses/<component>/LICENSE`. The release job requires
all five compiler archives and every component archive.

Programs compiled with Carrot include parts of its standard library. When distributing a compiled program, include
the Carrot `LICENSE` from beside the installed compiler.

**Runtime requirement.** Development builds link LLVM 23 as a shared library (the static Windows archives crash in a
dynamic-CRT Rust binary). Release builds on Linux and macOS link it statically: `carrot release` sets
`CARROT_STATIC_LLVM=1`, `crates/carrot_driver/build.rs` passes the archives `llvm-config --link-static --libs` names
and the C++ runtime as link arguments of the `carrot` binary (they must come after `inkwell` and `llvm-sys` on the
link line; a native library declared by `carrot_codegen` comes before them and leaves symbols unresolved on arm64
Linux), and the script fails the build if `ldd` or `otool -L` still lists an LLVM library. The binary is about 70 MB
and needs only the system C and C++ libraries (`libz`, `libzstd`, `libstdc++` on Linux), plus the `cc` that linking
programs needs anyway; the archive stays under 30 MB. The Windows archives carry the `LLVM-C.dll` from the LLVM 23
release the build linked against (found through `LLVM_SYS_231_PREFIX`, or `--llvm-dll`; `carrot release` refuses to
package a Windows build without it), and `install.ps1` installs it beside `carrot.exe`. Linking programs on Windows
still needs the MSVC `cl`. A static Windows build is wired but unproven: `CARROT_STATIC_LLVM=1` there builds with
`-C target-feature=+crt-static` and links the `LLVM*.lib` archives, so try it in a dry-run release before relying on it.

## Checksums

- Each build job writes `<archive>.sha256` and `SHA256SUMS.<target>` in the `sha256sum -c` format.
- The release job concatenates the per-target files into one `SHA256SUMS`, verifies it with `sha256sum -c`, and
  requires all five archives to be present before it does anything else.
- `install.sh` and `install.ps1` download `SHA256SUMS` and the archive, find the archive's entry, and compare the
  SHA-256 before extracting anything. A tampered archive, a release without a matching entry, and a target that is
  not one of the five are refused; `carrot_test_driver check_release` proves the first two against a local release directory.

There is no signing or provenance attestation yet; a checksum proves the download matches the published file, not
who built it. The release job is the only writer, and it runs from the tagged commit.

## Reproducibility

A release build is made reproducible rather than merely repeatable:

- `CARGO_INCREMENTAL=0`, so no incremental state leaks into the output;
- the checkout path and the cargo target directory are remapped with
  `--remap-path-prefix=<root>=/carrot` and `--remap-path-prefix=<target>=/carrot/target`, so two checkouts at
  different paths compile the same source text;
- `SOURCE_DATE_EPOCH` is the commit time and pins `CARROT_GIT_COMMIT` through the same commit;
- archive entries are sorted, every mtime is pinned to `SOURCE_DATE_EPOCH`, and uid/gid are `0` with no owner or group
  names. The tar format is `ustar`; a fixed gzip header records no timestamp, filename or builder identity.
  Archive format revision 2 (#2179) replaces the one-shot (revision 1) miniz_oxide level-1 encoder feed with bounded
  streaming. It preserves tar bytes and decompressed contents, but compressed bytes (and SHA-256 values) need not match
  older revision 1 archives. Reproducibility compares two builds with the same format revision and pinned encoder;
- compiling `std` and the official packages twice gives the same files: nothing in them records a time, a path, or the
  installation (the packages' files have portable names, CL19), and the compiler they are for is named by its SHA-256;
- `target/release/carrot release --verify-reproducible` copies the tree to a second path, builds both copies into separate
  target directories, and requires the two archives to have the same SHA-256. This is a local check: the release workflow
  does not run it.

The guarantee is **same pinned Rust, same LLVM, same system linker, same `Cargo.lock`, same target**. A different
LLVM build or a different linker may still produce a different binary; the archive metadata is normalized on every
platform, but byte equality of Mach-O and PE binaries is not claimed across builders and is not checked in CI.

## Installers

Unix (Linux and macOS):

```console
$ curl -fsSL https://raw.githubusercontent.com/RicardoMilos7/carrot/main/install.sh | sh
```

Windows PowerShell:

```console
> irm https://raw.githubusercontent.com/RicardoMilos7/carrot/main/install.ps1 | iex
```

Both installers:

- detect the platform and architecture and select one of the five targets (`CARROT_TARGET` overrides it);
- resolve the latest stable release (or a nightly when `CARROT_CHANNEL=nightly`), or take `CARROT_VERSION`;
- verify `SHA256SUMS` before unpacking;
- install to `$HOME/.local/bin` (Unix) or `%LOCALAPPDATA%\Programs\carrot\bin` (Windows); `CARROT_INSTALL_DIR`
  overrides it;
- preserve the archive's `LICENSE` beside the compiler, in the toolchain directory for managed installs or the
  install directory for direct installs;
- install the archive's `packages/` folder (the official packages) in the install directory, beside the compiler, where
  `carrot` looks for it; an upgrade replaces the folder, and a `packages/` folder that is not Carrot's (its `README.md`
  lacks the `# Official packages` heading) is refused before anything is installed;
- without the toolchain manager (a release made before it), install no `lib/carrot`: the compiler makes the same files in
  its cache on first use;
- run `carrot --version` and warn, with the platform's fix, when the LLVM 23 runtime is missing;
- put the install directory on `PATH` once: `install.ps1` appends it to the user's `PATH` (`HKCU\Environment`), and
  `install.sh` appends a PATH line to the startup file of zsh (`~/.zshrc`), bash (`~/.bashrc` on Linux,
  `~/.bash_profile` on macOS), or fish (`~/.config/fish/config.fish`). Other shells get a hint instead. `CARROT_NO_MODIFY_PATH` (or `install.ps1 -NoModifyPath`)
  leaves `PATH` and the startup files alone.

When the archive carries the toolchain manager, both installers install through it (`spec/toolchain.md` TC13): the
release becomes a toolchain under the Carrot home and the default, the install directory gets the `carrot` and
`carrot-lsp` proxies, and the PATH change is recorded so `carrot toolchain self uninstall` can undo exactly that.

`CARROT_BASE_URL` points the download at another mirror, and `CARROT_RELEASE_DIR` installs from a local directory —
the rehearsal path used by `carrot_test_driver check_release` and the release job. A package-manager formula is a later work
item; there is no Homebrew tap, `winget` package, or distro package yet.

## Release notes

Release notes are generated automatically by GitHub (`gh release create --generate-notes`) from the pull requests merged
since the previous release tag. A release with a breaking change adds the list that "Breaking changes and packages" asks
for above the generated notes.

## Cutting a release

1. Set `[workspace.package] version` in `Cargo.toml` to `<version>`, then run a build so `Cargo.lock` records the
   new workspace versions, and commit both.
2. Run the full local gate: `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test --workspace`, `tests/driver` and `tests/driver --release`, `carrot_test_driver check_release`, and
   `target/release/carrot release --verify-reproducible`.
3. Run the release workflow by hand with `publish: false` and inspect the five archives and `SHA256SUMS`.
   Install the Linux archive with `install.sh` and run `carrot build/run/test` on a sample
   package.
4. Commit, tag `v<version>`, and push the tag. The workflow builds the five targets, verifies the checksums,
   generates the release notes from merged PRs, and creates the GitHub release. Re-running the workflow on the same tag
   uploads the assets again (`gh release upload --clobber`) instead of creating a second release.
5. After publication, verify the installer one-liners on a clean machine and record the versions and checksums in
   the release notes.

## Rehearsal checklist

Every item below is automated; run it before the first real tag and after a change to the pipeline.

| Step | Command | Expected |
| --- | --- | --- |
| Policy and scripts | `carrot_test_driver check_release` | `No problems.` |
| Version metadata | `target/debug/carrot --version` | six lines, and `channel:` is `dev` for a local build |
| Local package | `target/release/carrot release --target <host> --out dist` | an archive and two checksum files; the script's smoke test passes |
| Reproducibility | `target/release/carrot release --verify-reproducible` | `reproducible: <same SHA-256>` for two checkout paths |
| Install rehearsal | `CARROT_RELEASE_DIR=$PWD/dist CARROT_VERSION=<v> CARROT_INSTALL_DIR=$PWD/bin sh install.sh` | the installed compiler prints `<v>`; a sample `build`, `run`, and `test` pass |
| Checksum refusal | append a byte to the archive and rerun the installer | `checksum mismatch`, non-zero exit, nothing installed |
| Dry run | Actions → Release → Run workflow, `publish` unchecked | five artifacts, a verified `SHA256SUMS`, no GitHub release |
| Stable publish | push a `v<version>` tag whose version matches `Cargo.toml` | a GitHub release with five archives, `SHA256SUMS`, and changelog notes |

The pipeline does not yet provide code signing, an SBOM or provenance attestation, a package-manager formula, a
bundled LLVM runtime, or Windows PDB symbols. The arm64 Windows and Intel macOS runner labels are GitHub-hosted
images; the first real rehearsal confirms they are available to the repository.


The native Linux x86-64 bundle gate also exercises `carrot test --offline --jit` with an
ordinary test case that reads process arguments, calls a scalar helper and writes captured output.
It sets `CARROT_CC` to a nonexistent executable so a silent system-linker fallback cannot pass.
This supplements the standalone AOT/JIT smoke checks; it does not change release-mode code generation.
