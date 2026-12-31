import {createWebGpuHost} from "./webgpu.mjs";

const encode = new TextEncoder();
const decode = new TextDecoder();
const empty = new Uint8Array();
const assert = (condition, message) => { if (!condition) throw new Error(message); };

function request(header, bytes) {
    const json = encode.encode(JSON.stringify(header));
    const packet = new Uint8Array(4 + json.length + bytes.length);
    new DataView(packet.buffer).setUint32(0, json.length, true);
    packet.set(json, 4);
    packet.set(bytes, 4 + json.length);
    return packet;
}

async function timed(work, label) {
    let timer;
    try {
        return await Promise.race([work, new Promise((_, reject) => {
            timer = setTimeout(() => reject(new Error(label + " did not settle")), 6000);
        })]);
    } finally {
        clearTimeout(timer);
    }
}

function view(bytes) {
    return new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
}

const matrixShader = `
@group(0) @binding(0) var<storage, read> a: array<f32>;
@group(0) @binding(1) var<storage, read> b: array<f32>;
@group(0) @binding(2) var<storage, read_write> product: array<f32>;
@compute @workgroup_size(2, 2)
fn main(@builtin(global_invocation_id) id: vec3u) {
    var sum = 0.0;
    for (var k = 0u; k < 3u; k++) {
        sum += a[3u * id.y + k] * b[2u * k + id.x];
    }
    product[2u * id.y + id.x] = sum;
}`;

function floats(values) {
    const data = new Uint8Array(4 * values.length);
    values.forEach((value, i) => view(data).setFloat32(i * 4, value, true));
    return data;
}

export async function verify() {
    const canvas = document.createElement("canvas");
    document.body.append(canvas);
    const host = createWebGpuHost({canvases: {main: canvas}});
    const invoke = (op, args = {}, bytes = empty, context) =>
        host.invoke(request({op, ...args}, bytes), undefined, context);
    async function call(op, args, bytes, context) {
        const response = await timed(invoke(op, args, bytes, context), op);
        assert(response[0] === 0, op + ": " + decode.decode(response.subarray(1)));
        return response.subarray(1);
    }
    async function id(...args) {
        const handle = view(await call(...args)).getUint32(0, true);
        assert(handle > 0, "WebGPU returned zero handle");
        return handle;
    }
    async function refuses(result, pattern) {
        const response = await timed(result, "expected refusal " + pattern);
        const message = decode.decode(response.subarray(1));
        assert(response[0] === 1 && pattern.test(message), "unexpected WebGPU error: " + message);
    }
    try {
        await refuses(host.invoke(new Uint8Array(6)), /packet header size/);
        await refuses(invoke("not-an-op"), /Unknown WebGPU operation/);
        await refuses(invoke("instance", {backend: "Vulkan"}), /WebGPU and Auto/);

        const instance = await id("instance", {backend: 5});
        const adapter = await id("request_adapter", {instance});
        const info = JSON.parse(decode.decode(await call("info", {id: adapter})));
        const limits = JSON.parse(decode.decode(await call("limits", {id: adapter})));
        assert(info.backend === 5 && typeof info.name === "string" && info.name.length > 0,
            "wrong backend or missing adapter info");
        assert(limits.maxBufferSize >= 1024 && limits.maxBindGroups >= 4, "incomplete limits");
        assert(view(await call("features", {id: adapter})).byteLength === 4, "incorrect feature mask width");
        await refuses(invoke("request_device", {adapter, maxBufferSize: limits.maxBufferSize + 1}), /limits/);
        const device = await id("request_device", {adapter});
        const queue = await id("queue", {device});
        const setup = {device};
        const rawDevice = host.unsafeObject(device);
        assert(typeof rawDevice?.createCommandEncoder === "function", "unsafe escape hatch did not return GPUDevice");
        const auto = await id("instance", {backend: 0});
        const autoAdapter = await id("request_adapter", {instance: auto});
        assert(JSON.parse(decode.decode(await call("info", {id: autoAdapter}))).backend === 5, "Auto did not select WebGPU");
        const fallback = await timed(invoke("request_adapter", {instance, fallback: true}), "fallback adapter selection");
        if (fallback[0] === 0) {
            const fallbackId = view(fallback.subarray(1)).getUint32(0, true);
            const about = JSON.parse(decode.decode(await call("info", {id: fallbackId})));
            assert(about.backend === 5 && about.software, "fallback adapter was not reported as software");
            await call("release", {id: fallbackId});
        } else {
            // A browser may expose only hardware. A precise unavailable result
            // is permitted for this optional path, not for explicit WebGPU.
            await refuses(fallback, /No fallback WebGPU adapter is available/);
        }
        const secondDevice = await id("request_device", {adapter: autoAdapter});
        const otherQueue = await id("queue", {device: secondDevice});

        await call("push_scope", setup);
        await refuses(invoke("shader_checked", setup, encode.encode("@compute @workgroup_size(1)\nfn main() { ??? }")),
            /WGSL 2:\d+: .+/);
        assert(decode.decode(await call("pop_scope", setup)).length > 0, "browser validation scope lost WGSL error");

        // Odd-width numeric textures retain exact words across all three update paths.
        for (const [format, kind, value, bits] of [
            ["r32uint", 14, "vec4u(4294967295u)", 0xffffffff],
            ["r32float", 15, "vec4f(-1.5)", 0xbfc00000],
        ]) {
            const texture = await id("texture", {device, width: 65, height: 3, format, usage: 15});
            const resource = await id("view", {texture});
            const buffer = await id("buffer", {device, size: 1536, usage: 9});
            const upload = await id("buffer", {device, size: 260, usage: 12});
            await call("write_buffer", {queue, buffer: upload}, floats([2]));
            await call("write_buffer", {queue, buffer: upload, offset: 256}, floats([3]));
            await call("write_texture", {queue, texture, x: 63, y: 1, width: 2, height: 1}, floats([-0, 1]));
            const encoder = await id("encoder", setup);
            await call("copy_buffer_to_texture", {encoder, texture, buffer: upload, width: 1, height: 2, bytesPerRow: 256});
            const layout = await id("bind_group_layout", {device, bindings: [{index: 0, visibility: 4, kind}]});
            const builder = await id("bindings", {layout});
            await refuses(invoke("bind", {builder, binding: 0, resource}), /storage/);
            await call("bind", {builder, binding: 0, resource, storage: true});
            const group = await id("bind_group", {builder});
            const shader = await id("shader_checked", setup, encode.encode(`
                @group(0) @binding(0) var dst: texture_storage_2d<${format}, write>;
                @compute @workgroup_size(1) fn main() {
                    textureStore(dst, vec2i(1, 0), ${value});
                    textureStore(dst, vec2i(64, 2), ${value});
                }`));
            const spec = await id("pipeline_layout", {device, layouts: [layout]});
            const pipeline = await id("compute_pipeline_async", {device, shader, layout: spec});
            const pass = await id("begin_compute", {encoder});
            await call("set_pipeline", {pass, pipeline});
            await call("set_group", {pass, index: 0, group});
            await call("dispatch", {pass, x: 1});
            await id("end_pass", {pass});
            // Read the scattered value through a sampled view in a separate pass.
            const sampled = await id("bind_group_layout", {device, bindings: [
                {index: 0, visibility: 4, kind: kind - 2}, {index: 1, visibility: 4, kind: 1},
            ]});
            const readSpec = await id("pipeline_layout", {device, layouts: [sampled]});
            const sampleShader = await id("shader_checked", setup, encode.encode(`
                @group(0) @binding(0) var src: texture_2d<${kind === 14 ? "u32" : "f32"}>;
                @group(0) @binding(1) var<storage, read_write> dst: array<u32>;
                @compute @workgroup_size(1) fn main() {
                    dst[0] = bitcast<u32>(textureLoad(src, vec2i(64, 2), 0).x);
                }`));
            const readPipeline = await id("compute_pipeline_async", {device, shader: sampleShader, layout: readSpec});
            const output = await id("buffer", {device, size: 4, usage: 128 | 4});
            const inputs = await id("bindings", {layout: sampled});
            await call("bind", {builder: inputs, binding: 0, resource});
            await call("bind", {builder: inputs, binding: 1, resource: output});
            const reader = await id("begin_compute", {encoder});
            await call("set_pipeline", {pass: reader, pipeline: readPipeline});
            await call("set_group", {pass: reader, index: 0, group: await id("bind_group", {builder: inputs})});
            await call("dispatch", {pass: reader, x: 1});
            await id("end_pass", {pass: reader});
            await call("copy_texture_to_buffer", {encoder, texture, buffer});
            await call("copy_buffer", {encoder, source: output, destination: buffer, destinationOffset: 260, size: 4});
            await call("submit", {queue, commands: await id("finish", {encoder})});
            await call("map_buffer", {buffer});
            const pixels = view(await call("read_mapped", {buffer}));
            assert(pixels.getUint32(260, true) === bits, format + " sampled scatter");
            const expected = new Map([[0, 0x40000000], [65, 0x40400000], [128, 0x80000000],
                [129, 0x3f800000], [1, bits], [194, bits]]);
            for (let i = 0; i < 195; ++i) {
                const offset = Math.floor(i / 65) * 512 + (i % 65) * 4;
                assert(pixels.getUint32(offset, true) === (expected.get(i) ?? 0), format + " texel " + i);
            }
            await call("unmap_buffer", {buffer});
        }

        const shader = await id("shader_checked", setup, encode.encode(matrixShader));
        const messages = JSON.parse(decode.decode(await call("compilation_info", {shader})));
        assert(Array.isArray(messages) && !messages.some(item => item.type === "error"), "unexpected compilation error");
        const pipeline = await id("compute_pipeline_async", {device, shader});

        const a = await id("buffer", {device, size: 24, usage: 128 | 8});
        const b = await id("buffer", {device, size: 24, usage: 128 | 8});
        const out = await id("buffer", {device, size: 16, usage: 128 | 4});
        const stage = await id("buffer", {device, size: 16, usage: 1 | 8});
        await refuses(invoke("write_buffer", {queue: otherQueue, buffer: a}, floats([0])), /different devices/);
        await call("write_buffer", {queue, buffer: a}, floats([1.5, 2, -3, 4, 5, 6]));
        await call("write_buffer", {queue, buffer: b}, floats([2, -4, 8, 1, 0.5, -2]));

        const layout = await id("pipeline_group", {pipeline, index: 0});
        const builder = await id("bindings", {layout});
        for (const [binding, resource] of [a, b, out].entries()) await call("bind", {builder, binding, resource});
        const group = await id("bind_group", {builder});
        const encoder = await id("encoder", setup);
        const pass = await id("begin_compute", {encoder});
        await refuses(invoke("finish", {encoder}), /active pass/);
        await call("set_pipeline", {pass, pipeline});
        await call("set_group", {pass, index: 0, group});
        await call("dispatch", {pass, x: 1});
        assert(await id("end_pass", {pass}) === encoder, "pass lost ownership of encoder");
        await refuses(invoke("dispatch", {pass, x: 1}), /Stale or wrong-kind/);
        await call("copy_buffer", {encoder, source: out, destination: stage, size: 16});
        const commands = await id("finish", {encoder});
        await refuses(invoke("finish", {encoder}), /Stale or wrong-kind/);
        await call("submit", {queue, commands});
        await refuses(invoke("submit", {queue, commands}), /Stale or wrong-kind/);
        await call("submitted", {queue});

        // Simulate cancellation by the real loader: its onDiscard callback
        // must immediately undo a pending map, even while the GPU is busy.
        let discard;
        const canceled = invoke("map_buffer", {buffer: stage}, empty, {onDiscard: callback => { discard = callback; }});
        assert(typeof discard === "function", "map did not register cancellation");
        discard();
        await refuses(canceled, /map|abort|destroy/i);
        await call("map_buffer", {buffer: stage});
        const got = view(await call("read_mapped", {buffer: stage}));
        const expected = [17.5, 2, 51, -23];
        expected.forEach((value, index) => {
            assert(Math.abs(got.getFloat32(index * 4, true) - value) < 0.00001, "WebGPU host matrix result mismatch");
        });
        await refuses(invoke("map_buffer", {buffer: stage}), /already mapped/);
        await refuses(invoke("read_mapped", {buffer: stage, offset: 16, size: 4}), /out of bounds/);
        await call("unmap_buffer", {buffer: stage});
        await refuses(invoke("read_mapped", {buffer: stage}), /not mapped/);
        await call("release", {id: stage});
        assert(host.unsafeObject(stage) === undefined, "released handle still exposes raw GPU object");
        await refuses(invoke("map_buffer", {buffer: stage}), /Stale or wrong-kind/);

        // An intentional browser validation error outside any explicit scope
        // is delivered by WebGPU's real uncapturederror event bridge.
        const uncaptured = new Promise(resolve => rawDevice.addEventListener("uncapturederror", resolve, {once: true}));
        const invalid = await id("shader", setup, encode.encode("not valid WGSL;"));
        await call("compilation_info", {shader: invalid});
        await timed(uncaptured, "uncapturederror");
        const eventMessage = decode.decode(await call("uncaptured_error", setup));
        assert(eventMessage.length > 0, "missing uncaptured WebGPU validation error");
        await call("release", {id: invalid});

        const color = await id("texture", {device, width: 4, height: 4, usage: 1 | 4 | 16});
        const depth = await id("texture", {device, width: 4, height: 4, usage: 16, format: "depth24plus"});
        const graphics = await id("shader_checked", setup, encode.encode(`
            struct Vertex {
                @builtin(position) pos: vec4f,
                @location(0) color: vec4f,
            }
            @vertex fn vs(@builtin(vertex_index) n: u32) -> Vertex {
                let p = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
                let near = n < 3u;
                return Vertex(vec4f(p[n % 3u], select(0.75, 0.25, near), 1),
                    select(vec4f(0, 0, 1, 1), vec4f(1, 0, 0.5, 1), near));
            }
            @fragment fn fs(i: Vertex) -> @location(0) vec4f { return i.color; }
        `));
        const render = await id("render_pipeline_async", {device, shader: graphics, depth: "depth24plus"});
        const drawEncoder = await id("encoder", setup);
        const draw = await id("begin_render", {encoder: drawEncoder, target: color, depth});
        await call("set_pipeline", {pass: draw, pipeline: render});
        await call("draw", {pass: draw, vertices: 3});
        await call("draw", {pass: draw, vertices: 3, firstVertex: 3});
        await call("end_pass", {pass: draw});
        await call("submit", {queue, commands: await id("finish", {encoder: drawEncoder})});

        const readback = await id("readback", {device, texture: color});
        await call("map_buffer", {buffer: readback});
        const pixels = await call("read_mapped", {buffer: readback});
        function magenta(image, stride) {
            for (let y = 0; y < 4; y++) {
                for (let x = 0; x < 4; x++) {
                    const i = stride * y + 4 * x;
                    assert(image[i] === 255 && image[i + 1] === 0 && Math.abs(image[i + 2] - 128) <= 1
                        && image[i + 3] === 255, "wrong depth-rendered pixel " + x + "," + y + ": " + image.slice(i, i + 4));
                }
            }
        }
        magenta(pixels, 256);
        await call("unmap_buffer", {buffer: readback});

        // Linear radiance above one survives a half-float pass and is tone-mapped by the next (#2130).
        // The rgba8unorm control clamps it. Format 1 is the ID that the guest sends for rgba16float.
        const hdrShader = await id("shader_checked", setup, encode.encode(`
            @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                return vec4f(array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3))[i], 0, 1);
            }
            @fragment fn radiance() -> @location(0) vec4f { return vec4f(0.25, 2.0, 4.0, 1.0); }
            @group(0) @binding(0) var hdr: texture_2d<f32>;
            @fragment fn tonemap(@builtin(position) p: vec4f) -> @location(0) vec4f {
                let light = textureLoad(hdr, vec2i(p.xy), 0).rgb;
                return vec4f(light / (vec3f(1.0) + light), 1.0);
            }
        `));
        const tonemap = await id("render_pipeline_async", {device, shader: hdrShader, fragment: "tonemap"});
        const hdrLayout = await id("pipeline_group", {pipeline: tonemap, index: 0});
        for (const [format, expected] of [[0, [51, 128, 128, 255]], [1, [51, 170, 204, 255]]]) {
            const middle = await id("texture", {device, width: 1, height: 1, format, usage: 4 | 16});
            const scene = await id("render_pipeline_async", {device, shader: hdrShader, fragment: "radiance", format});
            const display = await id("texture", {device, width: 1, height: 1, usage: 1 | 16});
            const slots = await id("bindings", {layout: hdrLayout});
            await call("bind", {builder: slots, binding: 0, resource: await id("view", {texture: middle})});
            const source = await id("bind_group", {builder: slots});
            const passes = await id("encoder", setup);
            for (const [target, pipeline] of [[middle, scene], [display, tonemap]]) {
                const pass = await id("begin_render", {encoder: passes, target});
                await call("set_pipeline", {pass, pipeline});
                if (target === display) await call("set_group", {pass, index: 0, group: source});
                await call("draw", {pass, vertices: 3});
                await call("end_pass", {pass});
            }
            await call("submit", {queue, commands: await id("finish", {encoder: passes})});
            const result = await id("readback", {device, texture: display});
            await call("map_buffer", {buffer: result});
            const pixel = await call("read_mapped", {buffer: result});
            expected.forEach((value, i) => assert(Math.abs(pixel[i] - value) <= 1,
                "tone-mapped format " + format + ": got " + pixel.slice(0, 4) + ", expected " + expected));
            await call("unmap_buffer", {buffer: result});
        }
        for (const usage of [1 | 16, 2 | 4, 8]) {
            await refuses(invoke("texture", {device, width: 1, height: 1, format: 1, usage}), /rgba16float supports/);
        }
        await refuses(invoke("texture", {device, width: 1, height: 1, format: 1, usage: 4 | 16, sampleCount: 4}),
            /rgba16float supports/);
        const msaaHdr = await id("texture", {device, width: 1, height: 1, format: 1, usage: 16, sampleCount: 4});
        await call("release", {id: msaaHdr});
        const msaaDepth = await id("texture", {device, width: 1, height: 1, format: "depth24plus", usage: 16, sampleCount: 4});
        await call("release", {id: msaaDepth});

        await refuses(invoke("surface", {device, name: "missing"}), /Unknown canvas/);
        const surface = await id("surface", {device, name: "main", width: 4, height: 4, format: "bgra8unorm"});
        await refuses(invoke("surface", {device, name: "main"}), /live WebGPU surface/);
        assert(view(await call("present", {surface, texture: color})).getUint32(0, true) === 1,
            "canvas did not present");
        // Snapshot synchronously after presenting, before the browser
        // retires the WebGPU drawing buffer at a rendering update.
        const canvasReadback = document.createElement("canvas");
        canvasReadback.width = 4;
        canvasReadback.height = 4;
        const snapshot = canvasReadback.getContext("2d", {willReadFrequently: true});
        snapshot.drawImage(canvas, 0, 0);
        magenta(snapshot.getImageData(0, 0, 4, 4).data, 16);
        await call("surface_resize", {surface, width: 0, height: 0});
        assert(view(await call("present", {surface, texture: color})).getUint32(0, true) === 2,
            "zero-size canvas did not suspend");
        await call("release", {id: surface});
        assert(await id("surface", {device, name: "main", width: 4, height: 4}) > surface,
            "released canvas could not be configured again");

        rawDevice.destroy();
        await timed(rawDevice.lost, "device.lost");
        assert(decode.decode(await call("lost", setup)).length > 0, "device-lost message was discarded");
    } finally {
        host.dispose();
        canvas.remove();
    }
    await refuses(invoke("instance"), /closed/);
    return "WebGPU host compute, depth, canvas, validation, cancellation and ownership passed";
}
