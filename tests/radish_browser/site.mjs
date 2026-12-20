import {base} from "./site-config.mjs";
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

async function start(card) {
    const renderer = card.querySelector("[data-radish-renderer]");
    const status = card.querySelector("[data-radish-status]");
    const run = card.querySelector("[data-radish-run]");
    renderer.value = "canvas2d";
    run.click();
    await until(`${card.dataset.exampleId} Canvas 2D start`, () => {
        if (status.textContent.startsWith("Could not start")) {
            throw new Error(`${card.dataset.exampleId}: ${status.textContent}`);
        }
        return status.textContent === "Running with Canvas 2D.";
    });
    const canvas = card.querySelector("[data-radish-viewport] canvas");
    assert(canvas && canvas.getBoundingClientRect().width > 0, "Demo did not mount a visible canvas");
    await until(`${card.dataset.exampleId} drew actual pixels`, () => pixels(canvas));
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
        await doc.defaultView.customElements.whenDefined("radish-live-example");
        const cards = Array.from(doc.querySelectorAll("[data-radish-live]"));
        assert(cards.length === manifest.length, "Gallery and asset manifest counts differ");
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
        return "Every live Radish website example rendered; counter interaction, restart and teardown passed";
    } finally {
        frame.remove();
    }
}
