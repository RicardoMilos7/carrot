---
title: Run Radish in the browser
description: Compile a Radish app to WebAssembly, mount a canvas, and grant selected browser services.
---

The browser runner uses the same Radish `App`, typed messages, and views as the
desktop runner. The browser owns the frame loop, canvas, and input. Mount the
app explicitly instead of opening a desktop window. [Try the running examples](../../examples/).

Use the menu or the previous and next arrows to switch apps. The examples
try WebGPU first. The status below the preview shows which renderer is running.
If WebGPU is unavailable, the app uses Canvas 2D. To force software rendering,
select **Stop**, choose **Canvas 2D**, then select **Run example**.

In [Pixel Peaks](../../examples/#peaks),
choose **Night** to redraw the lake. In [Print workshop](../../examples/#loom),
choose **Shuffle** to change the pattern or **Inks** to keep the layout and
change its colors. Select **1:1** to use the original window size. **Save PNG**
downloads the current frame. The **Carrot source** tab shows the program
compiled for that example and lets you copy or download it.

## Build and serve an app

Start from the [browser counter source](https://github.com/RicardoMilos7/carrot/blob/main/packages/radish/browser-examples/counter.ct).
Its exported `radish_web_start` gives the runner an initial model and the size
of the viewport. The counter, update, and view all run in compiled Carrot.

From a checkout with a current compiler and a WebAssembly linker on `PATH`
(or set `CARROT_WASM_LD` to an installed `wasm-ld`):

```sh
mkdir -p dist/packages
carrot build --release --target wasm32-browser packages/radish/browser-examples/counter.ct -o dist/counter.wasm
mkdir -p dist/packages/radish dist/packages/javascript
cp -R packages/radish/browser dist/packages/radish/
cp -R packages/javascript/browser dist/packages/javascript/
```

The build produces `counter.wasm` and `counter.mjs`. Keep them adjacent.
Keep the Radish and JavaScript browser directories at the paths above so the
host can import its JavaScript package adapters. Place this `index.html` beside
the compiled module:

```html
<canvas id="counter" aria-label="Radish counter" style="width: 100%; height: 18rem"></canvas>
<script type="module">
  import { mountRadish } from "./packages/radish/browser/host.mjs";
  const app = await mountRadish({
    canvas: document.getElementById("counter"),
    module: new URL("./counter.mjs", import.meta.url),
  });
  window.addEventListener("pagehide", () => app.dispose(), { once: true });
</script>
```

Serve the directory over HTTPS, or from loopback for local development. Use a
server that serves `.wasm` as `application/wasm`; don't open the HTML as a
`file:` URL. Use relative URLs when deploying under a GitHub Pages project or
version path.

## Choose a renderer

The default, `renderer: "auto"`, tries WebGPU and uses Canvas 2D with the
software renderer if WebGPU is unavailable. Set `renderer: "canvas2d"` to force
software when testing. Mount on a canvas with no existing context: switching
renderer can replace the display canvas because a browser canvas cannot hold
both context types. Give the canvas a CSS size independent of its backing
pixels; the host handles resizing and device pixel ratio.

## Use browser capabilities

The browser cannot open native windows, enumerate local paths, or access the
clipboard and storage just because an app imports Radish. Grant only the named
callbacks the app needs. The official JavaScript package provides browser-side
text and JSON adapters in `packages/javascript/browser/interop.mjs`. A capability
can answer synchronously or return a Promise; browser code must return control
to the event loop while a request is pending.

The [copy-note demo](../../examples/#clipboard-notes) grants a single clipboard
write callback, triggered by an explicit action. The [local-draft demo](../../examples/#local-draft)
stores a bounded draft under one site-local key. Storage and clipboard policies
remain under the browser's control. The [sprite editor](../../examples/#sprite-editor)
uses browser file selection and download instead of filesystem paths.

## Verify the app

Check pointer and touch input, tab order, focus, editable text, resizing and
teardown with both renderer modes. Test your actual browser and screen reader;
an automated semantic-tree or pixel check does not exercise a live assistive
client. Treat desktop hardware and browser support as separate checks.
