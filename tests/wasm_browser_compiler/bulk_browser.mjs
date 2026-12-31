// Exact-byte oracle runs unchanged in a real browser and Node's Wasm loader.
import {instantiate} from "./bulk.mjs";
import {bulkFunctions, BULK_CHUNK_BYTES} from "./bulk-host.mjs";

const SIZE = 4 * 1024 * 1024 + 17;
const expect = (condition, why) => { if (!condition) throw Error(why); };
export let metrics;
export async function verify() {
    let published, publishes = 0, deny = false;
    const raw = bulkFunctions("test", {
        maxBytes: 5 * 1024 * 1024, maxTransfers: 2,
        receive(data) {
            if (deny) throw Error("Injected quota failure");
            expect(data instanceof Uint8Array && data.length === SIZE, "Incomplete published upload");
            for (let i=0; i<data.length; ++i) if (data[i] !== (i*13+19)%251) throw Error("Upload byte " + i);
            published = data; publishes++;
        },
        provide(selector, maxBytes) {
            expect(new TextDecoder().decode(selector) === "snapshot", "Wrong selector");
            if (!published || published.length > maxBytes) throw Error("Download quota");
            return published;
        },
    });
    let sent = 0, read = 0, chunks = 0, reads = 0, peakChunk = 0;
    const functions = new Map([...raw].map(([name, fn]) => [name, (bytes, objects) => {
        const value = fn(bytes, objects);
        if (name.endsWith(".append")) { chunks++; sent += bytes.length-8; peakChunk=Math.max(peakChunk,bytes.length-8); }
        if (name.endsWith(".read")) { reads++; read += value.length; peakChunk=Math.max(peakChunk,value.length); }
        return value;
    }]));
    const launch = () => instantiate(new URL("./bulk.wasm", import.meta.url), {functions});
    const app = await launch();
    try {
        const started = performance.now();
        expect(app.callExport("roundtrip",SIZE) === SIZE, "Byte-exact round trip");
        const milliseconds = performance.now() - started;
        metrics = {payloadBytes:SIZE, sent, read, chunks, reads, peakChunk, milliseconds};
        const count = Math.ceil(SIZE / BULK_CHUNK_BYTES);
        expect(chunks === count && reads === count && sent === SIZE && read === SIZE && peakChunk <= BULK_CHUNK_BYTES,
               "Not a bounded linear copy sequence");
        expect(publishes === 1, "Commit should publish exactly once");
        const old = published;
        expect(app.callExport("partial") === 1 && publishes === 1, "A partial upload published");
        expect(app.callExport("cancellation") === 1, "Cancellation did not free the reservation");
        deny = true;
        expect(app.callExport("denied") === 1 && published === old && publishes === 1, "Rejected commit replaced the snapshot");
        deny = false;
        expect(app.callExport("too_large") === 1, "A host or guest quota was ignored");
        const token = app.callExport("raw_begin");
        expect(app.callExport("raw_bad",token) === 1, "Malformed/out-of-order chunk accepted");
        const unfinished = app.callExport("raw_begin"); // deliberately abandon before dispose
        const fresh = await launch();
        try {
            expect(fresh.callExport("raw_bad",unfinished) === 1, "Cross-instance token resolved");
            const freshToken=fresh.callExport("raw_begin");
            expect(fresh.callExport("raw_cancel",freshToken) === 1, "Fresh independent transfer");
        } finally { fresh.dispose(); }
        app.dispose();
        // Loader-owned object table, not a closure's Map, held each payload.
        for (let id=1; id<8; ++id) {
            let released=false;
            try { app.objects.get(id); } catch { released=true; }
            expect(released,"A disposed guest retained a host object");
        }
        const again=await launch();
        try {
            expect(again.callExport("roundtrip",SIZE) === SIZE, "Fresh instance after abandoned transfer");
        } finally { again.dispose(); }
    } finally { app.dispose(); }
    return "4 MiB+ bounded multipart interoperability passed";
}
