import {mountRadish} from "./packages/radish/browser/host.mjs";
import {requireHighDpi, requireWebGpu} from "./test-config.mjs";

const assert = (condition, message) => { if (!condition) throw new Error(message); };
const nextFrame = () => new Promise(resolve => requestAnimationFrame(resolve));
const source = new URL("./app.mjs", import.meta.url);

async function until(description, condition, milliseconds = 6000) {
    const end = performance.now() + milliseconds;
    do {
        const value = condition();
        if (value) return value;
        await nextFrame();
    } while (performance.now() < end);
    throw new Error("Timed out waiting for " + description);
}

function semanticNodes(root) {
    return Array.from(root.querySelectorAll("[data-radish-access-id]"));
}

function named(root, name, role = null) {
    return semanticNodes(root).find(node => (!role || node.getAttribute("role") === role)
        && (node.getAttribute("aria-label") ?? node.textContent) === name);
}

function model(root, name) {
    return until(name, () => named(root, name));
}

function point(canvas, node) {
    const [x, y, w, h] = (node.getAttribute("data-radish-bounds") ?? "").split(",").map(Number);
    assert([x, y, w, h].every(Number.isFinite) && w > 0 && h > 0,
        "Missing semantic geometry for " + node.getAttribute("aria-label"));
    const rect = canvas.getBoundingClientRect();
    return {clientX: rect.left + x + w / 2, clientY: rect.top + y + h / 2};
}

function pointer(canvas, node, {pointerId = 1, pointerType = "mouse", cancel = false} = {}) {
    const common = {bubbles: true, cancelable: true, composed: true,
        pointerId, pointerType, isPrimary: true, button: 0, ...point(canvas, node)};
    canvas.dispatchEvent(new PointerEvent("pointermove", {...common, buttons: 0}));
    canvas.dispatchEvent(new PointerEvent("pointerdown", {...common, buttons: 1}));
    canvas.dispatchEvent(new PointerEvent(cancel ? "pointercancel" : "pointerup", {...common, buttons: 0}));
}

function key(target, value, options = {}) {
    const common = {bubbles: true, composed: true, cancelable: true, key: value, ...options};
    target.dispatchEvent(new KeyboardEvent("keydown", common));
    target.dispatchEvent(new KeyboardEvent("keyup", common));
}

function textEvent(target, data, inputType = "insertText", isComposing = false) {
    target.dispatchEvent(new InputEvent("beforeinput", {bubbles: true, composed: true, cancelable: true,
        data, inputType, isComposing}));
}

function composition(target, event, data) {
    target.dispatchEvent(new CompositionEvent(event, {bubbles: true, composed: true, data}));
}

function snapshot(canvas) {
    // Capture synchronously inside onFrame: WebGPU canvas data may be retired at the next paint.
    const copy = document.createElement("canvas");
    copy.width = 32;
    copy.height = 32;
    const ctx = copy.getContext("2d", {willReadFrequently: true});
    ctx.drawImage(canvas, 0, 0, copy.width, copy.height);
    const bytes = ctx.getImageData(0, 0, copy.width, copy.height).data;
    const colors = new Set();
    let opaque = 0;
    for (let i = 0; i < bytes.length; i += 4) {
        if (bytes[i + 3] !== 0) {
            colors.add(bytes[i] * 65536 + bytes[i + 1] * 256 + bytes[i + 2]);
            opaque++;
        }
    }
    return {opaque, colors: colors.size};
}

async function mounted(options, test) {
    const root = document.createElement("section");
    const canvas = document.createElement("canvas");
    canvas.style.display = "block";
    canvas.style.width = "420px";
    canvas.style.height = "320px";
    root.append(canvas);
    document.body.append(root);
    const transitions = [];
    const snapshots = new Map();
    const browserErrors = [];
    const onUnhandled = event => browserErrors.push(String(event.reason));
    window.addEventListener("unhandledrejection", onUnhandled);
    let frames = 0;
    let app;
    try {
        app = await mountRadish({
            ...options, canvas, module: source,
            onFrame(info) {
                ++frames;
                // Discard blank initial snapshots; keep first painted frame per renderer.
                if (!snapshots.has(info.renderer)) {
                    const image = snapshot(info.canvas);
                    if (image.opaque > 64 && image.colors >= 3) snapshots.set(info.renderer, image);
                }
            },
            onRendererChanged: renderer => transitions.push(renderer),
            onError: error => browserErrors.push(String(error?.stack ?? error)),
        });
        await test({app, root, snapshots, transitions, browserErrors});
        const retained = app.canvas;
        app.dispose();
        app.dispose(); // safe and idempotent
        const afterDispose = frames;
        retained.dispatchEvent(new PointerEvent("pointerdown", {bubbles: true, pointerId: 99}));
        window.dispatchEvent(new Event("resize"));
        await nextFrame();
        await nextFrame();
        assert(frames === afterDispose, "disposed runner still presented another frame");
        assert(semanticNodes(root).length === 0 && !root.querySelector("[data-radish-ime]"),
            "dispose left interactive accessibility or IME nodes");
        assert(browserErrors.length === 0, "Unhandled browser errors:\n" + browserErrors.join("\n"));
    } finally {
        app?.dispose();
        root.remove();
        window.removeEventListener("unhandledrejection", onUnhandled);
    }
}

async function configuredViewport() {
    const canvas = document.createElement("canvas");
    document.body.append(canvas);
    let app;
    try {
        app = await mountRadish({canvas, module: source, renderer: "canvas2d"});
        const rect = app.canvas.getBoundingClientRect();
        assert(rect.width === 400 && rect.height === 240,
            `Typed Radish options did not set the canvas size: ${rect.width}×${rect.height}`);
    } finally {
        app?.dispose();
        canvas.remove();
    }
}

async function exercise({app, root, snapshots}, expected) {
    await until("first nonblank frame", () => snapshots.size > 0);
    assert(app.renderer === expected || (expected === null && ["canvas2d", "webgpu"].includes(app.renderer)),
        "Unexpected backend: " + app.renderer + "; expected " + expected);
    const renderer = app.renderer;
    await until(renderer + " frame contains drawn pixels", () => snapshots.has(renderer));
    assert(app.canvas.getContext(renderer === "webgpu" ? "webgpu" : "2d") !== null,
        "Reported renderer does not own its canvas context");
    await model(root, "Count: 0");
    await model(root, "Timer settled");
    const initial = await until("initial semantic button", () => named(root, "Increment", "button"));
    const token = initial.dataset.radishAccessId;

    assert(app.canvas.style.cursor === "", "A mount changed the page's cursor before any pointer input");
    pointer(app.canvas, initial);
    await model(root, "Count: 1");
    await until("the button's declared cursor", () => app.canvas.style.cursor === "pointer");
    pointer(app.canvas, named(root, "Count: 1"));
    await until("the page's cursor outside the button", () => app.canvas.style.cursor === "");
    assert(named(root, "Increment", "button")?.dataset.radishAccessId === token,
        "Semantic ID changed for a stable keyed control");

    // A semantic action should route to the same guest Message as a canvas hit.
    named(root, "Increment", "button").click();
    await model(root, "Count: 2");
    pointer(app.canvas, named(root, "Increment", "button"), {pointerType: "touch", pointerId: 2, cancel: true});
    await nextFrame();
    await nextFrame();
    assert(named(root, "Count: 2"), "A canceled touch activated a Radish button");
    pointer(app.canvas, named(root, "Increment", "button"), {pointerType: "touch", pointerId: 3});
    await model(root, "Count: 3");

    const checkbox = await until("named checkbox", () => named(root, "Enabled", "checkbox"));
    assert(checkbox.getAttribute("aria-checked") === "false", "Initial checkbox semantics are incorrect");
    pointer(app.canvas, checkbox);
    await until("updated checkbox semantics",
        () => named(root, "Enabled", "checkbox")?.getAttribute("aria-checked") === "true");
    const keyboardCheckbox = named(root, "Enabled", "checkbox");
    keyboardCheckbox.focus();
    await until("semantic focus reached the guest", () => named(root, "Enabled", "checkbox")
        ?.dataset.radishFocused === "true");
    key(keyboardCheckbox, " ", {code: "Space"});
    await until("semantic keyboard activation",
        () => named(root, "Enabled", "checkbox")?.getAttribute("aria-checked") === "false");
    app.canvas.focus();
    key(app.canvas, "Tab", {code: "Tab"});
    await until("Tab navigated to the next Radish control", () => named(root, "Focus name", "button")
        ?.dataset.radishFocused === "true");

    // Model-issued focus, ordinary text, IME pre-edit vs commit, and field-local Enter.
    pointer(app.canvas, named(root, "Focus name", "button"));
    await until("named textbox", () => named(root, "Guest name", "textbox"));
    const ime = await until("browser edit focus", () =>
        root.contains(document.activeElement) && document.activeElement.matches("[data-radish-ime]")
            && document.activeElement);
    textEvent(ime, "Ada");
    await model(root, "Name: Ada");
    composition(ime, "compositionstart", "");
    composition(ime, "compositionupdate", "日");
    textEvent(ime, "日", "insertCompositionText", true);
    key(ime, "Enter", {code: "Enter", isComposing: true});
    await nextFrame();
    assert(named(root, "Name: Ada"), "IME preedit was incorrectly committed");
    assert(!named(root, "Submitted: 1 Ada"), "Composing Enter incorrectly submitted the field");
    composition(ime, "compositionend", "日本");
    textEvent(ime, "日本", "insertFromComposition");
    await model(root, "Name: Ada日本");
    key(document.activeElement, "Enter", {code: "Enter"});
    await model(root, "Submitted: 1 Ada日本");
    const outsideFocus = document.createElement("button");
    outsideFocus.textContent = "Outside Radish";
    root.after(outsideFocus);
    try {
        outsideFocus.focus();
        await until("focus leaving the mount disengaged its input", () => ime.hidden
            && document.activeElement === outsideFocus);
        key(outsideFocus, "Enter", {code: "Enter"});
        await nextFrame();
        assert(named(root, "Submitted: 1 Ada日本"), "An unrelated page key was delivered to Radish");
    } finally {
        outsideFocus.remove();
    }

    const scroll = named(root, "Scrollable rows");
    const end = named(root, "Scroll end");
    assert(scroll && end, "Scrollable items missing from semantics");
    assert(scroll.contains(end), "Browser semantics lost the retained parent/child hierarchy");
    const expectedRows = ["Scroll start", ...Array.from({length: 30}, (_, i) => `Scroll line ${i + 2}`), "Scroll end"];
    // A group without an aria-label inherits the concatenated textContent of
    // its descendants. Count only semantic leaves, not that extra group.
    const actualRows = semanticNodes(scroll).filter(node => !node.querySelector("[data-radish-access-id]"))
        .map(node => node.getAttribute("aria-label") ?? node.textContent)
        .filter(name => name.startsWith("Scroll "));
    assert(actualRows.length === expectedRows.length && actualRows.every((name, i) => name === expectedRows[i]),
        "Wide column lost or reordered its 32 children: " + actualRows.join(", "));
    const box = app.canvas.getBoundingClientRect();
    const outside = new WheelEvent("wheel", {bubbles: true, cancelable: true, deltaY: 72,
        clientX: box.left + 1, clientY: box.top + 1});
    app.canvas.dispatchEvent(outside);
    assert(!outside.defaultPrevented, "Wheel outside a scrollable widget blocked page scrolling");
    const oldY = Number(end.dataset.radishBounds.split(",")[1]);
    const inside = new WheelEvent("wheel", {bubbles: true, cancelable: true,
        deltaY: 72, deltaMode: 0, ...point(app.canvas, scroll)});
    app.canvas.dispatchEvent(inside);
    assert(inside.defaultPrevented, "Radish consumed a wheel event without stopping page scrolling");
    await until("wheel-induced retained scroll offset", () => {
        const y = Number(named(root, "Scroll end")?.dataset.radishBounds.split(",")[1]);
        return Number.isFinite(y) && y < oldY;
    });
    app.canvas.dispatchEvent(new WheelEvent("wheel", {bubbles: true, cancelable: true, deltaY: 2048,
        deltaMode: 0, ...point(app.canvas, scroll)}));
    await until("32nd child scrolled into the viewport", () => {
        const [, y, , height] = named(root, "Scroll end").dataset.radishBounds.split(",").map(Number);
        const [, scrollY, , scrollHeight] = scroll.dataset.radishBounds.split(",").map(Number);
        return y >= scrollY && y + height <= scrollY + scrollHeight + 1;
    });

    const canvas = app.canvas;
    const desiredWidth = Math.round(360 * devicePixelRatio);
    const desiredHeight = Math.round(312 * devicePixelRatio);
    canvas.style.width = "360px";
    canvas.style.height = "312px";
    await until("pixel-ratio-adjusted resize", () =>
        app.canvas.width === desiredWidth && app.canvas.height === desiredHeight);
    await model(root, "Count: 3");
    await model(root, "Name: Ada日本");
    return renderer;
}

function trackDevice() {
    let device;
    const gpu = {
        getPreferredCanvasFormat: (...args) => navigator.gpu.getPreferredCanvasFormat(...args),
        async requestAdapter(options) {
            const adapter = await navigator.gpu.requestAdapter(options);
            if (!adapter) return null;
            return new Proxy(adapter, {
                get(target, key) {
                    if (key === "requestDevice") return async (...args) => {
                        device = await target.requestDevice(...args);
                        return device;
                    };
                    const value = Reflect.get(target, key, target);
                    return typeof value === "function" ? value.bind(target) : value;
                },
            });
        },
    };
    return {gpu, device: () => device};
}

async function lossFallback() {
    const tracked = trackDevice();
    await mounted({gpu: tracked.gpu}, async ({app, root, snapshots}) => {
        await until("WebGPU before loss", () => app.renderer === "webgpu" && snapshots.has("webgpu"));
        const device = tracked.device();
        assert(device?.destroy, "Could not capture real GPU device");
        const old = app.canvas;
        old.style.width = "378px";
        old.style.height = "308px";
        await until("WebGPU CSS resize before loss", () => old.width === Math.round(378 * devicePixelRatio)
            && old.height === Math.round(308 * devicePixelRatio));
        pointer(app.canvas, named(root, "Increment", "button"));
        await model(root, "Count: 1");
        device.destroy();
        await until("CPU paint after GPU device loss", () => app.renderer === "canvas2d" && snapshots.has("canvas2d"));
        assert(app.canvas !== old, "Fallback reused a WebGPU canvas for Canvas 2D");
        const bounds = app.canvas.getBoundingClientRect();
        assert(Math.abs(bounds.width - 378) < 1 && Math.abs(bounds.height - 308) < 1,
            "Device loss reset CSS viewport dimensions");
        await model(root, "Count: 1");
        pointer(app.canvas, named(root, "Increment", "button"));
        await model(root, "Count: 2");
    });
}

async function independentMounts() {
    await mounted({renderer: "canvas2d"}, async left => {
        await mounted({renderer: "canvas2d"}, async right => {
            await model(left.root, "Count: 0");
            await model(right.root, "Count: 0");
            const leftButton = named(left.root, "Increment", "button");
            assert(leftButton && named(right.root, "Increment", "button"), "A mount is missing its controls");
            leftButton.click();
            await model(left.root, "Count: 1");
            assert(named(right.root, "Count: 0"), "Radish mounts share a guest model unexpectedly");
            right.app.dispose();
            assert(left.app.closed === false, "Disposing a sibling closed the live mount");
            named(left.root, "Increment", "button").click();
            await model(left.root, "Count: 2");
        });
    });
}

async function adapterRejection() {
    let offered = false;
    await mounted({gpu: {
        async requestAdapter() {
            offered = true;
            throw new Error("Intentional browser adapter refusal");
        },
    }}, async ({app, root, snapshots}) => {
        await until("Canvas 2D after adapter rejection", () => app.renderer === "canvas2d" && snapshots.has("canvas2d"));
        assert(offered, "Rejected adapter path never attempted to initialize WebGPU");
        named(root, "Increment", "button").click();
        await model(root, "Count: 1");
    });
}

async function checkModule() {
    const response = await fetch(new URL("./app.wasm", import.meta.url));
    assert(response.ok, "Could not read the compiled Wasm fixture");
    const module = await WebAssembly.compile(await response.arrayBuffer());
    const imports = WebAssembly.Module.imports(module);
    assert(imports.length > 0 && imports.every(entry => entry.module === "carrot_host" && entry.kind === "function"),
        "Radish/browser module unexpectedly imports a native or WASI symbol");
    const names = new Set(WebAssembly.Module.exports(module).filter(entry => entry.kind === "function").map(entry => entry.name));
    for (const suffix of ["start", "resize", "frame", "event", "stop"]) {
        assert(names.has("radish_web_" + suffix), "Missing guest export radish_web_" + suffix);
    }
}

export async function verify() {
    await checkModule();
    if (requireHighDpi) assert(devicePixelRatio >= 2, "Chromium did not exercise HiDPI");
    let automatic;
    await mounted({}, async state => {
        automatic = await exercise(state, requireWebGpu ? "webgpu" : null);
    });
    await configuredViewport();
    await mounted({renderer: "canvas2d"}, state => exercise(state, "canvas2d"));
    await mounted({gpu: null}, state => exercise(state, "canvas2d"));
    await adapterRejection();
    await independentMounts();
    if (automatic === "webgpu") {
        await lossFallback();
    }
    return automatic === "webgpu"
        ? "Radish browser conformance passed: WebGPU, Canvas 2D, GPU absence and live device-loss fallback"
        : "Radish browser conformance passed: Canvas 2D, WebGPU unavailable (no GPU pass)";
}
