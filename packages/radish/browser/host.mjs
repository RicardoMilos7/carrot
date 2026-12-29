import {browserFunctions, decodeBrowserText, encodeBrowserText} from "../../javascript/browser/interop.mjs";
import {createAnnouncements} from "./announcements.mjs";
import {createAccessibility} from "./accessibility.mjs";
import {createInput} from "./input.mjs";

const mounted = new WeakSet();
const empty = new Uint8Array();
const maxPixels = 8 * 1024 * 1024;
const maxAxis = 8192;

function painter(canvas) {
    let context, image, received = 0, staged = false;
    function receive(bytes) {
        if (bytes.length < 16) throw new RangeError("Truncated Radish RGBA packet");
        const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
        const width = view.getUint32(0, true), height = view.getUint32(4, true);
        const start = view.getUint32(8, true), rows = view.getUint32(12, true);
        if (!width || !height || width > maxAxis || height > maxAxis || width * height > maxPixels
            || !rows || start >= height || rows > height - start || bytes.length !== 16 + width * rows * 4) {
            throw new RangeError("Invalid Radish RGBA packet bounds");
        }
        if (start === 0) {
            received = 0;
            staged = true;
            context ??= canvas.getContext("2d", {alpha: true});
            if (!context) throw new Error("Radish could not acquire a Canvas 2D context");
            if (canvas.width !== width) canvas.width = width;
            if (canvas.height !== height) canvas.height = height;
            if (!image || image.width !== width || image.height !== height) image = context.createImageData(width, height);
        }
        if (!staged || !image || image.width !== width || image.height !== height || start !== received) {
            throw new RangeError("Radish RGBA rows arrived out of order");
        }
        image.data.set(bytes.subarray(16), start * width * 4);
        received += rows;
        return empty;
    }
    function present() {
        if (!staged || !image || received !== image.height) throw new Error("Radish Canvas 2D frame is incomplete");
        context.putImageData(image, 0, 0);
        staged = false;
        received = 0;
    }
    return {receive, present, close() { context = image = null; }};
}

function sizeFor(canvas, win) {
    const rect = canvas.getBoundingClientRect();
    const width = Math.max(0, rect.width);
    const height = Math.max(0, rect.height);
    if (!width || !height) return {width, height, scale: 1};
    if (width > maxAxis || height > maxAxis) throw new RangeError("Radish canvas CSS dimensions must not exceed 8192px");
    const scale = Math.min(Math.max(0.1, win.devicePixelRatio || 1), 8, maxAxis / width, maxAxis / height,
        Math.sqrt(maxPixels / (Math.ceil(width) * Math.ceil(height))));
    return {width, height, scale};
}

const changed = (a, b) => !a || a.width !== b.width || a.height !== b.height || a.scale !== b.scale;
const sameCanvasWidth = (a, b) => Math.abs(a - b) < 0.75;

/**
 * Mount a compiled Radish app. Style the supplied, unused canvas in CSS;
 * its layout size sets Radish's logical viewport. Renderer "auto" tries
 * WebGPU and falls back to Canvas 2D on unavailable adapters or device loss.
 */
export async function mountRadish({
    canvas, module, source, renderer, gpu = undefined, functions, signal,
    label = canvas?.getAttribute("aria-label") || "Radish application",
    args = [], onFrame, onCanvasChanged, onRendererChanged, onError,
} = {}) {
    const document = canvas?.ownerDocument;
    const win = document?.defaultView;
    if (!win || !(canvas instanceof win.HTMLCanvasElement) || !canvas.isConnected) {
        throw new TypeError("Radish needs a connected HTMLCanvasElement");
    }
    if (renderer !== undefined && !["auto", "canvas2d"].includes(renderer)) throw new TypeError("Invalid Radish renderer mode");
    if (mounted.has(canvas)) throw new Error("This Radish canvas is already mounted");
    signal?.throwIfAborted();

    const original = {
        tabIndex: canvas.getAttribute("tabindex"), label: canvas.getAttribute("aria-label"),
        backend: canvas.getAttribute("data-radish-renderer"),
        width: canvas.getAttribute("width"), height: canvas.getAttribute("height"),
        widthStyle: canvas.style.width, heightStyle: canvas.style.height, touchAction: canvas.style.touchAction,
        cursor: canvas.style.cursor,
    };
    let webgpu = renderer !== "canvas2d" && Boolean(gpu === undefined ? win.navigator?.gpu : gpu);
    // Browsers allow a single context type per canvas. Keep two independent
    // canvases, but attach exactly one. The caller's canvas is the CPU target.
    const gpuCanvas = webgpu ? canvas.cloneNode(false) : null;
    const cpu = painter(canvas);
    let active = canvas;
    let backend = null;
    let app, observer, raf, previous, lastSize, eventText = "", size, frames = 0;
    let stopped = false, started = false, inGuest = false;
    let nextTimer, parked = false, hinted = false, lossNotifies = false, detached;
    const intrinsic = new Map();
    const life = new win.AbortController();
    const access = createAccessibility(document, dispatch, label);
    const announcements = createAnnouncements(document, win);
    const input = createInput(document, dispatch, access, label);

    const mount = {
        get canvas() { return active; },
        get renderer() { return backend; },
        get frameCount() { return frames; },
        get closed() { return stopped; },
        dispose,
    };
    function report(error) {
        dispose();
        if (typeof onError === "function") onError(error);
        else win.console.error(error);
    }

    function call(name, ...values) {
        if (inGuest) throw new Error("Reentrant Radish event");
        inGuest = true;
        try { return app.callExport(name, ...values); } finally { inGuest = false; }
    }

    function expect(result, operation) {
        if (result !== 0) throw new Error(`Radish browser ${operation} failed (status ${result})`);
    }

    function clearTimer() {
        if (nextTimer !== undefined) win.clearTimeout(nextTimer);
        nextTimer = undefined;
    }
    function schedule() {
        clearTimer();
        if (parked) { previous = undefined; parked = false; }
        if (raf === undefined && !stopped && document.visibilityState !== "hidden") {
            raf = win.requestAnimationFrame(frame);
        }
    }

    function planFrame(status) {
        if (!hinted || status === 3) { schedule(); return; }
        let delay = call("radish_web_next_frame_ms");
        if (!Number.isInteger(delay) || delay < -1) throw new Error("Invalid Radish wake deadline");
        // Older generated GPU loaders have no device.lost notification.
        if (backend === "webgpu" && !lossNotifies) delay = delay < 0 ? 250 : Math.min(delay, 250);
        if (raf !== undefined) return; // A synchronous external callback asked for another frame.
        if (delay < 0) { parked = true; return; }
        if (delay < 17) { schedule(); return; }
        nextTimer = win.setTimeout(() => { nextTimer = undefined; schedule(); }, delay);
    }

    function dispatch(kind, x = 0, y = 0, a = 0, b = 0, payload = "") {
        if (stopped || !started || inGuest) return false;
        try {
            // Apply old elapsed time before new input can install a timer. An
            // indefinitely parked app has no clocks to advance.
            if (nextTimer !== undefined && document.visibilityState !== "hidden") {
                clearTimer();
                frame(win.performance.now());
                if (stopped) return false;
            }
            eventText = payload;
            const result = call("radish_web_event", kind, x, y, a, b);
            if (kind !== 4 || result !== 1) expect(result, "event");
            schedule();
            return result === 1;
        } catch (error) {
            report(error);
            return false;
        } finally { eventText = ""; }
    }

    function inheritLayout(from, to) {
        to.style.cssText = from.style.cssText;
        for (const name of ["class", "id", "tabindex", "aria-label", "dir", "title"]) {
            const value = from.getAttribute(name);
            if (value === null) to.removeAttribute(name);
            else to.setAttribute(name, value);
        }
    }

    function receiveCursor(bytes) {
        // CSS ignores an unknown value. An empty one restores the page's cursor.
        active.style.cursor = decodeBrowserText(bytes) || original.cursor;
        return empty;
    }

    function activate(next) {
        if (next === active) return;
        const old = active;
        const focus = document.activeElement === old;
        observer?.unobserve(old);
        inheritLayout(old, next);
        old.replaceWith(next);
        active = next;
        input.attach(active);
        observer?.observe(active);
        if (focus) active.focus({preventScroll: true});
        onCanvasChanged?.(active);
    }

    function preserveIntrinsic(before) {
        // If a canvas gets its CSS size only from its backing attributes, a
        // HiDPI allocation would otherwise resize the layout every frame.
        const after = active.getBoundingClientRect();
        for (const [axis, field] of [["width", "widthStyle"], ["height", "heightStyle"]]) {
            if (original[field] || active.style[axis] || !before[axis] || sameCanvasWidth(before[axis], after[axis])) continue;
            canvas.style[axis] = `${before[axis]}px`;
            intrinsic.set(axis, canvas.style[axis]);
            if (gpuCanvas) gpuCanvas.style[axis] = canvas.style[axis];
        }
    }

    function frame(at) {
        raf = undefined;
        if (stopped) return;
        if (!active.isConnected) { dispose(); return; }
        try {
            size = sizeFor(active, win);
            if (changed(size, lastSize)) {
                if (size.width && size.height) expect(call("radish_web_resize", size.width, size.height, size.scale), "resize");
                lastSize = size;
            }
            const delta = Number.isFinite(previous) ? Math.min(3_600_000, Math.max(0, at - previous)) : 0;
            previous = at;
            if (!size.width || !size.height) return; // ResizeObserver restarts zero-size mounts.
            const status = call("radish_web_frame", delta);
            if (status === -1) { dispose(); return; }
            if (status < 0 || status > 3) throw new Error(`Radish browser frame failed (status ${status})`);
            if (status === 1 || status === 2) {
                if (status === 1) cpu.present();
                else if (!gpuCanvas) throw new Error("Radish reported GPU drawing with no GPU canvas");
                activate(status === 2 ? gpuCanvas : canvas);
                if (stopped) return;
                preserveIntrinsic(size);
                const next = status === 2 ? "webgpu" : "canvas2d";
                if (backend !== next) {
                    backend = next;
                    active.dataset.radishRenderer = next;
                    onRendererChanged?.(next);
                    if (stopped) return;
                }
                frames += 1;
                onFrame?.({canvas: active, renderer: backend, frame: frames, ...size, delta});
            }
            if (access.apply()) input.synchronize(active);
            announcements.publish();
            planFrame(status);
        } catch (error) { report(error); }
    }

    function dispose() {
        if (stopped) return;
        stopped = true;
        if (raf !== undefined) win.cancelAnimationFrame(raf);
        clearTimer();
        detached?.disconnect();
        observer?.disconnect();
        life.abort();
        input.close();
        access.clear();
        announcements.clear();
        try { if (started && !inGuest) call("radish_web_stop"); }
        catch { /* A stopped or trapped guest still needs host cleanup. */ }
        finally {
            try { app?.dispose(); } catch { /* Continue restoring the DOM after loader failure. */ }
            cpu.close();
            if (active !== canvas && active.isConnected) {
                inheritLayout(active, canvas);
                active.replaceWith(canvas);
            }
            active = canvas;
            for (const [key, value] of [["tabindex", original.tabIndex], ["aria-label", original.label],
                ["data-radish-renderer", original.backend], ["width", original.width], ["height", original.height]]) {
                if (value === null) canvas.removeAttribute(key);
                else canvas.setAttribute(key, value);
            }
            for (const [axis, field] of [["width", "widthStyle"], ["height", "heightStyle"]]) {
                if (intrinsic.get(axis) === canvas.style[axis]) canvas.style[axis] = original[field];
            }
            canvas.style.touchAction = original.touchAction;
            canvas.style.cursor = original.cursor;
            gpuCanvas?.remove();
            mounted.delete(canvas);
            if (gpuCanvas) mounted.delete(gpuCanvas);
        }
    }

    mounted.add(canvas);
    if (gpuCanvas) mounted.add(gpuCanvas);
    try {
        signal?.addEventListener("abort", dispose, {once: true, signal: life.signal});
        const callbacks = browserFunctions({
            "radish.present_rgba": cpu.receive,
            "radish.read_event_text": () => encodeBrowserText(eventText),
            "radish.present_accessibility": access.receive,
            "radish.announce": announcements.receive,
            "radish.cursor": receiveCursor,
        }, functions);
        const loader = typeof module === "string" || module instanceof URL
            ? await import(new URL(module, document.baseURI)) : module;
        signal?.throwIfAborted();
        if (typeof loader?.instantiate !== "function") throw new TypeError("Expected a generated Carrot browser loader");
        app = await loader.instantiate(source, {
            functions: callbacks,
            webgpu: webgpu ? {gpu: gpu === undefined ? win.navigator.gpu : gpu, canvases: {radish: gpuCanvas},
                onDeviceLossWatch() { lossNotifies = true; },
                onDeviceLost() { if (hinted) dispatch(20); else schedule(); },
            } : false,
        });
        if (stopped) {
            app.dispose();
            signal?.throwIfAborted();
            throw new Error("Radish mount was interrupted");
        }
        if (!canvas.isConnected) throw new Error("Radish canvas was removed while loading");
        expect(app.run(args), "initialization");
        if (app.hasExport?.("radish_web_config")) {
            const config = call("radish_web_config");
            const width = (config >>> 1) & 0x3fff;
            const height = (config >>> 15) & 0x3fff;
            if (!Number.isInteger(config) || config < 0 || config > 0x1fffffff
                || width > maxAxis || height > maxAxis) {
                throw new RangeError("Invalid Radish app browser configuration");
            }
            if (renderer === undefined && (config & 1)) webgpu = false;
            // Leave caller-provided inline or stylesheet dimensions in control. A canvas
            // with intrinsic sizing follows its width/height attribute; probe before start
            // while its backing store is unused, and restore the exact attribute.
            const defaults = {width, height};
            const before = canvas.getBoundingClientRect();
            const apply = [];
            for (const axis of ["width", "height"]) {
                if (!defaults[axis] || canvas.style[axis]) continue;
                const previousAttribute = canvas.getAttribute(axis);
                canvas[axis] = canvas[axis] === 1 ? 2 : 1;
                const followsIntrinsic = !sameCanvasWidth(before[axis], canvas.getBoundingClientRect()[axis]);
                if (previousAttribute === null) canvas.removeAttribute(axis);
                else canvas.setAttribute(axis, previousAttribute);
                if (followsIntrinsic) apply.push(axis);
            }
            for (const axis of apply) {
                canvas.style[axis] = `${defaults[axis]}px`;
                intrinsic.set(axis, canvas.style[axis]);
            }
        }
        for (const target of [canvas, gpuCanvas]) {
            if (!target) continue;
            if (!target.hasAttribute("tabindex")) target.tabIndex = 0;
            if (!target.hasAttribute("aria-label")) target.setAttribute("aria-label", label);
            if (!target.style.touchAction) target.style.touchAction = "none";
        }
        canvas.after(input.editor, access.element, announcements.element);
        input.attach(canvas);
        const motion = win.matchMedia?.("(prefers-reduced-motion: reduce)");
        const flags = (webgpu ? 0 : 1) | (motion?.matches ? 2 : 0);
        size = sizeFor(canvas, win);
        expect(call("radish_web_start", Math.max(1, size.width), Math.max(1, size.height), size.scale, flags), "mount");
        lastSize = size;
        hinted = Boolean(app.hasExport?.("radish_web_next_frame_ms"));
        started = true;
        const ownedSignal = life.signal;
        if (win.ResizeObserver) {
            observer = new win.ResizeObserver(() => schedule());
            observer.observe(active);
        }
        win.addEventListener("resize", schedule, {signal: ownedSignal});
        if (hinted) {
            // Moving to a different display can change DPR without changing CSS size.
            const watchScale = () => win.matchMedia?.(`(resolution: ${win.devicePixelRatio || 1}dppx)`)
                ?.addEventListener("change", () => { watchScale(); schedule(); }, {once: true, signal: ownedSignal});
            watchScale();
            if (win.MutationObserver) {
                detached = new win.MutationObserver(() => { if (!active.isConnected) dispose(); });
                detached.observe(document, {subtree: true, childList: true});
            }
        }
        document.addEventListener("visibilitychange", () => {
            clearTimer();
            previous = undefined;
            if (document.hidden) announcements.reset();
            dispatch(18, 0, 0, document.visibilityState === "hidden" ? 0 : 1);
            if (document.visibilityState === "hidden" && raf !== undefined) {
                win.cancelAnimationFrame(raf);
                raf = undefined;
            } else schedule();
        }, {signal: ownedSignal});
        schedule();
        return Object.freeze(mount);
    } catch (error) {
        dispose();
        throw error;
    }
}
