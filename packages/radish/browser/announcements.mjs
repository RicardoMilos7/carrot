import {decodeBrowserText} from "../../javascript/browser/interop.mjs";

// A small per-mount queue. Application text is not part of the retained
// accessibility snapshot. Clear it after a brief presentation or on teardown.
export function createAnnouncements(document, win) {
    const element = document.createElement("div");
    element.style.cssText = "position:absolute;width:1px;height:1px;overflow:hidden;clip-path:inset(50%);white-space:nowrap";
    const nodes = {p: document.createElement("div"), u: document.createElement("div")};
    nodes.p.setAttribute("aria-live", "polite");
    nodes.u.setAttribute("aria-live", "assertive");
    for (const node of Object.values(nodes)) {
        node.setAttribute("aria-atomic", "true");
        element.append(node);
    }
    const empty = new Uint8Array();
    const staged = [];
    const queued = [];
    let timer;
    let closed = false;

    function receive(bytes) {
        if (closed || document.hidden || bytes.byteLength <= 1 || bytes.byteLength > 4097 || staged.length >= 32) return empty;
        const packet = decodeBrowserText(bytes);
        if (packet[0] === "p" || packet[0] === "u") staged.push(packet);
        return empty;
    }

    function reset() {
        if (timer !== undefined) win.clearTimeout(timer);
        timer = undefined;
        staged.length = queued.length = 0;
        nodes.p.textContent = nodes.u.textContent = "";
    }

    function pump() {
        if (closed || document.hidden || !element.isConnected) { reset(); return; }
        if (timer !== undefined || !queued.length) return;
        // A separate event-loop turn after clearing allows repeating a message
        // without relying on HTML insertion or mutating the app's semantic tree.
        timer = win.setTimeout(() => {
            if (closed || document.hidden || !element.isConnected) { reset(); return; }
            const packet = queued.shift();
            nodes[packet[0]].textContent = packet.slice(1);
            timer = win.setTimeout(() => {
                nodes[packet[0]].textContent = "";
                timer = undefined;
                pump();
            }, 1200);
        }, 50);
    }

    return {
        element, receive,
        publish() {
            if (closed || document.hidden) { reset(); return; }
            for (const packet of staged) {
                if (queued.length >= 32) break;
                queued.push(packet);
            }
            staged.length = 0;
            pump();
        },
        clear() { closed = true; reset(); element.remove(); },
        reset,
    };
}
