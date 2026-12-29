# Running Radish in a browser

Start from an empty directory with a matching Carrot SDK and [Radish CLI](../../radish-cli/README.md)
on PATH. Build a complete static site (no npm install or separate client build):

```sh
radish new counter
radish bundle --project counter --target wasm32-browser
unzip counter/target/radish/wasm32-browser/release/bundle/counter-0.1.0-wasm32-browser.zip -d site
python3 -m http.server 8000 --bind 127.0.0.1 --directory site
```

Open `http://127.0.0.1:8000` and click **Count: 0**. It changes to **Count: 1**.
Deploy the entire extracted directory. Use HTTPS or loopback for WebGPU.

### Embed a guest in your own page

From a Carrot checkout, build the annotated example with the CLI, not a bare
`carrot build`: the CLI generates the entry point. Keep both generated files.

```sh
radish app packages/radish/browser-examples/counter.ct counter.wasm --target wasm32-browser
```

Give the canvas a CSS layout size so device pixel ratio changes don't affect its layout.

```html
<canvas id="app" style="width: 100%; height: 18rem" aria-label="Counter"></canvas>
<script type="module">
  import {mountRadish} from "./packages/radish/browser/host.mjs";

  const app = await mountRadish({
    canvas: document.getElementById("app"),
    module: new URL("./counter.mjs", import.meta.url),
    onRendererChanged: renderer => console.log(renderer),
  });

  // On route changes or when the component unmounts: app.dispose();
</script>
```

Copy `packages/radish/browser/{host,accessibility,announcements,input}.mjs` and
`packages/javascript/browser/interop.mjs` together, preserving their relative
paths. Only these browser modules are needed; the Node/Bun JavaScript adapter
is not part of this deployment.

The host attempts WebGPU by default. If it is unavailable or the device is lost,
the same app state renders through Canvas 2D. To require Canvas 2D upfront, pass
`renderer: "canvas2d"`. Do not acquire a context for the canvas before mounting.
The host owns the canvas while mounted and can swap between two elements,
since a canvas cannot change its context type. Style the canvas via its class or
its containing layout; inspect `app.canvas` for the current element. Use
`onCanvasChanged` to reattach app-specific listeners if needed. `app.renderer`
is `null` before the first frame and then `"webgpu"` or `"canvas2d"`.

Radish keeps its own logical viewport and uses the browser pixel ratio for
the backing canvas, within an 8192-pixel axis and 8 Mi-pixel backing limit. For text entry
it uses a browser IME field and projects widget semantics into HTML instead
of relying on canvas pixels for accessibility. This is a separate backend,
not a polyfill for desktop-only tray menus, native file dialogs or device
services. If an app needs browser-specific capabilities, pass an explicit
`functions` map when mounting and call its named functions via the Carrot
`javascript` package. A capability may use a Promise, but the guest must
return to the browser between polls. Do not mount unknown or untrusted
applications with access to private callbacks.

Pass an `AbortSignal` as `signal` to clean up on route changes, even when the
browser loader hasn't finished instantiating. Hidden documents suspend frames;
elapsed timers advance by the actual time between visible frames, up to a
one-hour safety limit, and do not replay time spent in a hidden tab.

## Optional system share action

An embedding page may explicitly import `canShareBrowser` and `shareBrowser`
from `share.mjs` to offer Web Share where supported. It is not enabled by
`mountRadish`. Call `shareBrowser(event, request)` directly in a trusted
click handler before awaiting other operations. The tool accepts bounded
text, an HTTP(S) URL without embedded credentials, or one app-provided
`File`; it never opens or copies a path supplied as text. The capability
check does not open the share sheet. A canceled or unsupported share does
not copy anything to the clipboard.

For manual verification, use a browser and operating system with Web
Share enabled, click a share button with synthetic text (not private
content), cancel the picker, and confirm the page reports `cancelled`
where the browser signals cancellation. Verify an unsupported browser
shows the feature as unavailable, and inspect that no clipboard or
network action occurs before an OS target is selected. Actual share
targets and confirmation behavior belong to the browser and OS.

## Transient announcements

Return `Effect.announce(key, AnnouncementPriority.Polite, text)` after an app
update to announce a short status message. Use `Urgent` sparingly. A mounted
browser publishes announcements after updating its accessibility projection.
Pending speech is not serialized and is cleared when the mount closes or its
document is hidden. Screen-reader delivery depends on the browser and assistive
technology; publishing a message does not confirm that it was spoken.

## Optional rich clipboard

Import `createRichClipboard` from `rich-clipboard.mjs` to opt in on browsers
that implement the Clipboard API. Call `read(event)` or
`write(event, { plain, html })` directly from a trusted gesture while
transient activation is still present. Plain text is required; optional HTML
is restricted to inert formatting, with no attributes or resource loading.
Unsupported and denied operations fail without a plain-text fallback. As
with other browser capabilities, this adapter does not grant clipboard access
to a guest on its own.

Generated apps report their next visual or effect deadline to the host. A
static app parks instead of polling Wasm on every animation frame. Input,
resize, changes to display scale/visibility, timers, subscriptions and device
loss wake it; disposing a mount removes its pending callbacks. Older guests
without a deadline export retain the previous continuous frame loop.
