// Explicit opt-in Clipboard API adapter. The returned HTML is inert formatting;
// don't feed it into a template language, script, or an HTML attribute.
const PLAIN = "text/plain";
const HTML = "text/html";
const MAX = 256 * 1024;
const MAX_ITEMS = 16;
const encoder = new TextEncoder();
const format = /<\/?(?:p|br|b|strong|i|em|u|s|pre|code|ul|ol|li|blockquote)>/gi;

function bounded(text) {
  // Avoid allocating an encoded copy of an already oversized input.
  if (typeof text !== "string") throw new TypeError("expected clipboard text");
  if (text.length > MAX || encoder.encode(text).length > MAX) {
    throw new RangeError("clipboard representation exceeds 256 KiB");
  }
  return text;
}

function escapeText(text) {
  return text.replace(/&(?!(?:amp|lt|gt|quot|apos|#39);)|[<>]/g, c =>
    c === "&" ? "&amp;" : c === "<" ? "&lt;" : "&gt;");
}

function inertHtml(text) {
  bounded(text);
  let result = "";
  let start = 0;
  for (const token of text.matchAll(format)) {
    result += escapeText(text.slice(start, token.index)) + token[0].toLowerCase();
    start = token.index + token[0].length;
  }
  return bounded(result + escapeText(text.slice(start)));
}

function requireGesture(event, navigator) {
  if (event?.isTrusted !== true || navigator?.userActivation?.isActive !== true) {
    throw new DOMException("Clipboard access requires an active trusted gesture", "NotAllowedError");
  }
}

async function representation(item, type) {
  const blob = await item.getType(type);
  if (!Number.isSafeInteger(blob.size) || blob.size < 0 || blob.size > MAX) {
    throw new RangeError("clipboard representation exceeds 256 KiB");
  }
  const text = bounded(await blob.text());
  return type === HTML ? inertHtml(text) : text;
}

/**
 * Construct without requesting access. Call read/write directly from a trusted
 * click or key event. Reject absent, denied and oversized operations; never
 * fall back to readText/writeText or write anything implicitly.
 */
export function createRichClipboard({
  navigator = globalThis.navigator,
  ClipboardItem = globalThis.ClipboardItem,
} = {}) {
  const clipboard = navigator?.clipboard;
  return Object.freeze({
    async read(event) {
      requireGesture(event, navigator);
      if (typeof clipboard?.read !== "function") {
        throw new DOMException("Rich clipboard read is unavailable", "NotSupportedError");
      }
      const items = await clipboard.read();
      if (items.length > MAX_ITEMS) throw new RangeError("too many clipboard items");
      for (const item of items) {
        if (!item.types.includes(PLAIN)) continue;
        const plain = await representation(item, PLAIN);
        const html = item.types.includes(HTML) ? await representation(item, HTML) : null;
        return Object.freeze({ plain, html });
      }
      throw new DOMException("No plain text representation was available", "NotSupportedError");
    },
    async write(event, { plain, html = null }) {
      requireGesture(event, navigator);
      if (typeof clipboard?.write !== "function" || typeof ClipboardItem !== "function" ||
          (html !== null && typeof ClipboardItem.supports === "function" && !ClipboardItem.supports(HTML))) {
        throw new DOMException("Requested rich clipboard write is unavailable", "NotSupportedError");
      }
      const data = { [PLAIN]: new Blob([bounded(plain)], { type: PLAIN }) };
      if (html !== null) data[HTML] = new Blob([inertHtml(html)], { type: HTML });
      await clipboard.write([new ClipboardItem(data)]);
    },
  });
}
