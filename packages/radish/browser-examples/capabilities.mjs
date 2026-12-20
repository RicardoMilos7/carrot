/**
 * Capabilities for the specific gallery sample, never the entire browser.
 * `textFunction` is the official javascript package's typed host adapter.
 * Static assets are supplied by the embedder; the guest cannot choose URLs.
 */
export function createExampleCapabilities(id, { textFunction, assets, document = globalThis.document } = {}) {
    const functions = new Map();
    const win = document?.defaultView;
    const pending = new Set();
    let disposed = false;
    let picker = null;

    function requireEmpty(bytes) {
        if (bytes.length !== 0 || disposed) throw new TypeError("Unexpected or expired example request");
    }

    function grantText(name, action) {
        if (typeof textFunction !== "function") throw new TypeError("A javascript package text adapter is required");
        functions.set(name, textFunction(value => {
            if (disposed || value.length > 32768) throw new RangeError("Example message is too long or expired");
            return action(value);
        }));
    }

    if (id === "asset-studio") {
        for (const [name, bytes] of [["orchard", assets?.orchard], ["pulse", assets?.pulse]]) {
            if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0 || bytes.byteLength > 1_048_576) {
                throw new TypeError(`Missing Radish demo asset: ${name}`);
            }
            const contents = bytes.slice();
            functions.set(`radish.demo.asset.${name}`, request => {
                requireEmpty(request);
                return contents;
            });
        }
    }

    if (id === "persisted-tasks" || id === "local-draft") {
        const key = `carrot.radish.demo.v1.${document.location.pathname}:${id}`;
        grantText("radish.demo.store.read", value => {
            if (value !== "") throw new TypeError("Read does not take a key");
            const saved = win.localStorage.getItem(key) ?? "";
            return saved.length <= 32768 ? saved : "";
        });
        grantText("radish.demo.store.write", value => {
            win.localStorage.setItem(key, value);
            return "";
        });
    }

    if (id === "clipboard-notes") {
        grantText("radish.demo.clipboard.write", async value => {
            if (!win?.navigator?.clipboard?.writeText) throw new Error("Clipboard is unavailable on this page");
            await win.navigator.clipboard.writeText(value);
            return "";
        });
    }

    if (id === "sprite-editor") {
        functions.set("radish.demo.sprite.open", request => {
            requireEmpty(request);
            if (picker !== null) throw new Error("A file picker is already open");
            return new Promise((resolve, reject) => {
                const input = document.createElement("input");
                input.type = "file";
                input.accept = "image/png,.png";
                input.hidden = true;
                let finished = false;
                const cleanup = () => {
                    finished = true;
                    picker = null;
                    input.remove();
                };
                const cancel = () => {
                    if (finished) return;
                    cleanup();
                    reject(new Error("No bounded PNG was selected"));
                };
                picker = cancel;
                input.addEventListener("cancel", cancel, { once: true });
                input.addEventListener("change", async () => {
                    const file = input.files?.[0];
                    if (!file || file.size > 1_048_576) return cancel();
                    try {
                        const bytes = new Uint8Array(await file.arrayBuffer());
                        if (!finished) {
                            cleanup();
                            resolve(bytes);
                        }
                    } catch { if (!finished) cancel(); }
                }, { once: true });
                try {
                    document.body.append(input);
                    if (typeof input.showPicker === "function") input.showPicker();
                    else input.click();
                } catch { cancel(); }
            });
        });
        functions.set("radish.demo.sprite.download", bytes => {
            if (disposed || bytes.length < 8 || bytes.length > 1_048_576) throw new RangeError("Invalid PNG size");
            const png = [137, 80, 78, 71, 13, 10, 26, 10];
            if (!png.every((byte, i) => byte === bytes[i])) throw new TypeError("Expected PNG bytes");
            const url = win.URL.createObjectURL(new win.Blob([bytes], { type: "image/png" }));
            const anchor = document.createElement("a");
            anchor.href = url;
            anchor.download = "radish-sprite.png";
            anchor.hidden = true;
            let timer;
            const release = () => {
                if (!pending.delete(release)) return;
                if (timer !== undefined) win.clearTimeout(timer);
                win.URL.revokeObjectURL(url);
            };
            pending.add(release);
            try {
                document.body.append(anchor);
                anchor.click();
                // Give the navigation task time to acquire the blob before reclaiming it.
                timer = win.setTimeout(release, 1000);
            } catch (reason) {
                release();
                throw reason;
            } finally {
                anchor.remove();
            }
            return new Uint8Array();
        });
    }

    return Object.freeze({
        functions,
        dispose() {
            if (disposed) return;
            disposed = true;
            picker?.();
            for (const close of pending) close();
        },
    });
}
