import {base, requireWebGpu} from "./site-config.mjs";
import {verifyExample} from "./example_interactions.mjs";

const assert = (condition, message) => { if (!condition) throw new Error(message); };
const step = () => new Promise(resolve => setTimeout(resolve, 20));

async function until(description, condition, milliseconds = 6000) {
    const end = performance.now() + milliseconds;
    do {
        const value = condition();
        if (value) return value;
        await step();
    } while (performance.now() < end);
    throw new Error("Timed out waiting for " + description);
}

function pixels(canvas) {
    const snapshot = document.createElement("canvas");
    snapshot.width = 16;
    snapshot.height = 16;
    const context = snapshot.getContext("2d", {willReadFrequently: true});
    context.drawImage(canvas, 0, 0, 16, 16);
    const data = context.getImageData(0, 0, 16, 16).data;
    const colors = new Set();
    for (let i = 0; i < data.length; i += 4) {
        if (data[i + 3] !== 0) colors.add(`${data[i]},${data[i + 1]},${data[i + 2]}`);
    }
    return colors.size >= 3;
}

async function start(card, mode = "canvas2d") {
    const renderer = card.querySelector("[data-radish-renderer]");
    const status = card.querySelector("[data-radish-status]");
    const run = card.querySelector("[data-radish-run]");
    renderer.value = mode;
    const expected = mode === "auto" ? "WebGPU" : "Canvas 2D";
    run.click();
    await until(`${card.dataset.exampleId} ${expected} start`, () => {
        if (status.textContent.startsWith("Could not ")) {
            throw new Error(`${card.dataset.exampleId}: ${status.textContent}`);
        }
        return status.textContent === `Running with ${expected}.`;
    });
    const canvas = card.querySelector("[data-radish-viewport] canvas");
    assert(canvas && canvas.getBoundingClientRect().width > 0, "Demo did not mount a visible canvas");
    if (mode === "auto") {
        assert(canvas.getContext("webgpu") !== null, "Auto did not acquire the WebGPU canvas context");
    } else {
        await until(`${card.dataset.exampleId} drew actual pixels`, () => pixels(canvas));
    }
}

function stop(card) {
    card.querySelector("[data-radish-stop]").click();
    assert(!card.querySelector("[data-radish-viewport] canvas"), "Demo stop retained a canvas");
    assert(card.querySelector("[data-radish-still]").hidden === false, "Demo stop did not restore preview");
    assert(card.querySelector("[data-radish-status]").textContent === "Example stopped.",
        "Demo stop did not announce status");
    assert(card.ownerDocument.activeElement === card.querySelector("[data-radish-run]"),
        "Demo stop did not return focus to Run");
}

function semantic(card, name) {
    return Array.from(card.querySelectorAll("[data-radish-access-id]"))
        .find(node => (node.getAttribute("aria-label") ?? node.textContent) === name);
}

export async function verify() {
    const response = await fetch(base + "radish/live/manifest.json");
    assert(response.ok, "Built site manifest not found beneath " + base);
    const manifest = await response.json();
    assert(Array.isArray(manifest) && manifest.length >= 12 && new Set(manifest).size === manifest.length,
        "Expected all migrated and browser-only examples in the site manifest");
    const frame = document.createElement("iframe");
    frame.style.cssText = "width:1000px;height:780px;border:0";
    frame.src = base + "radish/examples/";
    document.body.append(frame);
    try {
        const doc = await until("gallery loaded", () => frame.contentDocument?.querySelector("[data-radish-live]")
            && frame.contentDocument);
        await until("gallery controller registered",
            () => doc.defaultView.customElements.get("radish-live-example"));
        const cards = Array.from(doc.querySelectorAll("[data-radish-live]"));
        assert(cards.length === manifest.length, "Gallery and asset manifest counts differ");
        assert(cards.every(card => card.querySelector("[data-radish-renderer]").value === "auto"),
            "The gallery must try WebGPU before software rendering");
        const picker = doc.querySelector("#example-picker");
        assert(picker && picker.options.length === manifest.length, "Example menu and manifest differ");
        const choose = id => {
            picker.value = id;
            picker.dispatchEvent(new frame.contentWindow.Event("change", {bubbles:true}));
        };
        const active = () => doc.querySelectorAll("[data-example-card]:not([hidden])");
        await until("Pixel Peaks opens by default", () =>
            active().length === 1 && active()[0].id === "peaks" && semantic(active()[0], "Night"));
        if (requireWebGpu) {
            await until("Pixel Peaks started on WebGPU", () =>
                doc.querySelector("#peaks canvas")?.dataset.radishRenderer === "webgpu");
        }
        assert(active()[0].querySelector(".rdx-guide-link").getBoundingClientRect().bottom <= doc.defaultView.innerHeight,
            "The default preview pushed the Pixel Peaks guide below the viewport");
        doc.querySelector('[data-step="-1"]').click();
        assert(picker.selectedIndex === picker.options.length - 1, "Previous should wrap to the last example");
        doc.querySelector('[data-step="1"]').click();
        assert(picker.value === "peaks", "Next should wrap to the first example");
        choose("loom");
        await until("Print workshop replaces Pixel Peaks", () =>
            active().length === 1 && active()[0].id === "loom" && semantic(active()[0], "Inks"));
        assert(!doc.querySelector("#peaks canvas"), "Changing examples retained the old app");
        doc.querySelector("[data-size]").click();
        await until("original canvas size", () => doc.querySelector("#loom canvas")?.getBoundingClientRect().width === 768);
        doc.querySelector("[data-size]").click();
        doc.querySelector('[data-view="code"]').click();
        assert(!doc.querySelector("#loom [data-example-code]").hidden, "Missing Print workshop source");
        assert(doc.querySelector("[data-size]").getClientRects().length === 0,
            "The 1:1 control should only appear in the preview");
        doc.querySelector('[data-view="preview"]').click();
        stop(cards.find(node => node.dataset.exampleId === "loom"));
        for (const id of manifest) {
            assert(/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(id), "Invalid example ID");
            const card = cards.find(node => node.dataset.exampleId === id);
            assert(card, "No live gallery card for " + id);
            assert(card.dataset.module === base + "radish/live/" + id + "/app.mjs",
                "Demo module ignores the GitHub Pages base");
            card.scrollIntoView();
            await start(card);
            if (id === "counter") {
                const before = await until("counter initial value", () => semantic(card, "Count: 0"));
                const action = await until("counter increment action", () => semantic(card, "Increment"));
                action.click();
                await until("live counter app changed", () => semantic(card, "Count: 1"));
                assert(!before.isConnected || (before.getAttribute("aria-label") ?? before.textContent) !== "Count: 0",
                    "Live counter kept stale initial output");
            }
            await verifyExample(id, card, {semantic, until});
            stop(card);
            if (id === "counter") {
                await start(card);
                await until("restarting counter creates a new model", () => semantic(card, "Count: 0"));
                stop(card);
            }
        }
        const counter = cards.find(node => node.dataset.exampleId === "counter");
        if (requireWebGpu) {
            await start(counter, "auto");
            await until("website Auto counter initialized", () => semantic(counter, "Count: 0"));
            semantic(counter, "Increment")?.click();
            await until("website WebGPU counter updated", () => semantic(counter, "Count: 1"));
            stop(counter);
            const assets = cards.find(node => node.dataset.exampleId === "asset-studio");
            assets.scrollIntoView();
            await start(assets, "auto");
            await verifyExample("asset-studio", assets, {semantic, until});
            assert(assets.querySelector("[data-radish-status]").textContent === "Running with WebGPU.",
                "Interactive texture/vector demo fell back to Canvas 2D unexpectedly");
            stop(assets);
        }
        frame.style.width = "390px";
        await until("narrow viewport", () => doc.defaultView.innerWidth <= 390);
        counter.scrollIntoView();
        // Cancel before the asynchronous ESM/Wasm startup has returned.
        counter.querySelector("[data-radish-run]").click();
        stop(counter);
        await step();
        assert(!counter.querySelector("[data-radish-viewport] canvas"), "Aborted start left a canvas behind");
        await start(counter);
        const viewport = counter.querySelector("[data-radish-viewport]");
        const canvas = viewport.querySelector("canvas");
        assert(canvas.getBoundingClientRect().width <= viewport.getBoundingClientRect().width + 1,
            "The live canvas overflows its narrow viewport");
        stop(counter);
        frame.src = base + "radish/architecture/";
        const loop = await until("architecture diagram", () => frame.contentDocument?.querySelector(".loop"));
        await until("architecture page loaded", () => frame.contentDocument.readyState === "complete");
        loop.querySelector('[data-change="1"]').click();
        assert(loop.querySelector("[data-msg]").textContent === "Msg.Increment"
            && loop.querySelector("[data-update]").textContent === "0 + 1 = 1"
            && loop.querySelector("[data-model]").textContent === "count = 1"
            && loop.querySelector("output").value === "1", "Increment did not complete the architecture loop");
        loop.querySelector('[data-change="-1"]').click();
        assert(loop.querySelector("[data-msg]").textContent === "Msg.Decrement"
            && loop.querySelector("output").value === "0", "Decrement did not restore the count");
        return "Every live Radish website example rendered; counter interaction, restart and teardown passed";
    } finally {
        frame.remove();
    }
}
