import assert from "node:assert/strict";
import test from "node:test";
import {createAnnouncements} from "../../packages/radish/browser/announcements.mjs";

function mount() {
    const document = {
        hidden: false,
        createElement() {
            return {
                children: [], attrs: {}, textContent: "", style: {}, isConnected: true,
                append(node) { this.children.push(node); },
                setAttribute(key, value) { this.attrs[key] = value; },
                remove() { this.isConnected = false; },
            };
        },
    };
    const pending = new Map();
    let next = 0;
    const win = {
        setTimeout(callback) { pending.set(++next, callback); return next; },
        clearTimeout(id) { pending.delete(id); },
    };
    const host = createAnnouncements(document, win);
    return {
        host, document, queue: pending,
        text: () => host.element.children.map(node => node.textContent),
        step() {
            const [id, callback] = pending.entries().next().value;
            pending.delete(id);
            callback();
        },
        send(text) { host.receive(new TextEncoder().encode(text)); },
    };
}

test("publishes only committed text, in order, and clears both priorities", () => {
    const app = mount();
    app.send("pCart <strong>saved</strong> 🥕");
    app.send("uNetwork offline");
    assert.deepEqual(app.text(), ["", ""]);
    assert.equal(app.queue.size, 0);
    app.host.publish();
    app.step();
    assert.deepEqual(app.text(), ["Cart <strong>saved</strong> 🥕", ""]);
    app.step();
    assert.deepEqual(app.text(), ["", ""]);
    app.step();
    assert.deepEqual(app.text(), ["", "Network offline"]);
    app.step();
    assert.deepEqual(app.text(), ["", ""]);
    assert.equal(app.queue.size, 0);
});

test("hidden and retired mounts discard their messages, without affecting peers", () => {
    const first = mount();
    const peer = mount();
    first.send("pUnpublished");
    first.host.publish();
    first.document.hidden = true;
    first.step();
    assert.deepEqual(first.text(), ["", ""]);
    first.document.hidden = false;
    first.send("pRetired");
    first.host.publish();
    first.host.clear();
    assert.equal(first.queue.size, 0);
    first.send("pStill retired");
    first.host.publish();
    assert.equal(first.queue.size, 0);
    peer.send("pPeer");
    peer.host.publish();
    peer.step();
    assert.deepEqual(peer.text(), ["Peer", ""]);
});

test("ignores malformed and oversized packets, bounding a transaction", () => {
    const app = mount();
    app.send("xmalformed");
    app.send("p");
    app.send("p" + "x".repeat(4097));
    for (let i = 0; i < 40; ++i) app.send("p" + i);
    app.host.publish();
    let delivered = 0;
    while (app.queue.size) {
        app.step();
        if (app.text()[0] !== "") ++delivered;
    }
    assert.equal(delivered, 32);
});
