## Build and run an app

Install the [Radish CLI](../radish-cli/) to create a project, develop with
desktop/browser live reload, and build or bundle on desktop, browser, Android,
and iOS. A mobile build packages the same annotated model as a native APK or
iOS app, with no browser wrapper or handwritten mobile entry point. See
the [CLI and `radish.toml` guide](https://ricardomilos7.github.io/carrot/radish/docs/cli/)
for the project workflow and installation instructions. The
[mobile guide](https://ricardomilos7.github.io/carrot/radish/docs/mobile/)
covers the SDKs and how to launch the [shared counter/form](examples/mobile-counter/src/main.ct).
The Android Emulator and iOS Simulator checks are separate from physical-device
GPU, keyboard, and accessibility verification.


## Check the core API documentation

From the repository root, render the public API and check the core re-exports:

```sh
carrot doc packages/radish --output-format json --out radish-api.json
python3 tests/check_radish_core_docs.py radish-api.json
carrot doc packages/radish --out radish-api
```

The check protects descriptions and example blocks on the core application,
effect, driver, input, calendar, close guard, notice and desktop routing
pages. It does not measure completeness of every public item. Compile and run
the examples with `carrot test packages/radish --doc`, or add an item filter
such as `app.Timer`, `app.Subscription`, `platform_events.WindowInputRoutes`
or `platform_events.FileSelectionResult` for one headless example.


## Audio

`radish.AudioService` provides app-owned audio playback, mixing buses, explicit recording, and device enumeration
through `update_effect` and `AudioEvent` messages. Decoding and device calls run on the service's background thread;
the callback never calls application code. Use `AudioConfig.headless()` for tests without a device, and see
`examples/audio_player.ct` for a music player with seek/volume controls and a click-to-start microphone meter.

## Video frames

`radish.VideoSurface` accepts caller-decoded RGBA8 `graphics.Image` frames. `VideoSurface.new()` preserves the default
limit of 4 MiB per frame and queue capacity of three queued plus one displayed frame. `VideoSurface.with_budget(bytes)`
opts into an explicit total resident byte budget across queued and displayed frames, with checked frame sizes,
`VideoOffer.InvalidFrame` for oversized frames, `VideoOffer.Full` for backpressure, and generation invalidation on
seek. See the [rendering guide](https://ricardomilos7.github.io/carrot/radish/docs/rendering/#present-decoded-video-frames)
and the `VideoSurface` API docs for examples.
