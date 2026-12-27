import {instantiate} from "./gpu.mjs";

const assert = (condition, message) => { if (!condition) throw new Error(message); };

async function golden(name) {
    const response = await fetch("./" + name + ".rgba.hex");
    assert(response.ok, "cannot read " + name + " golden: " + response.status);
    const hex = (await response.text()).replace(/\s+/g, "");
    return parseImage(hex);
}

function parseImage(hex) {
    assert(/^[0-9a-f]{512}$/.test(hex ?? ""), "expected exactly 8 × 8 RGBA8 pixels");
    return Uint8Array.from(hex.match(/../g), value => Number.parseInt(value, 16));
}

function compare(name, actual, expected) {
    assert(actual.length === expected.length, name + " byte count mismatch");
    actual.forEach((value, i) => {
        const channel = "RGBA"[i % 4];
        const pixel = Math.floor(i / 4);
        assert(Math.abs(value - expected[i]) <= 1,
            `${name} pixel (${pixel % 8},${Math.floor(pixel / 8)}) ${channel}: got ${value}, expected ${expected[i]} ±1`);
    });
}

async function settle(page, ticket) {
    let timer;
    try {
        const status = await Promise.race([
            page.waitTask(ticket),
            new Promise((_, reject) => {
                timer = setTimeout(() => reject(new Error("GPU task did not settle: " + ticket)), 10000);
            }),
        ]);
        assert(status === 1, "GPU task " + ticket + " failed with status " + status);
    } finally {
        clearTimeout(timer);
    }
}

async function profile(automatic, triangle, quad) {
    const canvas = document.createElement("canvas");
    document.body.append(canvas);
    const decoder = new TextDecoder();
    let output = "";
    let stderr = "";
    const app = await instantiate(undefined, {
        webgpu: {canvases: {main: canvas}},
        stdout: bytes => { output += decoder.decode(bytes, {stream: true}); },
        stderr: bytes => { stderr += new TextDecoder().decode(bytes); },
    });
    try {
        assert(app.run() === 0, "could not start the compiled Carrot fixture");
        let ticket = app.callExport("start", automatic ? 1 : 0);
        let steps = 0;
        while (ticket > 0) {
            assert(++steps <= 10, "runaway fixture ticket loop");
            await settle(app, ticket);
            ticket = app.callExport("advance");
        }
        assert(ticket === 0 && steps === 7, "incomplete cooperative GPU execution: " + steps + " steps");
        const lines = output.trimEnd().split("\n");
        assert(lines.includes("matmul 17.5 2 51 -23"), "Carrot matmul did not verify");
        assert(lines.includes("PASS WebGPU"), "Carrot did not report completion");
        compare("triangle", parseImage(lines.find(line => line.startsWith("triangle "))?.slice(9)), triangle);
        compare("quad", parseImage(lines.find(line => line.startsWith("quad "))?.slice(5)), quad);

        // A true canvas snapshot, not another offscreen WebGPU readback.
        // Snapshot synchronously: the browser can retire the drawing buffer
        // at the next rendering update.
        const surface = app.callExport("present");
        assert(surface > 0 && app.webgpuObject(surface) === canvas.getContext("webgpu"),
            "could not present the WebGPU canvas or resolve its live handle");
        assert(canvas.width === 8 && canvas.height === 8, "wrong presented canvas size");
        const snapshot = document.createElement("canvas");
        snapshot.width = canvas.width;
        snapshot.height = canvas.height;
        const context = snapshot.getContext("2d", {willReadFrequently: true});
        context.drawImage(canvas, 0, 0);
        compare("canvas", context.getImageData(0, 0, 8, 8).data, triangle);
        assert(app.callExport("paint_widget_quads") === surface, "quad paint changed the surface handle");
        const expected = Uint8Array.from({length: 8 * 8 * 4}, (_, i) => {
            const x = Math.floor(i / 4) % 8;
            const y = Math.floor(i / 32);
            const channel = i % 4;
            const primary = x >= 2 && x < 6 && y >= 1 && y < 7 ? 1 : (x < 4 ? 0 : 2);
            const lcd = x === 0 && y === 7 && channel === 2;
            return channel === 3 || channel === primary || lcd ? 255 : 0;
        });
        context.clearRect(0, 0, 8, 8);
        context.drawImage(canvas, 0, 0);
        compare("widget quad batches and damage replacement", context.getImageData(0, 0, 8, 8).data, expected);
        app.callExport("cleanup");
        assert(app.webgpuObject(surface) === undefined, "dropped surface ID still resolved to a WebGPU object");
        assert(stderr === "", "unexpected stderr from WebGPU fixture: " + stderr);
    } catch (error) {
        throw new Error((automatic ? "Auto" : "WebGPU") + " fixture failed: " +
            String(error?.stack ?? error) + "\nstdout: " + output + "\nstderr: " + stderr);
    } finally {
        try {
            app.callExport("cleanup");
        } finally {
            app.dispose();
            canvas.remove();
        }
    }
}

export async function verify() {
    const [triangle, quad] = await Promise.all([golden("triangle"), golden("quad")]);
    await profile(false, triangle, quad);
    await profile(true, triangle, quad);
    return "Carrot WebGPU matrix, golden renders and canvas passed under WebGPU and Auto";
}
