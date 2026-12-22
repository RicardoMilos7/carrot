# Radish native mobile contract

Issue [#1971](https://github.com/RicardoMilos7/carrot/issues/1971) tracks
native Android and iOS apps. This contract does not count browser builds,
hosted web views, or compiling an object file as a working mobile app.

## App and host boundary

- **RM1. One app model.** The same annotated Carrot app factory and
  `App<Msg>` implementation must work on mobile without handwritten
  platform entry points. The Radish CLI owns native build and packaging;
  SDK tools, versions, minimum OS requirements, and signing requirements
  must be surfaced explicitly rather than downloading tools or signing
  on the user's behalf.
- **RM2. Lifecycle.** The native UI thread owns the model and surface.
  Pausing or losing a surface stops frame delivery but does not discard
  the in-memory model. Resuming must not deliver the suspended interval
  as a single elapsed frame. Final teardown is safe after failed startup
  and releases the surface, input state, timers, and model.
- **RM3. Geometry.** Touch, viewport, and accessibility bounds share
  logical app coordinates. Density changes and rotation update the
  viewport; system safe areas and keyboard occlusion are supplied
  separately so app content does not disappear behind system UI.
- **RM4. Input.** A cancelled touch must not activate a control. Text
  editing distinguishes committed text from composition and retains
  Unicode. Back first reaches the app or active native input and then
  falls through to the OS if unhandled.
- **RM5. Rendering.** A native GPU presentation surface must not imply
  that Radish rasterizes the scene on the GPU. Report and test the actual
  rendering path and any software fallback. Never silently report a
  renderer as active after surface initialization fails.
- **RM6. Services.** Accessibility must expose usable labels, state,
  bounds, and actions through the host's accessibility system. Unsupported
  platform services and unsupported SDK or target combinations must fail
  explicitly, not return fabricated success.

## Acceptance

Use a shared annotated Counter/form app. Build and install an APK and a
simulator app, launch each on its matching runtime, and check that Radish
receives input and updates the UI. Also cover touch cancellation, density
and rotation, safe areas, input composition, back behavior, pause/resume,
and teardown, as well as native accessibility. Keep compile and packaging
checks, emulator and simulator runs, and physical-device hardware/input
checks distinct in the reported results. Test desktop and browser entry
points for regressions.
