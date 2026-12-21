import assert from "node:assert/strict";
import { test } from "node:test";
import { createRichClipboard } from "../../packages/radish/browser/rich-clipboard.mjs";

const gesture = { isTrusted: true };
class Item {
  constructor(data) {
    this.data = data;
    this.types = Object.keys(data);
  }
  async getType(type) { return this.data[type]; }
}

test("round-trips bounded plain and inert HTML in a single item", async () => {
  let items;
  const navigator = {
    userActivation: { isActive: true },
    clipboard: {
      read: async () => items,
      write: async value => { items = value; },
    },
  };
  const host = createRichClipboard({ navigator, ClipboardItem: Item });
  await host.write(gesture, { plain: "héllo", html: "<b>héllo</b><img src=x onerror=alert(1)>" });
  assert.equal(items.length, 1);
  assert.deepEqual(await host.read(gesture), {
    plain: "héllo",
    html: "<b>héllo</b>&lt;img src=x onerror=alert(1)&gt;",
  });
  await host.write(gesture, { plain: "plain only" });
  assert.deepEqual(await host.read(gesture), { plain: "plain only", html: null });
});

test("rejects missing activation, oversized data, or unsupported APIs without fallback", async () => {
  let writes = 0;
  let reads = 0;
  let blobReads = 0;
  const navigator = {
    userActivation: { isActive: false },
    clipboard: {
      read: async () => {
        reads++;
        return [new Item({ "text/plain": { size: 262145, text: async () => { blobReads++; } } })];
      },
      write: async () => { writes++; },
      writeText: async () => { assert.fail("fallback write"); },
    },
  };
  const host = createRichClipboard({ navigator, ClipboardItem: Item });
  await assert.rejects(host.read(gesture), { name: "NotAllowedError" });
  navigator.userActivation.isActive = true;
  await assert.rejects(host.write({ isTrusted: false }, { plain: "x" }), { name: "NotAllowedError" });
  await assert.rejects(host.write(gesture, { plain: "é".repeat(131073) }), RangeError);
  await assert.rejects(host.read(gesture), RangeError);
  assert.equal(writes, 0);
  assert.equal(reads, 1);
  assert.equal(blobReads, 0);
  const unsupported = createRichClipboard({ navigator: { userActivation: { isActive: true } } });
  await assert.rejects(unsupported.write(gesture, { plain: "x" }), { name: "NotSupportedError" });
});
