// Run with the selected local libktx_read distribution and a built Carrot check guest:
// node verify.mjs /path/libktx_read.js /path/libktx_read.wasm /path/guest.mjs
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { ktxBasisFunctions } from "../basis.mjs";

const [modulePath, binaryPath, guestPath, largeKtx, largeRgba] = process.argv.slice(2);
if (!guestPath) throw new Error("expected libktx_read.js, libktx_read.wasm and guest.mjs paths");
const initKtx = createRequire(import.meta.url)(resolve(modulePath));
const ktx = await initKtx({ wasmBinary: await readFile(binaryPath) });
const { instantiate } = await import(pathToFileURL(resolve(guestPath)));
const fixture = file => readFile(new URL("../../src/fixtures/ktx2/" + file, import.meta.url));

const open = await instantiate();
open.run();
if (open.callExport("verify_basis", 0) !== 1) throw new Error("missing provider was not reported");
open.dispose();

const lanes = await Promise.all(["etc1s-color", "uastc-data", "uastc-raw"].map(async name => ({
    name, data: await fixture(name + ".ktx2"), reference: await fixture(name + ".rgba"),
    chunks: name === "uastc-raw" ? [64] : [64, 16, 4],
})));
if (largeKtx && largeRgba) {
    const data = await readFile(largeKtx), reference = await readFile(largeRgba);
    if (data.length <= 1 << 20 || reference.length <= 1 << 20) throw new Error("expected a multi-chunk fixture");
    lanes.push({ name: "multi-chunk", data, reference, chunks: [reference.length] });
}
for (const { name, data, reference, chunks } of lanes) {
    const functions = {
        ...ktxBasisFunctions(ktx),
        "fixture.ktx2": bytes => {
            const offset = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(0, true);
            return new Uint8Array(data.subarray(offset, offset + (1 << 20)));
        },
        "fixture.rgba": bytes => {
            const request = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
            const mip = request.getUint32(0, true), offset = request.getUint32(4, true);
            const start = chunks.slice(0, mip).reduce((a, b) => a + b, 0);
            return new Uint8Array(reference.subarray(start + offset, start + Math.min(chunks[mip], offset + (1 << 20))));
        },
    };
    const session = await instantiate(undefined, { functions });
    session.run();
    for (let mip = 0; mip < chunks.length; ++mip) {
        const status = session.callExport("verify_basis", mip);
        if (status !== 0) throw new Error(name + " failed on mip " + mip + ": " + status);
    }
    session.dispose();
    console.log(name + ": " + chunks.length + " byte-exact Basis levels in browser Wasm");
}
