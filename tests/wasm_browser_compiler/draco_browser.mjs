import {instantiate} from "./draco-guest.mjs";
import {dracoFunctions} from "./draco.mjs";

const expect = (value, why) => { if (!value) throw Error(why); };
const fixtures = ["draco-sequential", "draco-edge", "draco-flat", "draco-unindexed"]
    .flatMap(name => [name + ".glb", name + "-plain.glb"]).concat(["draco-optional.glb", "draco-large.glb"]);
const read = async name => {
    const url = new URL(name, import.meta.url);
    if (typeof process !== "undefined" && process.versions?.node) {
        const fs = await import("node:fs/promises");
        return new Uint8Array(await fs.readFile(url));
    }
    const response = await fetch(url);
    expect(response.ok, "fixture fetch " + name);
    return new Uint8Array(await response.arrayBuffer());
};
const packet = (op, args, data = new Uint8Array()) => {
    const bytes = new Uint8Array(1 + 4 * args.length + data.length);
    bytes[0] = op;
    const view = new DataView(bytes.buffer);
    args.forEach((value,i) => view.setUint32(1+4*i,value,true));
    bytes.set(data,1+4*args.length);
    return bytes;
};
const word = bytes => new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength).getUint32(0,true);

export async function verify() {
    const {instance} = await WebAssembly.instantiate(await read("carrot_draco.wasm"));
    const raw = dracoFunctions(instance);
    const key = "carrot.gltf.draco.v1", handler = raw[key];
    // Prove chunked input and explicit cancellation/recovery without a network or giant fixture.
    const wire = packet(0,[0,0,5126,3,3,0,12]).subarray(1);
    const size = 1024*1024+17, chunk = 1024*1024-9;
    const begin = packet(1,[size,36,3,1,0,wire.length],wire);
    const ticket = word(handler(begin));
    expect(ticket > 0, "bounded multipart input");
    expect(word(handler(begin)) === 0, "single active transfer");
    handler(packet(2,[ticket,0],new Uint8Array(chunk)));
    handler(packet(2,[ticket,chunk],new Uint8Array(size-chunk)));
    expect(word(handler(packet(3,[ticket]))) === 1, "bad compressed signature");
    const cancelled = word(handler(begin));
    expect(cancelled > 0, "decode rejection released transfer");
    handler(packet(5,[cancelled]));
    const oversized = packet(1,[0x7fff_ffff,36,3,1,0,wire.length],wire);
    expect(word(handler(oversized)) === 0, "encoded byte cap");

    let outChunks = 0, peakChunk = 0, maxUpload = 0;
    const functions = {
        [key](input) {
            const output = handler(input);
            if(input[0] === 4) { outChunks++; peakChunk = Math.max(peakChunk,output.length); }
            if(input[0] === 2) maxUpload = Math.max(maxUpload,input.length-9);
            return output;
        },
    };
    const data = Object.fromEntries(await Promise.all(fixtures.map(async name => [name, await read(name)])));
    const fixture = bytes => data[new TextDecoder().decode(bytes)];
    const guest = await read("draco-guest.wasm");
    for(const configured of [true,false]) {
        const app = await instantiate(guest,{functions:{"carrot.test.draco_fixture":fixture, ...(configured?functions:{})}});
        try {
            expect(app.callExport(configured?"verify_registered":"verify_absent") === 1,
                configured?"real Draco geometry oracle":"unconfigured fallback");
        } finally { app.dispose(); }
    }
    expect(outChunks >= 8 && peakChunk === chunk && maxUpload <= chunk, "decoded output chunk boundary");
    console.log("Draco browser receipts", {outChunks,peakChunk,maxUpload});
    return "Draco configured and fallback geometry parity passed";
}
