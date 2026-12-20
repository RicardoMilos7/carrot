// Test the production loader with a tiny real Wasm guest, independent of WebGPU availability.
// Run with: node crates/carrot_driver/tests/browser_webgpu_loader.mjs
import assert from "node:assert/strict";
import {readFile} from "node:fs/promises";

const name = "carrot.gpu.webgpu";
const text = s => [...new TextEncoder().encode(s)];
const vec = items => {
    assert.ok(items.length < 128, "the test encoder supports one-byte vector lengths");
    return [items.length, ...items.flat()];
};
const string = s => vec(text(s));
const section = (id, body) => [id, ...vec(body)];
const i32 = 0x7f;
const type = args => [0x60, ...vec(Array(args).fill(i32)), 1, i32];
const imported = (name, typeIndex) => [...string("carrot_host"), ...string(name), 0, typeIndex];
const exported = (name, kind, index) => [...string(name), kind, index];
const body = (...opcodes) => vec([0, ...opcodes, 0x0b]); // no locals, then end
const guest = new WebAssembly.Module(new Uint8Array([
    0, 0x61, 0x73, 0x6d, 1, 0, 0, 0,
    ...section(1, vec([type(4), type(3), type(1), type(2)])),
    ...section(2, vec([imported("call", 0), imported("result_read", 1), imported("drop", 2)])),
    ...section(3, vec([3, 2, 3])),
    ...section(5, vec([[0, 1]])), // memory: min 1 page
    ...section(7, vec([
        exported("memory", 2, 0), exported("carrot_start", 0, 3),
        exported("request", 0, 4), exported("read", 0, 5), exported("drop", 0, 2),
    ])),
    ...section(10, vec([
        body(0x41, 0), // carrot_start: return 0
        body(
            0x41, 24, 0x20, 0, 0x3a, 0, 0, // store8 at 24 <- op
            0x41, 0, 0x41, name.length, 0x41, 24, 0x41, 1, 0x10, 0, // call(name, len, 24, 1)
        ),
        body(0x20, 0, 0x41, 32, 0x20, 1, 0x10, 1), // result_read(id, 32, capacity)
    ])),
    ...section(11, vec([[0, 0x41, 0, 0x0b, ...string(name)]])),
]));

const template = await readFile(new URL("../src/templates/wasm_browser.mjs", import.meta.url), "utf8");
const load = prefix => import(`data:text/javascript;base64,${Buffer.from(prefix + template).toString("base64")}`);
const plain = await load("");
const bundled = await load(`
const CARROT_WEBGPU_FACTORY = () => ({
    invoke(bytes, objects, ctx) {
        const op = String.fromCharCode(bytes[0]);
        if (op === "p") {
            return new Promise(resolve => {
                globalThis.finishWebGpuTest = () => {
                    ctx.onDiscard(() => globalThis.webGpuTestEvents.push(op));
                    resolve(bytes);
                };
            });
        }
        ctx.onDiscard(() => globalThis.webGpuTestEvents.push(op));
        if (op === "e") return Promise.reject(Error("discard"));
        if (op === "l") return new Uint8Array((1 << 20) + 1);
        return bytes;
    },
    unsafeObject(id) { return {id}; },
    dispose() { globalThis.webGpuTestEvents.push("dispose"); },
});
`);

await assert.rejects(bundled.instantiate(guest, {functions: {[name]() {}}}), /reserves/);
const off = await bundled.instantiate(guest, {webgpu: false});
assert.equal(off.callExport("request", 0), -2); // missing host capability, even in a bundled loader
assert.equal(off.webgpuObject, undefined);
off.dispose();
const portable = await plain.instantiate(guest, {functions: {[name](...args) {
    assert.equal(args.length, 2); // ordinary registered callbacks keep their existing ABI
    return args[0];
}}});
assert.equal(await portable.waitTask(portable.callExport("request", 0)), 1);
portable.dispose();

const npmLoader = await load(`
const CARROT_NPM_FUNCTIONS = [{
    "${name}"(...args) {
        if (args.length !== 3 || typeof args[2].onDiscard !== "function") {
            throw new Error("npm callbacks need result cleanup authority");
        }
        args[2].onDiscard(() => { globalThis.npmLoaderDiscarded = true; });
        return args[0];
    }
}];
`);
await assert.rejects(npmLoader.instantiate(guest, {functions: {[name]() {}}}), /Reserved npm host function/);
const npmApp = await npmLoader.instantiate(guest);
const npmId = npmApp.callExport("request", 0);
assert.equal(await npmApp.waitTask(npmId), 1);
assert.equal(npmApp.callExport("drop", npmId), 0);
assert.equal(globalThis.npmLoaderDiscarded, true);
delete globalThis.npmLoaderDiscarded;
npmApp.dispose();

const events = globalThis.webGpuTestEvents = [];
const app = await bundled.instantiate(guest);
assert.deepEqual(app.webgpuObject(9), {id: 9});
const request = op => app.callExport("request", op.charCodeAt(0));
const read = (id, cap) => app.callExport("read", id, cap);
const drop = id => app.callExport("drop", id);

let id = request("a");
assert.equal(await app.waitTask(id), 1);
assert.equal(read(id, 0), -7); // undersized output does not transfer ownership
assert.equal(drop(id), 0);
assert.deepEqual(events, ["a"]);
id = request("b");
assert.equal(read(id, 1), 1);
assert.equal(drop(id), 0);
assert.deepEqual(events, ["a"]); // read succeeded, so the guest owns it
id = request("p");
assert.equal(drop(id), 0);
globalThis.finishWebGpuTest();
assert.equal(await app.waitTask(id), -5);
assert.deepEqual(events, ["a", "p"]); // completion after cancellation still cleans up
id = request("e");
assert.equal(await app.waitTask(id), -3);
assert.deepEqual(events, ["a", "p", "e"]);
drop(id);
id = request("l");
assert.equal(await app.waitTask(id), -6);
assert.deepEqual(events, ["a", "p", "e", "l"]);
request("c");
app.dispose();
app.dispose();
assert.deepEqual(events, ["a", "p", "e", "l", "c", "dispose"]);
assert.throws(() => app.webgpuObject(1), /closed/);
console.log("WebGPU loader capability and result lifecycle passed");
