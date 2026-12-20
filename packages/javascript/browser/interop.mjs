// Browser-side adapters for explicitly registered Carrot callbacks. No Node/Bun
// dependencies, ambient object lookup, or implicit permission to use browser APIs.

export const MAX_BROWSER_BYTES = 1 << 20;
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", {fatal: true, ignoreBOM: true});

export function encodeBrowserText(text) {
    if (typeof text !== "string") throw new TypeError("Expected a browser callback string");
    if (text.length > MAX_BROWSER_BYTES) throw new RangeError("Browser callback text exceeds 1 MiB");
    const bytes = encoder.encode(text);
    if (bytes.length > MAX_BROWSER_BYTES) throw new RangeError("Browser callback text exceeds 1 MiB");
    return bytes;
}

export function decodeBrowserText(bytes) {
    if (!(bytes instanceof Uint8Array)) throw new TypeError("Expected browser callback bytes");
    if (bytes.length > MAX_BROWSER_BYTES) throw new RangeError("Browser callback bytes exceed 1 MiB");
    return decoder.decode(bytes);
}

/** Convert between UTF-8 bytes and a string callback. Preserve synchronous replies. */
export function textFunction(handler) {
    if (typeof handler !== "function") throw new TypeError("Expected a browser callback");
    return (bytes, objects) => {
        const result = handler(decodeBrowserText(bytes), objects);
        return result != null && typeof result.then === "function"
            ? Promise.resolve(result).then(encodeBrowserText)
            : encodeBrowserText(result);
    };
}

/** Adapt one bounded JSON value in each direction without registering any capabilities. */
export function jsonFunction(handler) {
    if (typeof handler !== "function") throw new TypeError("Expected a browser callback");
    return textFunction((input, objects) => {
        const result = handler(JSON.parse(input), objects);
        return result != null && typeof result.then === "function"
            ? Promise.resolve(result).then(value => JSON.stringify(value))
            : JSON.stringify(result);
    });
}

/** Merge explicit registries. A caller cannot silently replace a built-in capability. */
export function browserFunctions(...sources) {
    const functions = new Map();
    for (const source of sources) {
        if (source == null) continue;
        for (const [name, handler] of source instanceof Map ? source : Object.entries(source)) {
            if (typeof name !== "string" || !name || typeof handler !== "function") {
                throw new TypeError("Browser capabilities require nonempty names and functions");
            }
            if (functions.has(name)) throw new TypeError(`Duplicate browser capability: ${name}`);
            functions.set(name, handler);
        }
    }
    return functions;
}
