---
title: Radish CLI and radish.toml
description: Install the Radish CLI, start a project, and configure desktop, browser, and mobile builds.
---

Install the Radish CLI as the standard way to work on a Radish app. It
generates the entry point from `#[radish_app]` and drives Carrot with the
project's settings. Keep compiler, package, and dependency settings in
`carrot.toml`; put application settings in `radish.toml`.

## Install the CLI

Use a Carrot compiler and official packages from the same release or
checkout as the CLI. From the root of that checkout:

```sh
export CARROT_PACKAGES="$PWD/packages"
root="$PWD/.radish-cli"
carrot install --path packages/radish-cli --offline --root "$root" --no-modify-path
export PATH="$root/bin:$PATH"
radish --help
```

On Windows, run the equivalent from PowerShell:

```powershell
$env:CARROT_PACKAGES = Join-Path (Get-Location) 'packages'
$root = Join-Path (Get-Location) '.radish-cli'
carrot install --path packages/radish-cli --offline --root $root --no-modify-path
$env:PATH = (Join-Path $root 'bin') + ';' + $env:PATH
radish --help
```

These examples add the install directory to this shell only, without
editing a shell profile. From a new shell, add that directory to
`PATH` again or call the installed executable directly (`radish.exe` on
Windows). To use Carrot's default install root, omit `--root`. If Radish
needs to invoke a different Carrot executable, set `CARROT` to its
absolute path.

## Start a project

```sh
radish new counter
cd counter
radish config
radish check
radish dev
```

`new` writes `radish.toml`, `carrot.toml`, and an annotated counter in
`src/main.ct`. Edit the counter while developing, and use `radish build --release`
when you want an optimized artifact. An existing app can opt in without
overwriting its source or its Carrot manifest:

```sh
radish init --project my_app --entry src/main.ct
radish check --project my_app
```

An annotated entry under `src/` is compiled inside its Carrot package, not
as a copied script. Put path, Git and official dependencies in `carrot.toml`;
relative paths use the manifest directory. The generated startup code can
call a private factory without changing the source. Errors in your code and
its dependencies point back to the original files, including in
`radish check --json-errors`. Errors confined to generated startup code
point to a separate generated file.

For an optional dependency, select its Carrot feature with
`radish check --features "maps,labels"`, or set
`features = ["maps", "labels"]` under `[build]` in `radish.toml` for all
targets. Set `locked = true` only after resolving the project's lockfile;
`default-features = false` disables the root package's defaults.
For a project entry outside `src/`, register its path as `[[bin]]` in
`carrot.toml` so normal package tooling and Radish agree on ownership.
Loose scripts can still use leading script dependencies.
For a conventional multi-file Carrot package with its own `main`, set
`entry = "."` to build the package normally. Manual entry points own
startup, so manifest window defaults do not rewrite them. A manual browser
entry also needs the [Radish host lifecycle exports](../browser/)
if you want to use Radish's browser preview or bundle. Mobile builds require
an annotated source entry; use a model factory instead of `entry = "."`.
See the [desktop guide](../desktop/#start-an-app) for a complete annotated counter.

Select an explicit project directory or `radish.toml` with `--project`.
For `init`, select an existing directory instead of a manifest path.
Without the flag, Radish uses the current directory; it doesn't walk up
to an ancestor project. Project commands read the same validated
manifest. Builds call Carrot in offline mode; prepare dependencies
beforehand if your project needs them.

## Configure radish.toml

This is a portable starting point. The settings other than `[app].name`
can be omitted; values shown are the defaults here, or depend on the app
name.

```toml
[app]
name = "counter"
title = "counter"
identifier = "org.radish.counter"
version = "0.1.0"

[build]
entry = "src/main.ct"
target = "native"
out-dir = "target/radish"

[window]
width = 800
height = 600
renderer = "auto"

[mobile]
build-number = 1
# wgpu = "vendor/wgpu"  # only for apps that use the gpu package themselves

[assets]
paths = []

[dev]
watch = []
debounce-ms = 200
port = 4173

[bundle]
format = "archive"
depends = []
```

| Key | Meaning |
| --- | --- |
| `app.name` | Required portable app and output name (up to 64 bytes). Start with an ASCII letter; continue with ASCII letters, digits, underscores, or hyphens. |
| `app.title` | Human-readable title; defaults to the name. |
| `app.identifier` | Reverse-DNS application identifier; defaults to `org.radish.<slug>`, with the name lowercased and separators normalized for the target. An Android default uses underscores rather than hyphens. For one explicit ID across both phones, use reverse-DNS labels of letters and digits that begin with a letter. |
| `app.version` | Semantic version of the app, separate from the compiler version. |
| `build.entry` | Annotated source file relative to the project, or `"."` for an existing Carrot package with a manual entry point. |
| `build.target` | Default target when no CLI `--target` is given. |
| `build.out-dir` | Project-relative root for generated output. |
| `window.width`, `window.height` | Default logical window dimensions, from 1 through 8192 each. For a browser app these are CSS pixels. A mobile window gets its bounds from the OS. |
| `window.renderer` | `auto`, `gpu`, or `software`. On the browser, software selects Canvas 2D. On mobile, `auto` tries OpenGL ES or Metal presentation and falls back; `gpu` requires the GPU presenter, and `software` bypasses it. |
| `mobile.build-number` | Android version code and iOS bundle build number, from 1 through 9999. Increment this separately from `app.version` for mobile updates. |
| `assets.paths` | Project-relative files or directories for the browser preview and desktop/mobile packaging. Do not include symlinks or an output directory. |
| `dev.watch` | Extra project-relative paths to watch in development. |
| `dev.debounce-ms` | Time to wait for edits to settle before rebuilding, from 25 through 10000 milliseconds. |
| `dev.port` | Loopback port for the browser development server, from 1 through 65535. |
| `bundle.format` | `archive` selects the default format for the target. Explicit forms are `zip` for browser/Windows archives, `deb` for Linux, `apk` for Android, and `app` for iOS. |
| `bundle.maintainer` | Debian maintainer contact, such as `"Name <mail@example.org>"`. No default. |
| `bundle.depends` | List of literal Debian dependencies. Defaults to an empty list. |

Keep the manifest UTF-8 and no larger than 256 KiB. Each list accepts up
to 256 strings. Use forward slashes in relative paths, including on Windows. Do not use
parent traversal or output through symlinks. Radish reports an unknown
table or key, wrong value type, or invalid setting rather than silently
ignoring it.

For annotated apps, `[window]` supplies defaults only when the annotation
omits options for that target. A `DesktopConfig<Model, Msg>` provider
continues to control desktop startup, and a `browser:` configuration
function controls browser defaults. Neither is used by the mobile runner;
mobile takes its renderer from `[window].renderer` and its geometry from the OS. An embedding browser host can still
override the page's size or renderer. A command-line `--target` overrides
`[build].target` for one command without editing the manifest.

## Build for desktop, browser, or mobile

```sh
radish build --release
radish build --target wasm32-browser --release
radish build --target android
radish build --target ios-simulator
```

A build prints its artifact path. Build output is grouped below
`<out-dir>/<target>/<debug-or-release>/`. Executables use the app name,
with `.exe` on Windows; a browser build emits `.wasm` and its matching
`.mjs` loader. A mobile build emits an APK or `.app` directory in that profile. To test that the app compiles without producing a program,
use `radish check` with the same project and target flags.

| Target | Build and test on |
| --- | --- |
| `native` | The current supported desktop host. |
| `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | 64-bit Linux. Cross-linking needs the matching compiler, libraries, and sysroot. |
| `aarch64-apple-darwin` | Apple Silicon macOS. Use an Apple toolchain, SDK, and linker. |
| `x86_64-apple-darwin` | Legacy Intel macOS cross target. Intel Macs are not officially supported hosts. |
| `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` | 64-bit Windows. Use the appropriate MSVC tools and Windows SDK or a Carrot-supported cross-linker. |
| `wasm32-browser` | Serve to a browser. Use a Wasm linker and test the host, input, and renderer in a browser. |
| `android`, `android-emulator` | Native ARM64 device or x86-64 Emulator APK. |
| `ios`, `ios-simulator` | Native ARM64 device or Apple Silicon Simulator application bundle. |

`web` is an alias for `wasm32-browser`. Desktop targets also accept
`linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`,
`windows-x86_64`, and `windows-aarch64`. Aliases use the canonical target
name in the output path.

See the Carrot [cross-compilation reference](../../../reference/cli/#building-for-another-platform)
for linker and SDK configuration, the [desktop guide](../desktop/) for
native providers, and the [browser guide](../browser/) for embedding.
Cross-compiling does not establish that the program launches or works on
the target machine.

For Android and iOS SDK requirements, device selection, and signing,
see [Run on Android and iOS](../mobile/). A browser build running on a phone
is separate from these native mobile targets.

## Develop with live reload

```sh
radish dev
radish serve --port 4173
```

`dev` runs the configured target; `serve` selects `wasm32-browser`.
The development loop watches source, configuration, and assets. Add
other inputs to `[dev].watch`. Radish waits for edits to settle, asks
Carrot to rebuild, and restarts the desktop process or reloads the
browser after a successful build. A failed rebuild prints diagnostics
and keeps the last successful app available. Reload starts a new model;
it does not patch the old process or preserve in-memory state.

Open the exact loopback URL that `radish serve` prints. The development
server only exposes staged app files and is not for deployment. Pick a
different `--port` if one is already in use. Stop with Ctrl+C; restart
the CLI to switch targets or ports. For desktop dev, use a target the
current machine can run. On [mobile](../mobile/), `dev` builds, installs,
and launches on the selected emulator, simulator, or device without
starting the live-reload loop; pass `--device` when needed.

## Bundle a release

```sh
radish bundle --target wasm32-browser
radish bundle --target native
```

Bundling builds with the release profile, then puts the packaged artifact
under the release directory's `bundle/` subdirectory. Existing bundles are
not overwritten. The browser bundle is a ZIP
for static hosting. Publish the contents from an HTTPS origin (loopback
is also valid for local tests). Keep the loader, Wasm, launch page, and
host modules together. Set the server to serve `.wasm` as
`application/wasm`; a `file:` URL is not a suitable test host.
The browser preview and bundle accept up to 64 MiB per file and 512 MiB
of input data. Only declare public assets; these files ship in the ZIP.

`radish bundle --target android` and `radish bundle --target ios` build
a release APK or `.app` in the release profile directory itself, not
in a separate archive. Use the [mobile signing settings](../mobile/)
for a device distribution build. These commands do not export an Android
App Bundle, an IPA, or submit to either store.

Desktop bundle output depends on the target: Windows uses ZIP, while
Linux and macOS use compressed tar (including the macOS `.app` layout).
Desktop staging currently runs from a Linux host using the existing
packager. Runtime provider declarations and target-specific staging
still belong in `[tool.radish.targets.*]` in `carrot.toml` when you need them.
See [staging on the desktop](../desktop/) for providers and smoke testing.

For an unsigned Debian package, request `--format deb` on a Linux target
and supply `--maintainer "Name <mail@example.org>"`. Give literal Debian
dependencies with repeatable `--depends` values. You can also set these
in `[bundle]`; flags take precedence, and supplying dependencies on the
command line replaces, rather than appends to, the manifest list. Generic portable
archives are not OS installers. Use your platform's release tooling for
Windows code signing or macOS signing and notarization; the detached
signature commands below do not replace either.

## Project commands

Run `radish --version` to identify the CLI and `radish <command> --help`
for options recognized by your installed version.
Commands that accept `--project PATH` resolve that directory or manifest
directly. The default profile is debug; pass `--release` for an optimized
build wherever the command accepts it.

| Command | Options and behavior |
| --- | --- |
| `radish new PATH` | Scaffold an app in a new directory with an existing parent. Optional `--name NAME` overrides the inferred name. |
| `radish init` | In a current or selected `--project PATH`, write a new manifest only. Override the defaults with `--name NAME` or `--entry FILE`. |
| `radish config` | Validate and print the resolved configuration for `--project PATH`. |
| `radish check` | Type-check without publishing output; accepts `--project PATH`, `--target TARGET`, and `--release`. |
| `radish build` | Compile and print the artifact path; accepts `--project PATH`, `--target TARGET`, and `--release`. |
| `radish dev` | Develop and rebuild after edits. Accepts `--project PATH`, `--target TARGET`, and `--release`; `--port PORT` applies only to browser development. For mobile, build, install, and launch once; use `--device ID` to select the destination. |
| `radish serve` | Develop with the browser target. Accepts `--project PATH`, `--release`, and `--port PORT`. |
| `radish bundle` | Build and package a release; accepts `--project PATH`, `--target TARGET`, `--format FORMAT`, `--maintainer CONTACT`, and repeatable `--depends RELATION`. |
| `radish app SOURCE OUTPUT` | Build an individual annotated source without a project manifest. Accepts `--target native\|wasm32-browser`, `--release`, and `--check`. The output directory must already exist. |

## Developer utilities

| Command | Options and behavior |
| --- | --- |
| `radish info`, `radish doctor` | Report toolchain information or check prerequisites. Use `--target TARGET` to inspect another target. |
| `radish icon SOURCE OUTPUT-DIR` | Create PNG, ICO, and ICNS icons from a square PNG of up to 2048 × 2048 and 16 MiB. Use a new directory with an existing parent. |
| `radish clean` | Remove only Radish-marked build profiles for `--project PATH`. Leaves unmarked directories, the output root, and the compiler cache alone. |
| `radish completions SHELL` | Print completions for `bash`, `zsh`, `fish`, or `powershell`. Redirect to a file and review it before loading it in your shell. |

```sh
radish doctor --target wasm32-browser
radish icon artwork/logo.png icons
radish completions bash > radish.bash
```

`doctor` compiles and links a minimal probe; it does not run it or
verify a window, GPU, or an app's dependencies. On mobile it checks the
selected Android or Xcode SDK and links a native probe; use `dev` on an
emulator, simulator, or device to test the app. `icon` writes PNGs at
16, 32, 48, 64, 128, 192, 256, 512, and 1024 pixels. `icon.ico`
packs the Windows sizes up to 256 px and `icon.icns` packs the macOS
sizes from 128 to 1024 px.

Do not run `clean` during a build or put files you want to keep under
a marked `debug/` or `release/` directory. It removes the whole marked
profile and refuses links or special entries.

To make a detached signature for a local release artifact, use OpenSSL
3.x through `radish signer`. This is not a platform code-signing tool.
Keep private keys out of the project and in an owner-only directory.
In particular, protect the parent directory with the appropriate ACL on
Windows. Distribute the public key through a channel your users already
trust:

```sh
radish signer generate --key private.pem
radish signer public --key private.pem --output public.pem
radish signer sign --key private.pem --input release.zip --output release.sig
radish signer verify --key public.pem --input release.zip --signature release.sig
```

The generated Ed25519 signature is binary. The signer invokes
`openssl` from `PATH`, caps artifacts at 128 MiB and key/signature
files at 64 KiB, and never overwrites an existing output. Verification
checks the exact file bytes against the supplied public key; it does not identify who owns the
public key or notarize a macOS app.

## Low-level distribution commands

These commands operate on existing stages and prebuilt programs without
running their executables:

| Command | Options and behavior |
| --- | --- |
| `radish verify STAGE` | Verify stage contents. Optional `--sha256 DIGEST` pins the expected `bundle.json` digest. |
| `radish archive STAGE OUTPUT-DIR` | Write a portable archive from a verified stage. Accepts `--sha256 DIGEST`. |
| `radish deb STAGE OUTPUT-DIR` | Package a verified Linux stage as an unsigned Debian package. Requires `--maintainer CONTACT`; accepts repeatable `--depends RELATION` and `--sha256 DIGEST`. |
| `radish stage MANIFEST NEW-DIR` | Stage a prebuilt desktop app from its `carrot.toml`. Requires `--target PLATFORM-ARCH` and `--executable FILE`. |
| `radish dist MANIFEST OUTPUT-DIR` | Stage and package a prebuilt app. Requires `--target PLATFORM-ARCH` and `--executable FILE`; accepts `--format archive\|deb`, `--maintainer CONTACT`, repeatable `--depends RELATION`, and `--sha256 DIGEST`. |

`stage` and `dist` run on Linux. For their prebuilt targets, use
`linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64`,
`windows-x86_64`, or `windows-aarch64`. The output directory for
`archive`, `deb`, and `dist` must exist; `stage` needs a new directory.
See the [Radish CLI README](https://github.com/RicardoMilos7/carrot/tree/main/packages/radish-cli#radish-cli)
for the stage manifest, output limits, and low-level packaging examples.

## Environment variables

| Variable | Use |
| --- | --- |
| `CARROT` | Path to the Carrot executable used by Radish; default: `carrot` on `PATH`. |
| `CARROT_PACKAGES` | Directory with the matching official packages, including the browser host shipped with Radish. |
| `CARROT_HOME`, `CARROT_TARGET_DIR`, `CARROT_JOBS` | Carrot cache home, intermediate build directory, and worker count. These are inherited by the compiler; the Radish artifact still goes to `[build].out-dir`. |
| `CARROT_WASM_LD` | Wasm linker executable when not found on `PATH`. |
| `CARROT_CC`, `CARROT_SYSROOT`, `CARROT_LD` | Cross-linker inputs as described in [Building for another platform](../../../reference/cli/#building-for-another-platform). |

## Troubleshooting

- If `carrot` isn't found or doesn't recognize the syntax in the generated
  entry, install a matching compiler and set `CARROT` to that executable.
  In a checkout, use `CARROT_PACKAGES` to select the matching local
  `packages` directory.
- If the manifest is rejected, run `radish config --project PATH` to check
  which project you selected. Use literal project-relative paths, not
  home-directory shorthands.
- If two entry points are reported, keep either the typed annotation or the
  manual entry point, not both in the same standalone app source.
- If the output directory exists but wasn't created by Radish, choose
  an empty output location or set a different `[build].out-dir`. Radish
  will not take over a nonempty directory it does not recognize.
- If linking fails, check the target SDK and linker first. To separate a
  frontend error from a linker or runtime issue, try `radish check` for
  the same target.
