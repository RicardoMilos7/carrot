# Radish CLI

Install Radish's CLI as the standard way to create, develop, and package
a Radish app. From the root of a Carrot checkout, with a matching compiler:

```sh
root="$PWD/.radish-cli"
CARROT_PACKAGES="$PWD/packages" carrot install --path packages/radish-cli \
  --offline --root "$root" --no-modify-path
"$root/bin/radish" --help
```

Add the install root's `bin` to your `PATH` or call `bin/radish` directly
(`bin/radish.exe` on Windows). This install does not modify shell startup
files. The CLI itself is written in Carrot.

## Work on a project

```sh
radish new counter
cd counter
radish check
radish dev
radish build --release
radish bundle --target wasm32-browser
```

`radish.toml` holds app settings such as the entry point, renderer, assets,
and target. It complements `carrot.toml`, which still holds package and
dependency settings. To add configuration to an existing app,
run `radish init`; it does not replace an existing manifest or source.
Run `radish serve` to develop a browser app on loopback. Reload rebuilds
and starts a fresh model; it does not preserve application memory.

The [Radish CLI and radish.toml guide](https://ricardomilos7.github.io/carrot/radish/docs/cli/)
covers the complete manifest schema, commands, platform requirements, and
troubleshooting. Use `radish <command> --help` for the installed version.

## Build a standalone annotated file

A loose source file does not need a project manifest. Write
`#[radish_app(model: Counter, message: Msg)]` on its model factory and
build it directly:

```sh
radish app counter.ct counter --target native
mkdir -p dist
radish app counter.ct dist/counter.wasm --target wasm32-browser --release
```

The model implements `App<Msg>`; the message type implements `Clone`.
Optional `desktop:` and `browser:` arguments are declarations, not
quoted names. The CLI generates the entry in a temporary file beside the
source, preserving relative embeds and script imports, then deletes that
file. Build from a writable source directory. Use `--check` to validate
without producing output. The browser build emits the Wasm and a
JavaScript loader; the [browser guide](https://ricardomilos7.github.io/carrot/radish/docs/browser/)
explains how to embed them with the Radish host.

## Verify a staged app

```sh
"$root/bin/radish" verify dist/field_notes
"$root/bin/radish" verify dist/field_notes --sha256 DIGEST
```

`verify` reads a local directory containing `bundle.json`, checks the
declared app layout, and streams SHA-256 over every listed file. It fails
on missing, extra, changed, non-regular or non-portably named entries and
prints the manifest's SHA-256. To pin the exact manifest, replace `DIGEST`
with its independently saved 64 hexadecimal digits. Without that pin,
matching file and manifest edits are not detectable. An ordinary error
returns status 1; invalid command usage returns 2.

Use a caller-owned stage that stays unchanged throughout the operation.
The native verifier reads no manifest-supplied external paths, launches
no app, opens no provider, and writes nothing. It accepts at most 4,096
physical entries, 4 GiB of bytes and a 512 KiB manifest. A regular-file
status check is not protection against concurrent directory changes.
This is not a full replacement for the staging tool's binary-header,
permissions, hard-link and runtime-version checks, nor does it establish
authenticity, ABI compatibility or code-signing status.

## Archive a verified stage

```sh
mkdir -p packages-out
"$root/bin/radish" archive dist/field_notes packages-out
```

Give the command the same `--sha256 DIGEST` option to pin the manifest.
It rechecks the bytes it copies and writes a deterministic ZIP for Windows
or gzip-compressed tar for Linux and macOS. The output directory must exist
outside the stage. An existing artifact is never overwritten, and a failed
package does not leave a partial artifact at its final path. The command
prints both SHA-256 digests.

Archiving accepts up to 4,096 entries and 512 MiB of staged input. ZIP keeps
one member in memory at a time, capped at 64 MiB per file. The result is a
portable archive, not an installer; this command does not create a stage,
sign the app, or run it. Keep the local stage unchanged while it is read.

## Stage or package a prebuilt app from Linux

On a Linux host, read the settings and local providers from a project's
`carrot.toml` and stage its prebuilt application:

```sh
mkdir -p dist packages-out
"$root/bin/radish" stage field_notes/carrot.toml dist/field_notes \
  --target linux-x86_64 --executable /path/to/field_notes
"$root/bin/radish" dist field_notes/carrot.toml packages-out \
  --target linux-x86_64 --executable /path/to/field_notes
```

`stage` creates a new directory. `dist` stages privately and publishes a
portable archive in an existing output directory. Both support x86-64
and ARM64 prebuilts for Linux, Windows, and macOS. Windows targets
produce a ZIP; macOS targets build the staged `.app` layout and produce
a tar.gz, as do Linux targets. `dist` also accepts an
independently obtained `--sha256 DIGEST` pin for the generated manifest.
Use your own stable local source files and a trusted output directory.
Neither command builds, loads, or runs the executable or providers.
Project staging from a Windows or macOS host still uses the existing tooling.

## Pack an unsigned Debian package

```sh
"$root/bin/radish" deb dist/field_notes packages-out \
  --maintainer 'Field Notes Team <packaging@example.org>' --depends 'libc6'
```

Give `deb` an existing verified Linux stage. It creates an unsigned
`.deb` for amd64 or arm64, checks the launcher and ELF headers, and never
replaces an existing package. `--depends` accepts a literal dependency or
one version relation; repeat it for more dependencies. `--sha256 DIGEST`
can pin the staged manifest. An optional desktop icon must be a static
8-bit RGB or RGBA PNG, up to 512×512 and 2 MiB. The writer checks it,
strips ancillary metadata from the desktop icon, and preserves the
original asset in the app. Payload paths must fit portable ASCII ustar
names; use the existing Python Debian writer for other supported paths.
This command does not install or launch the app.

On Linux, use `dist --format deb` to take a prebuilt project straight to a
`.deb` without leaving a staging directory:

```sh
"$root/bin/radish" dist field_notes/carrot.toml packages-out \
  --target linux-x86_64 --executable /path/to/field_notes --format deb \
  --maintainer 'Field Notes Team <packaging@example.org>' --depends libc6
```

Without `--format deb`, `dist` still creates a portable archive.

To exercise the installed executable without running an app or provider:

```sh
sh packages/radish-cli/tests/check_verify.sh "$root/bin/radish"
sh packages/radish-cli/tests/check_verify.sh "$root/bin/radish" --archive
sh packages/radish-cli/tests/check_project_stage.sh "$root/bin/radish"
sh packages/radish-cli/tests/check_project_stage.sh "$root/bin/radish" --deb
sh packages/radish-cli/tests/check_windows_target.sh "$root/bin/radish"
sh packages/radish-cli/tests/check_macos_target.sh "$root/bin/radish"
```

## Bundle an explicit native helper

Under the selected target in `carrot.toml`, map a portable helper name
(without a file extension) to a prebuilt project-relative executable:

```toml
[tool.radish.targets.linux-x86_64.helpers]
image-metadata = "helpers/linux-x86_64/image-metadata"
```

The same `helpers` table works for the six supported Linux, macOS and
Windows targets. `radish stage`, `radish dist` and desktop `radish bundle`
validate each selected helper's native executable header against the target,
include it in the verified file inventory, and preserve its executable
mode in archives. Helpers go under the bundle's resources directory:
`helpers/<name>` on Linux/macOS, or `helpers/<name>.exe` on Windows.

Helpers are neither downloaded nor launched as part of packaging. An app
that trusts its installed bundle can call `radish.run_bundle_helper` with
that bundle's absolute resources directory, a configured name and explicit
arguments. The call has bounded runtime and output and must run off the UI
thread. It does not interpret shell syntax, consult PATH, or inherit the
host's environment. Authorship, platform code signatures and app-specific
sandboxing remain the distributor's responsibility.
