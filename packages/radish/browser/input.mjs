const modBits = e => (e.shiftKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.altKey ? 4 : 0) | (e.metaKey ? 8 : 0);
const asDelta = n => Number.isFinite(n) ? Math.min(2147483647, Math.max(-2147483648, Math.round(n * 1000))) : 0;
const navKeys = new Set(["Tab", "Enter", "Escape", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
    "Home", "End", "PageUp", "PageDown", "Backspace", "Delete", " "]);

export function createInput(document, send, access, label) {
    const win = document.defaultView;
    const controller = new win.AbortController();
    const editor = document.createElement("textarea");
    editor.dataset.radishIme = "";
    editor.setAttribute("aria-label", label);
    editor.setAttribute("autocomplete", "off");
    editor.setAttribute("autocapitalize", "off");
    editor.setAttribute("spellcheck", "false");
    editor.tabIndex = -1;
    editor.style.cssText = "position:fixed;left:0;top:0;width:1px;height:1px;padding:0;border:0;font-size:16px;opacity:0;pointer-events:none;resize:none";
    editor.hidden = true;
    let canvas, surfaceController, pointer;
    let menuSent = false;
    let editing = false;
    let composing = false;
    let compositionCommit = null;
    let pasteCommit = null;
    let keyboardEdit = null;
    let closed = false;

    const includes = value => Boolean(value && (value === canvas || value === editor || access.element.contains(value)));
    function focus(target) {
        if (document.activeElement !== target) target?.focus({preventScroll: true});
    }
    function clear() { editor.value = ""; }
    function text(value) { if (typeof value === "string" && value !== "") send(7, 0, 0, 0, 0, value); }

    function key(event, kind) {
        if (event.isComposing || composing || event.key === "Process" || event.key === "Unidentified") return;
        const key = typeof event.key === "string" ? event.key : "";
        if (!key) return;
        const mods = modBits(event);
        let releaseTab = false;
        if (key === "Tab" && kind === 5 && mods < 2) {
            const nodes = access.focusable;
            const id = access.focused?.id;
            releaseTab = Boolean(nodes.length && id === (event.shiftKey ? nodes[0].id : nodes.at(-1).id));
            if (releaseTab && event.shiftKey && event.target === editor) {
                const tabIndex = canvas.tabIndex;
                canvas.tabIndex = -1;
                win.setTimeout(() => { if (!closed && canvas.tabIndex === -1) canvas.tabIndex = tabIndex; }, 0);
            }
        }
        if (!releaseTab) send(kind, 0, 0, mods, event.repeat ? 1 : 0, key);
        if (kind === 5 && !releaseTab
            && ((mods < 2 && navKeys.has(key) && (key !== " " || !editing))
                || (editing && (key === "Enter" || key === "Backspace" || key === "Delete")))) {
            event.preventDefault();
        }
        if (kind === 5 && editing && ["Backspace", "Delete", "Enter"].includes(key)) {
            keyboardEdit = key;
            win.setTimeout(() => { if (keyboardEdit === key) keyboardEdit = null; }, 0);
        }
    }

    function beforeinput(event) {
        if (!editing) return;
        const type = event.inputType;
        const data = event.data;
        if (type === "insertCompositionText" || type === "deleteCompositionText" || event.isComposing || composing) return;
        if (event.cancelable) event.preventDefault();
        if (type === "insertFromComposition" || (data === compositionCommit && type === "insertText")) {
            if (compositionCommit !== null && data === compositionCommit) return;
        }
        if (["insertText", "insertReplacementText", "insertFromPaste", "insertFromDrop", "insertFromComposition"].includes(type)) {
            const value = data ?? event.dataTransfer?.getData("text/plain");
            if (type !== "insertFromPaste" || pasteCommit === null || pasteCommit !== value) text(value);
        } else {
            const edit = {insertLineBreak: "Enter", insertParagraph: "Enter", deleteContentBackward: "Backspace",
                deleteWordBackward: "Backspace", deleteContentForward: "Delete", deleteWordForward: "Delete"}[type];
            if (edit && keyboardEdit !== edit) send(5, 0, 0, type.startsWith("deleteWord") ? 2 : 0, 0, edit);
        }
        clear();
    }

    const on = (target, type, fn, options = {}) => target.addEventListener(type, fn, {signal: controller.signal, ...options});
    on(editor, "keydown", e => key(e, 5));
    on(editor, "keyup", e => key(e, 6));
    on(editor, "beforeinput", beforeinput);
    on(editor, "input", () => { if (!composing) clear(); });
    on(editor, "compositionstart", () => { composing = true; compositionCommit = null; });
    on(editor, "compositionupdate", e => send(8, 0, 0, 0, 0, e.data ?? ""));
    on(editor, "compositionend", e => {
        composing = false;
        send(8, 0, 0, 0, 0, "");
        const data = e.data;
        compositionCommit = data ?? null;
        text(data);
        clear();
        win.setTimeout(() => { if (compositionCommit === data) compositionCommit = null; }, 0);
    });
    on(editor, "paste", e => {
        if (!editing || !e.clipboardData) return;
        e.preventDefault();
        const value = e.clipboardData.getData("text/plain");
        pasteCommit = value;
        text(value);
        clear();
        win.setTimeout(() => { if (pasteCommit === value) pasteCommit = null; }, 0);
    });
    on(document, "focusout", e => {
        if (!includes(e.target) || includes(e.relatedTarget)) return;
        win.queueMicrotask(() => { if (!closed && !includes(document.activeElement)) send(9); });
    });
    on(win, "blur", () => send(9));

    // The native numbering: 1 primary, 2 middle, 3 secondary, 4 back, 5 forward.
    const hostButton = event => event.button + 1;

    function geometry(event) {
        const rect = canvas.getBoundingClientRect();
        return [event.clientX - rect.left, event.clientY - rect.top];
    }

    function attach(next) {
        surfaceController?.abort();
        surfaceController = new win.AbortController();
        canvas = next;
        pointer = undefined;
        const canvasOn = (type, fn, options = {}) =>
            canvas.addEventListener(type, fn, {signal: surfaceController.signal, ...options});
        canvasOn("keydown", e => key(e, 5));
        canvasOn("keyup", e => key(e, 6));
        for (const [type, kind] of [["pointerenter", 10], ["pointerleave", 11], ["dblclick", 13], ["contextmenu", 14]]) {
            canvasOn(type, e => {
                if (kind === 13 && e.shiftKey) return;
                if (kind === 14) {
                    e.preventDefault();
                    // The press already carried its modifiers.
                    if (menuSent) { menuSent = false; return; }
                }
                send(kind, ...geometry(e));
            });
        }
        canvasOn("pointermove", e => {
            if (pointer !== undefined && pointer !== e.pointerId) return;
            send(pointer === e.pointerId && pointer !== undefined ? 12 : 1, ...geometry(e));
        });
        // Keep the browser's middle-button scrolling out of an app's gesture.
        // Mouse events, because a second button of one mouse has no pointerdown.
        canvasOn("mousedown", e => {
            menuSent = false;
            if (!e.button) return;
            if (e.button === 1) e.preventDefault();
            const bits = modBits(e);
            // An unmodified secondary press is the contextmenu event.
            if (e.button === 2 && !bits) return;
            menuSent = e.button === 2;
            send(26, ...geometry(e), bits, hostButton(e));
        });
        canvasOn("mouseup", e => { if (e.button) send(27, ...geometry(e), modBits(e), hostButton(e)); });
        canvasOn("pointerdown", e => {
            if ((e.button ?? 0) !== 0 || (pointer !== undefined && pointer !== e.pointerId)) return;
            pointer = e.pointerId;
            try { canvas.setPointerCapture(e.pointerId); } catch { /* Synthetic and inactive pointers cannot be captured. */ }
            const [x, y] = geometry(e);
            focus(canvas);
            send(2, x, y, modBits(e));
            // Mobile virtual keyboards require a trusted user gesture. Use the
            // last semantic geometry to move the IME target synchronously.
            if (access.focusable.some(n => n.canEdit && x >= n.x && y >= n.y && x < n.x + n.width && y < n.y + n.height)) {
                editor.hidden = false;
                editing = true;
                focus(editor);
            }
        });
        canvasOn("pointerup", e => {
            if (pointer !== undefined && pointer !== e.pointerId) return;
            if ((e.button ?? 0) !== 0) return;
            pointer = undefined;
            send(3, ...geometry(e));
        });
        const cancel = e => {
            if (pointer === undefined || pointer !== e.pointerId) return;
            pointer = undefined;
            send(9);
        };
        canvasOn("pointercancel", cancel);
        canvasOn("lostpointercapture", cancel);
        canvasOn("wheel", e => {
            const scale = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? Math.max(1, canvas.getBoundingClientRect().height) : 1;
            const dx = asDelta(e.deltaX * scale);
            const dy = asDelta(e.deltaY * scale);
            if (!dx && !dy) return;
            if (send(4, ...geometry(e), dx, dy)) e.preventDefault();
        }, {passive: false});
    }

    function synchronize(current) {
        const hadFocus = includes(document.activeElement);
        editing = Boolean(access.editing);
        if (editing) {
            const node = access.focused;
            editor.hidden = false;
            editor.setAttribute("aria-label", node?.name || "Radish text input");
            const rect = current.getBoundingClientRect();
            const x = Number.isFinite(node?.x) ? node.x : 0;
            const y = Number.isFinite(node?.y) ? node.y : 0;
            editor.style.left = `${Math.max(0, Math.min(win.innerWidth - 1, rect.left + x))}px`;
            editor.style.top = `${Math.max(0, Math.min(win.innerHeight - 1, rect.top + y))}px`;
            if (hadFocus) focus(editor);
        } else {
            if (document.activeElement === editor) focus(current);
            if (composing) { composing = false; send(8, 0, 0, 0, 0, ""); }
            clear();
            editor.hidden = true;
        }
    }

    return {
        editor, attach, synchronize, includes,
        close() {
            if (closed) return;
            closed = true;
            controller.abort();
            surfaceController?.abort();
            editor.remove();
        },
    };
}
