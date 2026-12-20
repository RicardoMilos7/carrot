import assert from "node:assert/strict";
import test from "node:test";

import { textFunction } from "../../packages/javascript/browser/interop.mjs";
import { createExampleCapabilities } from "../../packages/radish/browser-examples/capabilities.mjs";

const encode = value => new TextEncoder().encode(value);
const decode = value => new TextDecoder().decode(value);

function browserHarness(pathname = "/carrot/radish/examples/") {
    const elements = [];
    const storage = new Map();
    const clipboard = [];
    const blobs = new Map();
    const revoked = [];
    const timers = new Map();
    let next = 0;
    class Element extends EventTarget {
        constructor(tag) {
            super();
            this.tag = tag;
        }
        click() { this.clicked = true; }
        showPicker() { this.opened = true; }
        remove() { this.removed = true; }
    }
    const document = {
        createElement: tag => new Element(tag),
        body: { append: element => elements.push(element) },
        location: { pathname },
        defaultView: {
            navigator: { clipboard: { async writeText(value) { clipboard.push(value); } } },
            localStorage: { getItem: key => storage.get(key), setItem: (key, value) => storage.set(key, value) },
            Blob,
            URL: {
                createObjectURL(blob) { const key = `blob:demo-${++next}`; blobs.set(key, blob); return key; },
                revokeObjectURL(key) { revoked.push(key); blobs.delete(key); },
            },
            setTimeout(fn) { const id = ++next; timers.set(id, fn); return id; },
            clearTimeout(id) { timers.delete(id); },
        },
    };
    return { document, elements, clipboard, storage, blobs, revoked, timers };
}

function mount(id, env, assets) {
    return createExampleCapabilities(id, { document: env.document, textFunction, assets });
}

test("ordinary demos have no browser privileges; asset studio receives only preloaded bytes", () => {
    const env = browserHarness();
    assert.equal(mount("counter", env).functions.size, 0);
    assert.throws(() => mount("asset-studio", env), /Missing Radish demo asset/);
    const orchard = new Uint8Array([5, 6, 7]);
    const client = mount("asset-studio", env, { orchard, pulse: new Uint8Array([8]) });
    assert.deepEqual([...client.functions.keys()], ["radish.demo.asset.orchard", "radish.demo.asset.pulse"]);
    const load = client.functions.get("radish.demo.asset.orchard");
    orchard[0] = 4;
    assert.deepEqual([...load(encode(""))], [5, 6, 7]);
    assert.throws(() => load(encode("https://example.invalid")), /Unexpected/);
    client.dispose();
    assert.throws(() => load(encode("")), /expired/);
});

test("Unicode storage round-trips and does not expose a caller-controlled key", () => {
    const env = browserHarness();
    const client = mount("local-draft", env);
    const read = client.functions.get("radish.demo.store.read");
    const write = client.functions.get("radish.demo.store.write");
    const note = "芽🌱\nBed 04";
    assert.equal(decode(read(encode(""))), "");
    assert.equal(decode(write(encode(note))), "");
    assert.equal(decode(read(encode(""))), note);
    assert.equal(decode(mount("persisted-tasks", env).functions.get("radish.demo.store.read")(encode(""))), "");
    env.document.location.pathname = "/nightly/radish/examples/";
    assert.equal(decode(mount("local-draft", env).functions.get("radish.demo.store.read")(encode(""))), "");
    assert.throws(() => read(encode("some-other-key")), /does not take a key/);
    assert.throws(() => write(encode("x".repeat(32769))), /too long/);
    client.dispose();
    client.dispose();
    assert.throws(() => write(encode("expired")), /expired/);
});

test("clipboard helper writes only requested text and surfaces permission denial", async () => {
    const env = browserHarness();
    const client = mount("clipboard-notes", env);
    assert.deepEqual([...client.functions.keys()], ["radish.demo.clipboard.write"]);
    const write = client.functions.get("radish.demo.clipboard.write");
    assert.equal(decode(await write(encode("sow radishes 🌱"))), "");
    assert.deepEqual(env.clipboard, ["sow radishes 🌱"]);
    env.document.defaultView.navigator.clipboard = { async writeText() { throw new Error("denied"); } };
    await assert.rejects(write(encode("blocked")), /denied/);
});

test("sprite selection handles bounded bytes, cancel, busy, and disposal", async () => {
    const env = browserHarness();
    const client = mount("sprite-editor", env);
    const select = client.functions.get("radish.demo.sprite.open");
    const pending = select(encode(""));
    const picker = env.elements.at(-1);
    assert.equal(picker.opened, true);
    assert.equal(picker.accept, "image/png,.png");
    assert.throws(() => select(encode("")), /already open/);
    picker.files = [{ size: 2, async arrayBuffer() { return new Uint8Array([23, 24]).buffer; } }];
    picker.dispatchEvent(new Event("change"));
    assert.deepEqual([...(await pending)], [23, 24]);
    assert.equal(picker.removed, true);

    const excessive = select(encode(""));
    const oversized = env.elements.at(-1);
    oversized.files = [{ size: 1_048_577, arrayBuffer() { assert.fail("Must check size before loading"); } }];
    oversized.dispatchEvent(new Event("change"));
    await assert.rejects(excessive, /No bounded PNG/);
    const cancelled = select(encode(""));
    env.elements.at(-1).dispatchEvent(new Event("cancel"));
    await assert.rejects(cancelled, /No bounded PNG/);
    const stopped = select(encode(""));
    const late = env.elements.at(-1);
    let resolveBytes;
    late.files = [{ size: 1, arrayBuffer() { return new Promise(resolve => { resolveBytes = resolve; }); } }];
    late.dispatchEvent(new Event("change"));
    client.dispose();
    resolveBytes(new Uint8Array([54]).buffer);
    await assert.rejects(stopped, /No bounded PNG/);
    assert.equal(late.removed, true);
    assert.throws(() => select(encode("")), /expired/);
});

test("sprite download verifies PNG, isolates click/resource lifetime, and releases on disposal", async () => {
    const env = browserHarness();
    const client = mount("sprite-editor", env);
    const download = client.functions.get("radish.demo.sprite.download");
    const select = client.functions.get("radish.demo.sprite.open");
    const bytes = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10, 7]);
    assert.throws(() => download(new Uint8Array(8)), /Expected PNG/);
    assert.equal(download(bytes).length, 0);
    const anchor = env.elements.at(-1);
    assert.equal(anchor.download, "radish-sprite.png");
    assert.equal(anchor.clicked, true);
    assert.equal(anchor.removed, true);
    assert.deepEqual([...new Uint8Array(await env.blobs.get(anchor.href).arrayBuffer())], [...bytes]);
    const selecting = select(encode(""));
    assert.equal(env.elements.at(-1).opened, true);
    client.dispose();
    await assert.rejects(selecting);
    assert.deepEqual(env.revoked, [anchor.href]);
    assert.equal(env.blobs.size + env.timers.size, 0);
});
