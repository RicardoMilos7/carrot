---
title: Run Radish on Android and iOS
description: Build and launch a native Radish app with the CLI, using the same model, update, and view as desktop.
---

The Radish CLI can package an annotated Carrot app as an Android APK or
an iOS application. These are native hosts, not a WebView around the
browser build. Keep the same `App` and `#[radish_app]` model factory. The
host manages drawing, density, touch, app lifecycle, text input and the
accessible tree.

## Try the shared counter and form

Start with the [counter/form source](/api/radish/examples/mobile-counter/src/main.ct)
in `packages/radish/examples/mobile-counter`. It uses ordinary Radish buttons,
text input, and messages. The included headless test covers counting, Unicode
text, submitting, and retaining the model through viewport changes:

```sh
carrot test --offline packages/radish/examples/mobile-counter
```

A headless test does not run either mobile host. The screenshot below shows
the real app after tapping **Increment** on the hosted Android Emulator.

<figure>
  <img src="/radish/mobile-counter-android.png" width="270" height="600" alt="Android Emulator showing Count: 1, an Increment button, and the empty guest-name field." loading="lazy" decoding="async">
  <figcaption>Android Emulator, OpenGL ES presentation. This capture verifies the counter frame, not keyboard or screen-reader behavior.</figcaption>
</figure>

To start your own project use `radish new counter`; keep the generated
model factory. `radish check --target android` and
`radish check --target ios-simulator` check Carrot code without a native SDK.
Build and run the actual packages using the steps below.

## Set up the tools

[Install the Radish CLI](../cli/#install-the-cli) from the same
Carrot checkout as the app and official packages. Both commands below use
the generated entry point from `[build].entry` in `radish.toml`; do not
write a second `main`, an Android Activity, or an iOS view controller for
this example.

| CLI target | Canonical target | Artifact |
| --- | --- | --- |
| `android` | `aarch64-linux-android` | APK for an ARM64 Android device |
| `android-emulator` | `x86_64-linux-android` | APK for an x86-64 Android Emulator |
| `ios` | `aarch64-apple-ios` | Application bundle for an Apple device |
| `ios-simulator` | `aarch64-apple-ios-sim` | Application bundle for iOS Simulator on Apple Silicon |

Use the target that matches the device or emulator's processor, not the
processor of your development computer. Build artifacts live under
`target/radish/<canonical-target>/<debug-or-release>/` by default. Give
the app a reverse-DNS identifier in `[app].identifier`; this becomes its
Android application ID or iOS bundle ID. Use labels made of ASCII
letters and digits, starting with a letter, to keep one ID portable.
Use `[mobile].build-number` (1–9999, default 1) for the Android version
code and iOS bundle build number; it is separate from `app.version`.

Radish draws without any extra library. If your app also uses the
[`gpu` package](../../../packages/gpu/), set `[mobile].wgpu` to a directory in
the project that holds `<compiler target>/libwgpu_native.so` (Android) or
`.a` (iOS). Install each with `packages/gpu/tools/provider.py --target`. The
build stops if the file is missing or is for another processor.

## Android

Install JDK 17 or newer, Android SDK platform tools and build tools, an
Android SDK platform at API 35 or newer, and the Android NDK. Set
`ANDROID_HOME` to the SDK; set `JAVA_HOME` or `ANDROID_NDK_HOME` if you
need to select a specific installed toolchain. The CLI uses the
installed tools; it does not download the SDK. Connect an ARM64 Android
10+ (API 29+) device that has already accepted USB debugging, or boot an emulator
with the matching ABI. Android 10 is the runtime floor for the native
thread-local storage Carrot uses. The hosted emulator tests API 35.

From the Carrot checkout:

```sh
radish doctor --target android
radish build --target android --project packages/radish/examples/mobile-counter
adb devices
radish dev --target android --project packages/radish/examples/mobile-counter
```

For an x86-64 emulator substitute `android-emulator` for `android`.
If more than one device is present, pass `--device SERIAL` to `dev`.
A debug APK can be installed with `adb install -r <path-to-apk>` as well.
After the artifact audit passes, the [Radish mobile CI](https://github.com/RicardoMilos7/carrot/actions/workflows/radish-mobile.yml)
includes the signed `radish-mobile-counter-android-arm64-debug.apk` in
its seven-day `radish-android-smoke` artifact. This is the sample app,
not a distribution build of your project.
Hot reload is not implied by `dev` on mobile; run it again after editing
to rebuild and relaunch.

Debug APKs use a development signing key. `radish build --release`
emits an unsigned APK unless your environment supplies
`RADISH_ANDROID_KEYSTORE`, `RADISH_ANDROID_KEY_ALIAS`, and
`RADISH_ANDROID_STORE_PASSWORD`. Set `RADISH_ANDROID_KEY_PASSWORD`
only if the key has a separate password. Keep the keystore and passwords
out of the project and source control. A signed APK is not a Play Store
bundle.

## iOS Simulator

Install and select Xcode on an Apple Silicon Mac, and install an iOS
Simulator runtime through Xcode. Check for an available iPhone and use
its UUID or boot it through Xcode:

```sh
radish doctor --target ios-simulator
xcrun simctl list devices available
xcrun simctl boot <simulator-uuid>
xcrun simctl bootstatus <simulator-uuid> -b
radish dev --target ios-simulator --device <simulator-uuid> \
  --project packages/radish/examples/mobile-counter
```

Pass `--target ios` to build for an iOS 15+ device instead. Without
credentials the CLI can build an unsigned device bundle but cannot
install it. Set `RADISH_IOS_SIGN_IDENTITY` to a suitable installed
signing identity and `RADISH_IOS_PROFILE` to the provisioning profile
for the exact bundle identifier. For device `dev`, pass `--device`
with the identifier from `xcrun devicectl list devices` and use a
device configured for development that the selected Xcode can manage.
The binary's deployment minimum does not guarantee that every Xcode
version can deploy to that OS. A Simulator build is not installable on an
iPhone, and a Simulator launch is not a test of a signed device bundle or
an App Store submission.

## Choose how frames are presented

Radish rasterizes the retained scene on the CPU. Android uploads the
pixels to OpenGL ES and iOS uses Metal for presentation in `auto` mode.
If initialization fails, `auto` can use the native software presenter
instead. Select `gpu` to require the GPU presenter or `software` to
diagnose the software path deliberately:

```toml
[window]
renderer = "auto"
```

The device supplies logical size, density, safe-area insets, and keyboard
occlusion. Desktop and browser annotation configuration is not applied on
mobile, and `[window].width` or `height` do not resize a mobile window.
Suspending or replacing the surface preserves the current in-memory
model; killing the process does not. Apps can implement
`App.mobile_lifecycle` (see the [Radish API](/api/radish/index.html))
to observe background and resume, but should persist important edits when
they happen instead of relying on a final background notification.

### Safe-area and keyboard insets

`ViewportInsets` keeps logical `safe_area` insets (notches, status bars, home
indicators) separate from `obscured` insets (software keyboards and IMEs). Mark
a root `stack` `.edge_to_edge()` so full-bleed artwork never shifts while form
content opts into `.usable_area()` or `.safe_area()`:

```carrot
use radish.{Align, Insets, Tree, ViewportInsets, stack, text}

fn main() {
    let mut tree = Tree<i32>.new(390.0, 844.0)
    tree.set_viewport_insets(
        ViewportInsets.zero()
            .with_safe_area(Insets.new(47.0, 0.0, 34.0, 0.0))
            .with_keyboard_bottom(300.0),
    )
    tree.rebuild(
        stack([
            text<i32>("Backdrop").key("art").edge_to_edge(),
            text<i32>("Form").key("form").usable_area(),
        ]).edge_to_edge().align_children(Align.Stretch),
    )
    assert_eq(tree.nodes[tree.find_key("art").unwrap()].bounds.y, 0.0)
    assert_eq(tree.nodes[tree.find_key("form").unwrap()].bounds.y, 47.0)
}
```

## Package assets

Set `[assets].paths` in `radish.toml` to copy project-relative files
or directories into the mobile bundle. The relative path is preserved
below `assets/` in the APK or inside the iOS `.app`. Bundled assets
are not added to the app process's current working directory. To use
a small file from the same Radish code on every platform, you can
compile it in with Carrot's `embed` instead. Do not put credentials
or private configuration in packaged assets.

## Validate the integration

Test the shared example on both hosts before adapting it to your app:

1. Launch in portrait. The counter reads **Count: 0**. Tap **Increment**
   and check that both the drawn label and the accessibility value read
   **Count: 1**.
2. Tap **Guest name**. Enter `Zoë 🌱`, including a composed character and
   an emoji. Confirm the software keyboard does not cover the field.
   Test selection, backspace, and the keyboard's submit action. The
   **Saved** label should show the submitted value.
3. Dismiss the keyboard using the platform's control. On Android,
   system Back while the keyboard is open should dismiss the keyboard
   without losing the model. Rotate to landscape and back; the drawing
   must remain sharp and the controls must stay clear of system bars or
   a cutout. The draft and counter should survive rotation.
4. Send the app to the background, then bring it back without killing
   it. Check that the values remain and the surface draws again. A new
   process starts with a new model; this example does not persist data.
5. Turn on TalkBack or VoiceOver and navigate the labels, button and
   editor. Check spoken names, editable status, focus order and button
   activation. An accessibility-tree assertion does not verify how
   an actual screen reader speaks or navigates the app.

Capture the device model, OS version, orientation, display density and
rendering mode with any bug. GPU presentation, physical touch latency,
system keyboard composition and real screen readers need device tests
even when an emulator or simulator passes. Desktop and browser host
services do not automatically carry over to mobile; check whether the
mobile host supports a service before offering it in your app. In
particular, desktop `preferences_dir` and `storage_dir` cannot discover
a mobile sandbox: they report `PreferencesError.UnsupportedPlatform`
rather than guessing from `HOME`.

See the [support status](../status/) for the difference between
configured automation and real hardware coverage.
