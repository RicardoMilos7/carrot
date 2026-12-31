// Explicit, offline host registry for the bounded Carrot Draco provider compiled to wasm.
const operation = "carrot.gltf.draco.v1";
const chunkLimit = 1024 * 1024 - 9;
const hardLimit = 128 * 1024 * 1024;
const defaultLimit = 32 * 1024 * 1024;
const maxElements = 4_000_000;
const empty = new Uint8Array(0);
const word = value => {
    const bytes = new Uint8Array(4);
    new DataView(bytes.buffer).setUint32(0, value, true);
    return bytes;
};

/**
 * Register a local, already instantiated carrot_draco.wasm provider.
 * The provider is compiled from the same locked decoder as Carrot's native release.
 * This module performs no fetches or downloads. One bounded transfer per registry.
 */
export function dracoFunctions(instance, { maxBytes = defaultLimit } = {}) {
    const api = instance?.exports;
    if (!(api?.memory instanceof WebAssembly.Memory) ||
        typeof api.carrot_draco_alloc_v1 !== "function" ||
        typeof api.carrot_draco_free_v1 !== "function" ||
        typeof api.carrot_draco_decode_v1 !== "function") {
        throw new TypeError("expected an initialized Carrot Draco v1 wasm provider");
    }
    if (!Number.isInteger(maxBytes) || maxBytes < 16 || maxBytes > hardLimit) {
        throw new RangeError("invalid Draco browser byte limit");
    }
    let active = null, next = 1;
    const free = transfer => {
        for (const [pointer, size] of transfer.allocations.reverse()) api.carrot_draco_free_v1(pointer, size);
    };
    const close = () => {
        const transfer = active;
        active = null;
        if (transfer) free(transfer);
    };
    function allocate(transfer, size) {
        const pointer = api.carrot_draco_alloc_v1(size) >>> 0;
        if (!pointer || pointer + size > api.memory.buffer.byteLength) throw new RangeError("Draco provider allocation failed");
        transfer.allocations.push([pointer, size]);
        return pointer;
    }
    function memory(pointer, size) {
        return new Uint8Array(api.memory.buffer, pointer, size);
    }

    return Object.freeze({
        [operation](packet) {
            if (!(packet instanceof Uint8Array) || !packet.length) throw new Error("empty Draco operation");
            const opcode = packet[0];
            const view = new DataView(packet.buffer, packet.byteOffset, packet.byteLength);
            const arg = i => view.getUint32(1 + i * 4, true);
            if (opcode === 0 && packet.length === 1) return word(1);
            // Bound input, output, descriptors, and total live transfer bytes before allocating
            // inside the independently memory-capped provider instance.
            if (opcode === 1 && packet.length >= 25) {
                const input = arg(0), output = arg(1), vertices = arg(2), faces = arg(3), indexed = arg(4), desc = arg(5);
                if (active || next > 0x7fff_ffff || input < 11 || input > maxBytes || !output || output > maxBytes ||
                    !vertices || vertices > maxElements || !faces || faces > maxElements || indexed > 1 ||
                    !desc || desc % 28 || desc > 33 * 28 || packet.length !== 25 + desc ||
                    input + output + desc > 2 * maxBytes) return word(0);
                const transfer = { ticket: next++, input, output, vertices, faces, indexed, desc, allocations: [],
                    uploaded: 0, delivered: 0, decoded: false };
                try {
                    transfer.src = allocate(transfer, input);
                    transfer.dst = allocate(transfer, output);
                    transfer.wire = allocate(transfer, desc);
                    memory(transfer.wire, desc).set(packet.subarray(25));
                } catch {
                    free(transfer);
                    return word(0);
                }
                active = transfer;
                return word(transfer.ticket);
            }
            if (packet.length < 5) throw new Error("missing Draco transfer handle");
            const ticket = arg(0);
            if (opcode === 5 && packet.length === 5) {
                if (active?.ticket === ticket) close();
                return empty;
            }
            if (!active || active.ticket !== ticket) throw new Error("unknown Draco transfer");
            if (opcode === 2 && packet.length > 9 && packet.length <= 9 + chunkLimit) {
                const offset = arg(1), count = packet.length - 9;
                if (active.decoded || offset !== active.uploaded || count > active.input - offset)
                    throw new Error("invalid Draco input chunk");
                memory(active.src + offset, count).set(packet.subarray(9));
                active.uploaded += count;
                return empty;
            }
            if (opcode === 3 && packet.length === 5 && !active.decoded && active.uploaded === active.input) {
                const t = active;
                try {
                    const status = api.carrot_draco_decode_v1(t.src, t.input, t.wire, t.desc, t.vertices, t.faces,
                        t.indexed, t.dst, t.output);
                    if (status !== 0) close();
                    else t.decoded = true;
                    return word(status);
                } catch {
                    close();
                    throw new Error("Draco decoder trapped");
                }
            }
            if (opcode === 4 && packet.length === 13) {
                const offset = arg(1), count = arg(2);
                if (!active.decoded || offset !== active.delivered || !count || count > chunkLimit ||
                    count > active.output - offset) throw new Error("invalid Draco output chunk");
                // Copy before freeing, as the host may retain the returned bytes until the next poll.
                const bytes = memory(active.dst + offset, count).slice();
                active.delivered += count;
                if (active.delivered === active.output) close();
                return bytes;
            }
            throw new Error("invalid Draco operation");
        },
    });
}
