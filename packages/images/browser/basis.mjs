// A Carrot browser host adapter for a caller-initialized Khronos libktx_read module.
// No fetches, external processes or DOM state. The decoder owns its separate wasm heap.
const name = "carrot.images.ktx2";
const maximum = 256 * 1024 * 1024;
const defaultLimit = 128 * 1024 * 1024;
const chunkLimit = 1024 * 1024 - 9;
const empty = new Uint8Array(0);
const magic = [171, 75, 84, 88, 32, 50, 48, 187, 13, 10, 26, 10];

function replyWord(word) {
    const bytes = new Uint8Array(4);
    new DataView(bytes.buffer).setUint32(0, word, true);
    return bytes;
}

// Only the Carrot decoder normally calls this adapter and it validates the
// complete container. Also cap the foreign heap's allocation at this boundary,
// even if an app bypasses that decoder and calls the raw capability itself.
function checkBounds(data, mip, expected, limit) {
    if (data.length < 104 || !magic.every((byte, i) => byte === data[i])) throw new Error("invalid KTX2 header");
    const header = new DataView(data.buffer, data.byteOffset, data.byteLength);
    const word = i => header.getUint32(i, true);
    let width = word(20), height = word(24);
    const levels = word(40);
    if (word(12) !== 0 || !width || width > 16384 || !height || height > 16384
        || word(28) !== 0 || word(32) !== 0 || word(36) !== 1 || !levels || levels > 32
        || mip >= levels || 80 + levels * 24 > data.length || word(44) > 2) {
        throw new Error("unsupported KTX2 Basis layout");
    }
    let rgba = 0, expanded = 0;
    for (let i = 0; i < levels; ++i) {
        const at = 80 + i * 24;
        const offset = header.getBigUint64(at, true), length = header.getBigUint64(at + 8, true);
        const inflated = header.getBigUint64(at + 16, true);
        const texels = width * height * 4;
        if (offset > BigInt(data.length) || !length || offset + length > BigInt(data.length)
            || inflated > BigInt(limit) || (i === mip && texels !== expected)) {
            throw new Error("invalid KTX2 Basis level sizes");
        }
        expanded += Number(inflated);
        rgba += texels;
        if (expanded > limit || rgba > limit) throw new RangeError("KTX2 Basis exceeds browser decoding limits");
        width = Math.max(1, width >>> 1);
        height = Math.max(1, height >>> 1);
    }
}

/**
 * Build a per-app callback registry for instantiate(wasm, { functions }).
 * Pass a ready libktx_read 4.4.2 module from your own local assets/bundle.
 * maxBytes bounds encoded, expanded and RGBA bytes independently (default 128 MiB).
 */
export function ktxBasisFunctions(ktx, { maxBytes = defaultLimit } = {}) {
    if (typeof ktx?.texture !== "function" || !ktx.transcode_fmt?.RGBA32 || !ktx.error_code?.SUCCESS) {
        throw new TypeError("expected an initialized Khronos libktx_read module");
    }
    if (!Number.isInteger(maxBytes) || maxBytes < 104 || maxBytes > maximum) {
        throw new RangeError("invalid Carrot KTX2 browser byte limit");
    }
    let active = null;
    let next = 1;
    return Object.freeze({
        [name](request) {
            if (!(request instanceof Uint8Array) || !request.byteLength) throw new Error("empty KTX2 operation");
            const opcode = request[0];
            const words = new DataView(request.buffer, request.byteOffset, request.byteLength);
            const arg = i => words.getUint32(1 + i * 4, true);
            if (opcode === 0 && request.length === 1) return replyWord(1);
            if (opcode === 1 && request.length === 13) {
                const size = arg(0), mip = arg(1), expected = arg(2);
                if (size < 104 || size > maxBytes || expected < 4 || expected > maxBytes
                    || expected % 4 !== 0 || active || next > 0x7fff_ffff) {
                    return replyWord(0);
                }
                const ticket = next++;
                active = { ticket, mip, expected, data: new Uint8Array(size), uploaded: 0, pixels: null, delivered: 0 };
                return replyWord(ticket);
            }
            if (request.length < 5) throw new Error("missing KTX2 upload handle");
            const ticket = arg(0);
            if (opcode === 5 && request.length === 5) {
                if (active?.ticket === ticket) active = null;
                return empty;
            }
            if (!active || active.ticket !== ticket) throw new Error("unknown KTX2 upload handle");
            if (opcode === 2 && request.length >= 10 && request.length <= 9 + chunkLimit) {
                const offset = arg(1), length = request.length - 9;
                if (!active.data || offset !== active.uploaded || length > active.data.length - offset) {
                    throw new Error("invalid KTX2 upload chunk");
                }
                active.data.set(request.subarray(9), offset);
                active.uploaded += length;
                return empty;
            }
            if (opcode === 3 && request.length === 5 && active.data && active.uploaded === active.data.length) {
                const { data, mip, expected } = active;
                active.data = null;
                try {
                    checkBounds(data, mip, expected, maxBytes);
                    const texture = new ktx.texture(data);
                    try {
                        if (!texture.needsTranscoding
                            || texture.transcodeBasis(ktx.transcode_fmt.RGBA32, 0) !== ktx.error_code.SUCCESS) {
                            throw new Error("Khronos libktx rejected the Basis payload");
                        }
                        const rows = texture.getImage(mip, 0, 0);
                        if (!(rows instanceof Uint8Array) || rows.byteLength !== expected) {
                            throw new Error("Khronos libktx returned an invalid RGBA level");
                        }
                        active.pixels = new Uint8Array(rows);
                    } finally {
                        texture.delete();
                    }
                } catch (failure) {
                    active = null;
                    throw failure;
                }
                return empty;
            }
            if (opcode === 4 && request.length === 13) {
                const offset = arg(1), count = arg(2);
                if (!active.pixels || offset !== active.delivered || !count || count > chunkLimit
                    || count > active.pixels.length - offset) {
                    throw new Error("invalid KTX2 output chunk");
                }
                const result = active.pixels.subarray(offset, offset + count);
                active.delivered += count;
                if (active.delivered === active.pixels.length) active = null;
                return result;
            }
            throw new Error("invalid KTX2 operation");
        },
    });
}
