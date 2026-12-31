// Explicit, bounded binary multipart capabilities. Every operation uses the
// existing public callback ABI (owned bytes, instance-local object table).
// Nothing in this adapter has ambient filesystem/network/storage authority.
export const BULK_CHUNK_BYTES = 256 * 1024;
export const MAX_BULK_BYTES = 256 * 1024 * 1024;
const MAX_TRANSFERS = 32;
const MAX_TOKEN = 0x7fffffff;

function integer(n, lower, upper, label) {
    if (!Number.isSafeInteger(n) || n < lower || n > upper) {
        throw new RangeError(`Invalid bulk ${label}`);
    }
    return n;
}
function header(bytes, count, exact = true) {
    if (!(bytes instanceof Uint8Array) || bytes.length < count * 4 ||
        (exact && bytes.length !== count * 4)) throw new TypeError("Invalid bulk message");
    return new DataView(bytes.buffer, bytes.byteOffset, count * 4);
}
function reply(...words) {
    const bytes = new Uint8Array(words.length * 4);
    const view = new DataView(bytes.buffer);
    for (let i = 0; i < words.length; i++) view.setUint32(i * 4, words[i], true);
    return bytes;
}
const ACK = new Uint8Array(0);

/**
 * Return explicitly registered synchronous multipart callbacks under prefix.
 * maxBytes bounds the combined live payloads in EACH Wasm instance; maxTransfers
 * separately bounds active transfers. The loader owns the state via its object
 * table and therefore releases buffers even when an abandoned guest is disposed.
 * Upload commit receives the single complete owned Uint8Array; provide returns a
 * Uint8Array snapshot (copied once before reading). No partial object is published.
 * Both callbacks must finish synchronously; async durable storage is a separate
 * application transaction, not implicitly granted by this transport.
 */
export function bulkFunctions(prefix, {maxBytes, maxTransfers = 4, receive, provide} = {}) {
    if (typeof prefix !== "string" || (/[^A-Za-z0-9._-]/.test(prefix) || prefix.length === 0 || prefix.length > 224) ||
        prefix.length + ".bulk.begin-download".length > 256) throw new TypeError("Invalid bulk capability prefix");
    integer(maxBytes, 1, MAX_BULK_BYTES, "byte budget");
    integer(maxTransfers, 1, MAX_TRANSFERS, "transfer budget");
    if (receive !== undefined && typeof receive !== "function") throw new TypeError("Expected receive callback");
    if (provide !== undefined && typeof provide !== "function") throw new TypeError("Expected provide callback");

    // Weak keys distinguish actual Wasm instances even if the caller reuses the
    // same function registry. The map contains only IDs, never payloads.
    const owners = new WeakMap();
    function owner(objects, create = true) {
        let o = owners.get(objects);
        if (!o && create) {
            o = { next: 1, stateId: 0 };
            owners.set(objects, o);
        }
        return o;
    }
    function state(objects, o, create = false) {
        if (!o) return undefined;
        if (!o.stateId && create) o.stateId = objects.retain({ bytes: 0, transfers: new Map() });
        return o.stateId ? objects.get(o.stateId) : undefined;
    }
    function releaseEmpty(objects, o, s) {
        if (s.transfers.size === 0) {
            objects.release(o.stateId);
            o.stateId = 0;
        }
    }
    function accept(objects, o, data, kind) {
        if (o.next > MAX_TOKEN) throw new RangeError("Bulk token space exhausted");
        const s = state(objects, o, true);
        if (s.transfers.size >= maxTransfers || data.length > maxBytes - s.bytes) {
            releaseEmpty(objects, o, s);
            throw new RangeError("Bulk quota exceeded");
        }
        const token = o.next++;
        s.transfers.set(token, { data, offset: 0, kind });
        s.bytes += data.length;
        return reply(token, data.length);
    }
    function room(objects, o) {
        const s = state(objects, o);
        if (s && s.transfers.size >= maxTransfers) throw new RangeError("Bulk transfer quota exceeded");
        return maxBytes - (s?.bytes ?? 0);
    }
    function lookup(objects, token, kind) {
        const o = owner(objects, false);
        const s = state(objects, o);
        const t = s?.transfers.get(token);
        if (!t || (kind && t.kind !== kind)) throw new RangeError("Unknown bulk transfer");
        return { o, s, t };
    }
    function erase(objects, o, s, token) {
        const t = s.transfers.get(token);
        if (!t) return;
        s.bytes -= t.data.length;
        s.transfers.delete(token);
        releaseEmpty(objects, o, s);
    }
    function complete(objects, token, kind) {
        const {o,s,t} = lookup(objects, token, kind);
        if (t.offset !== t.data.length) {
            erase(objects,o,s,token);
            throw new RangeError("Incomplete bulk transfer");
        }
        return {o,s,t};
    }
    function sync(value) {
        if (value != null && typeof value.then === "function") {
            // The adapter cannot cancel an application-owned async commit.
            // Avoid an unhandled rejection while refusing the result.
            Promise.resolve(value).catch(() => {});
            throw new TypeError("Bulk callbacks must complete synchronously");
        }
        return value;
    }
    const names = new Map([
        ["begin-upload", (bytes, objects) => {
            if (!receive) throw new TypeError("No upload capability");
            const n = header(bytes, 1).getUint32(0, true), o = owner(objects);
            if (n > room(objects,o)) throw new RangeError("Bulk byte quota exceeded");
            return accept(objects,o,new Uint8Array(n),"upload");
        }],
        ["append", (bytes, objects) => {
            const h = header(bytes, 2, false), token = h.getUint32(0,true);
            const {o,s,t} = lookup(objects, token, "upload");
            const offset = h.getUint32(4,true), n = bytes.length - 8;
            if (offset !== t.offset || n <= 0 || n > BULK_CHUNK_BYTES || n > t.data.length - offset) {
                erase(objects,o,s,token);
                throw new RangeError("Malformed or out-of-order bulk chunk");
            }
            t.data.set(bytes.subarray(8), offset);
            t.offset += n;
            return ACK;
        }],
        ["commit", (bytes, objects) => {
            const token = header(bytes,1).getUint32(0,true);
            const {o,s,t} = complete(objects,token,"upload");
            // Remove first: a thrown callback cannot leave a partial upload
            // live, and a repeated commit can never publish the object again.
            erase(objects,o,s,token);
            sync(receive(t.data));
            return ACK;
        }],
        ["begin-download", (bytes, objects) => {
            if (!provide) throw new TypeError("No download capability");
            const h = header(bytes,1,false), limit = h.getUint32(0,true), o = owner(objects);
            const available = Math.min(limit,room(objects,o));
            const data = sync(provide(bytes.subarray(4), available));
            if (!(data instanceof Uint8Array) || data.length > available) throw new RangeError("Bulk download exceeds byte budget");
            // Copy once at admission so later application mutation cannot change
            // the sequence. Reads below are bounded views, not full copies.
            return accept(objects,o,new Uint8Array(data),"download");
        }],
        ["read", (bytes, objects) => {
            const h = header(bytes,3), token = h.getUint32(0,true);
            const {o,s,t} = lookup(objects, token, "download");
            const offset = h.getUint32(4,true), n = h.getUint32(8,true);
            if (offset !== t.offset || n <= 0 || n > BULK_CHUNK_BYTES || n > t.data.length - offset) {
                erase(objects,o,s,token);
                throw new RangeError("Malformed or out-of-order bulk read");
            }
            t.offset += n;
            return t.data.subarray(offset, offset+n);
        }],
        ["finish", (bytes, objects) => {
            const token = header(bytes,1).getUint32(0,true);
            const {o,s} = complete(objects,token,"download");
            erase(objects,o,s,token);
            return ACK;
        }],
        ["cancel", (bytes, objects) => {
            const token = header(bytes,1).getUint32(0,true);
            const o = owner(objects,false), s = state(objects,o);
            if (s) erase(objects,o,s,token);
            return ACK;
        }],
    ]);
    return new Map([...names].map(([name,fn]) => [`${prefix}.bulk.${name}`,fn]));
}
