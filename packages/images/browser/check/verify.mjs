// Same verification in real Chrome and Node's browser-Wasm host.
import { ktxBasisFunctions } from "../basis.mjs";

export const sampleNames = ["etc1s-color", "uastc-data", "uastc-raw"];

/** Compare every output byte with the Khronos CLI goldens. Inputs are already local. */
export async function verifyBasis(ktx, instantiate, wasmBytes, lanes) {
    const savedFetch = globalThis.fetch;
    globalThis.fetch = () => { throw new Error("unexpected network request during KTX2 decode"); };
    try {
        const open = await instantiate(wasmBytes, { webgpu: false });
        try {
            open.run();
            if (open.callExport("verify_basis", 0) !== 1) throw new Error("missing provider was not reported");
        } finally { open.dispose(); }
        let mips = 0;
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
            const session = await instantiate(wasmBytes, { functions, webgpu: false });
            try {
                session.run();
                for (let mip = 0; mip < chunks.length; ++mip) {
                    const status = session.callExport("verify_basis", mip);
                    if (status !== 0) throw new Error(name + " failed on mip " + mip + ": " + status);
                    ++mips;
                }
            } finally { session.dispose(); }
        }
        return mips + " byte-exact Basis mips; optional provider fallback; offline decode";
    } finally { globalThis.fetch = savedFetch; }
}

export function sampleLanes(read) {
    return Promise.all(sampleNames.map(async name => ({
        name, data: await read(name + ".ktx2"), reference: await read(name + ".rgba"),
        chunks: name === "uastc-raw" ? [64] : [64, 16, 4],
    })));
}

// node verify.mjs /path/libktx_read.js /path/libktx_read.wasm /path/guest.mjs [large.ktx2 large.rgba]
if (import.meta.main && typeof process === "object" && process.versions?.node) {
    const { readFile } = await import("node:fs/promises");
    const { createRequire } = await import("node:module");
    const { resolve } = await import("node:path");
    const { pathToFileURL } = await import("node:url");
    const [modulePath, binaryPath, guestPath, largeKtx, largeRgba] = process.argv.slice(2);
    if (!guestPath) throw new Error("expected libktx_read.js, libktx_read.wasm and guest.mjs paths");
    const initKtx = createRequire(import.meta.url)(resolve(modulePath));
    const ktx = await initKtx({ wasmBinary: await readFile(binaryPath) });
    const { instantiate } = await import(pathToFileURL(resolve(guestPath)));
    const wasm = await readFile(guestPath.replace(/\.mjs$/, ".wasm"));
    const lanes = await sampleLanes(file => readFile(new URL("../../src/fixtures/ktx2/" + file, import.meta.url)));
    if (largeKtx && largeRgba) {
        const data = await readFile(largeKtx), reference = await readFile(largeRgba);
        if (data.length <= 1 << 20 || reference.length <= 1 << 20) throw new Error("expected a multi-chunk fixture");
        lanes.push({ name: "multi-chunk", data, reference, chunks: [reference.length] });
    }
    console.log(await verifyBasis(ktx, instantiate, wasm, lanes));
}
