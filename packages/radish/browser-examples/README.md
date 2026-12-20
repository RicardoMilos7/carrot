# Radish browser sample apps

These stand-alone Carrot sources drive the live Radish website gallery. Each
app declares its model factory with `#[radish_app(...)]`. They render the same Radish views under WebGPU and Canvas 2D; the HTML shell does
not reconstruct the controls. The desktop originals remain available under
`packages/radish/examples/` and `website/native-examples/`.

- **Start here:** `counter.ct` shows app messages, views, and the shared `#[radish_app]` entry point.
  `form-validation.ct` adds keyed text input and announcements.
- **Widgets and drawing:** `layout-and-styling.ct`, `screen-stack.ct`,
  `undo-notices.ct`, `delivery-calendar.ct` and `chart-canvas.ct` show
  styles, scoped navigation, notices, typed dates and DisplayList drawing.
- **Assets and files:** `asset-studio.ct` installs the supplied PNG and SVG
  bytes in an app-owned asset catalog. `sprite-editor.ct` imports a chosen
  32×32 PNG and can download updated PNG bytes. The browser never treats
  a string supplied by the app as a path on the user's computer.
- **Browser services:** `persisted-tasks.ct` and `local-draft.ct` use a
  demo-specific browser storage entry. `clipboard-notes.ct` requests a
  clipboard write only when the user presses Copy.

To build and serve all examples together, use the website preview described in
[`website/README.md`](../../../website/README.md). To embed a single guest,
build an annotated source with `radish app counter.ct counter.wasm --target wasm32-browser`
(the CLI reads Radish’s declared annotation and generates the wrapper). Only a
custom host with an explicitly written guest entry uses
`carrot build --target wasm32-browser` directly. Deploy the generated ES module
beside its WebAssembly. Preserve the package layout for ES module imports:

```text
packages/radish/browser/
packages/radish/browser-examples/capabilities.mjs
packages/javascript/browser/
counter.mjs
counter.wasm
```

A plain counter does not need any capabilities. An embedder that wants
clipboard, storage, files or assets passes explicit callbacks. For example:

```js
import { mountRadish } from "./packages/radish/browser/host.mjs";
import { createExampleCapabilities } from "./packages/radish/browser-examples/capabilities.mjs";
import { textFunction } from "./packages/javascript/browser/interop.mjs";

const { functions, dispose } = createExampleCapabilities("clipboard-notes", { textFunction });
try {
    const app = await mountRadish({
        canvas: document.querySelector("#demo"),
        module: new URL("./clipboard-notes.mjs", import.meta.url),
        functions,
    });
    window.addEventListener("pagehide", () => { app.dispose(); dispose(); }, { once: true });
} catch (error) {
    dispose();
    throw error;
}
```

Use a secure browser context (HTTPS, or localhost for development). Real
clipboard and file picker behavior depends on browser permissions and user
activation. Local storage can be disabled or cleared and is not synced to a
server. The sample exposes only fixed capability names; host code should not
allow a guest to choose arbitrary storage keys, file paths or URLs.
