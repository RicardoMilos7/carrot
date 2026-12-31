// Package-private host for the browser WebGPU backend. Embedded in GPU-enabled Carrot loaders.
const carrotWebGpuCanvases = new WeakMap();

export function createWebGpuHost(options = {}) {
    const gpu = options.gpu ?? globalThis.navigator?.gpu;
    const canvases = new Map(options.canvases instanceof Map
        ? options.canvases : Object.entries(options.canvases ?? {}));
    const owners = new Map();
    let next = 1;
    let closed = false;
    const maxBytes = 1 << 20;
    const maxOwners = 4096;
    const utf8 = new TextDecoder("utf-8", {fatal: true, ignoreBOM: true});
    const encoder = new TextEncoder();
    const empty = new Uint8Array(0);
    const featureNames = [
        "timestamp-query", "shader-f16", "depth-clip-control", "texture-compression-bc",
        "float32-filterable", "indirect-first-instance", "wgpu-ray-query",
        "texture-component-swizzle", "wgpu-ray-tracing-pipelines", "wgpu-ray-tracing-pipelines-indirect",
        "wgpu-ray-tracing-invocation-reorder", "wgpu-ray-hit-vertex-return", "subgroups",
        "wgpu-texture-binding-array", "wgpu-buffer-binding-array", "wgpu-pipeline-statistics-query",
        "wgpu-polygon-mode-line", "wgpu-polygon-mode-point", "wgpu-conservative-rasterization",
        "wgpu-clear-texture", "wgpu-multiview", "wgpu-shader-f64", "wgpu-shader-int64",
        "wgpu-timestamp-query-inside-encoders", "wgpu-timestamp-query-inside-passes",
        "wgpu-acceleration-structure-binding-array", "wgpu-memory-decoration-coherent",
        "wgpu-memory-decoration-volatile",
    ];
    const limitNames = [
        "maxBufferSize", "maxTextureDimension2D", "maxBindGroups", "maxStorageBufferBindingSize",
        "maxComputeWorkgroupsPerDimension", "maxComputeInvocationsPerWorkgroup",
        "maxTextureDimension1D", "maxTextureDimension3D", "maxTextureArrayLayers",
        "maxBindGroupsPlusVertexBuffers", "maxBindingsPerBindGroup",
        "maxDynamicUniformBuffersPerPipelineLayout", "maxDynamicStorageBuffersPerPipelineLayout",
        "maxSampledTexturesPerShaderStage", "maxSamplersPerShaderStage",
        "maxStorageBuffersPerShaderStage", "maxStorageTexturesPerShaderStage",
        "maxUniformBuffersPerShaderStage", "maxUniformBufferBindingSize", "minUniformBufferOffsetAlignment",
        "minStorageBufferOffsetAlignment", "maxVertexBuffers", "maxVertexAttributes",
        "maxVertexBufferArrayStride", "maxInterStageShaderVariables", "maxColorAttachments",
        "maxColorAttachmentBytesPerSample", "maxComputeWorkgroupStorageSize", "maxComputeWorkgroupSizeX",
        "maxComputeWorkgroupSizeY", "maxComputeWorkgroupSizeZ",
    ];
    const formats = [
        "rgba8unorm", "rgba16float", "bgra8unorm", "depth24plus", "depth24plus-stencil8",
        "r8unorm", "rg8unorm", "bc1-rgba-unorm", "r32uint", "r32float",
    ];
    const compares = [
        undefined, "never", "less", "equal", "less-equal", "greater", "not-equal", "greater-equal", "always",
    ];

    function uint(value, label, max = 0xffff_ffff) {
        if (!Number.isSafeInteger(value) || value < 0 || value > max) {
            throw new RangeError(`${label} is outside 0..${max}`);
        }
        return value;
    }
    function size(value, label) { return uint(value, label, Number.MAX_SAFE_INTEGER); }
    function choice(value, names, label) {
        const name = typeof value === "number" ? names[value] : value;
        if (typeof name !== "string" || !names.includes(name)) throw new TypeError(`Invalid ${label}`);
        return name;
    }
    function number(value, label) {
        if (!Number.isFinite(value)) throw new RangeError(`Invalid ${label}`);
        return value;
    }
    function u32(value) {
        const bytes = new Uint8Array(4);
        new DataView(bytes.buffer).setUint32(0, value, true);
        return bytes;
    }
    function u64(value) {
        const bytes = new Uint8Array(8);
        new DataView(bytes.buffer).setBigUint64(0, BigInt(value), true);
        return bytes;
    }
    function json(value) { return encoder.encode(JSON.stringify(value)); }
    function string(value) { return encoder.encode(value ?? ""); }
    function message(error) { return typeof error?.message === "string" ? error.message : String(error); }
    function frame(status, payload = empty) {
        if (payload.length >= maxBytes) throw new RangeError("WebGPU reply exceeds the 1 MiB transport limit");
        const response = new Uint8Array(1 + payload.length);
        response[0] = status;
        response.set(payload, 1);
        return response;
    }
    function errorFrame(error) {
        return frame(1, string(message(error).slice(0, 16384)));
    }
    function owner(id, ...kinds) {
        const record = owners.get(uint(id, "WebGPU handle"));
        if (!record || (kinds.length > 0 && !kinds.includes(record.kind))) {
            throw new TypeError(`Stale or wrong-kind WebGPU handle${kinds.length ? ` (expected ${kinds.join("/")})` : ""}`);
        }
        return record;
    }
    function onDevice(id, record, ...kinds) {
        const object = owner(id, ...kinds);
        if (object.device !== record.device) throw new TypeError("WebGPU handles belong to different devices");
        return object;
    }
    function canRegister() {
        if (closed) throw new Error("WebGPU session is closed");
        if (owners.size >= maxOwners || next > 0x7fff_ffff) throw new RangeError("WebGPU handle table is full");
    }
    function retain(kind, value, device, meta, context) {
        canRegister();
        const id = next++;
        owners.set(id, {id, kind, value, device, ...meta});
        context?.onDiscard(() => release(id));
        return id;
    }
    function add(kind, value, device, meta, context) {
        return u32(retain(kind, value, device, meta, context));
    }
    function release(id) {
        const record = owners.get(id);
        if (!record) return;
        owners.delete(id);
        if (record.kind === "buffer" && record.mapping) {
            record.mapping = undefined;
            try { record.value.unmap(); } catch { /* Lost or already unmapped. */ }
        }
        if (record.kind === "surface") {
            carrotWebGpuCanvases.delete(record.canvas);
            try { record.value.unconfigure(); } catch { /* Already detached. */ }
        }
        if (record.kind === "compute-pass" || record.kind === "render-pass") {
            // Discarding an unfinished pass discards the parent recording.
            release(record.parent.id);
        }
        // Do not destroy ordinary buffers/textures on release. A recorded or
        // submitted command may still hold the GPU's own reference to them.
    }
    function gpuDevice(id) {
        const record = owner(id, "device");
        if (record.device.lost) throw new Error(record.device.lost);
        return record.device;
    }
    function transferRange(record, usage, offset, count, label) {
        const {value, mapping} = record;
        if (!(value.usage & usage) || mapping) throw new TypeError(`${label} has incompatible copy usage or is mapped`);
        if (offset % 4 || count % 4 || offset > value.size || count > value.size - offset) {
            throw new RangeError(`${label} requires an aligned range within the buffer`);
        }
    }
    function activeEncoder(id) {
        const record = owner(id, "encoder");
        if (record.locked) throw new TypeError("Command encoder already has an active pass");
        return record;
    }
    function makePass(kind, parent, create, context) {
        canRegister();
        const pass = create(parent.value);
        parent.locked = true;
        return add(kind, pass, parent.device, {parent}, context);
    }
    function limit(obj, name) {
        const value = obj.limits?.[name] ?? 0;
        return Number.isSafeInteger(value) && value >= 0 ? value : 0;
    }
    function compilationInfo(shader) {
        shader.compilation ??= shader.value.getCompilationInfo().then(info => Array.from(info.messages, item => ({
            type: item.type, message: item.message.slice(0, 8192), lineNum: item.lineNum,
            linePos: item.linePos, offset: item.offset, length: item.length,
        })));
        return shader.compilation;
    }
    function span(mapping, offset, length) {
        if (!mapping?.bytes) throw new TypeError("Buffer is not mapped");
        offset = size(offset ?? 0, "mapped offset");
        const count = size(length ?? mapping.bytes.length - offset, "mapped size");
        if (offset > mapping.bytes.length || count > mapping.bytes.length - offset) {
            throw new RangeError("Mapped range is out of bounds");
        }
        return mapping.bytes.subarray(offset, offset + count);
    }
    function initializeDevice(device, adapter) {
        const state = {value: device, adapter, lost: "", errors: []};
        device.addEventListener("uncapturederror", event => {
            if (state.errors.length === 16) state.errors.shift();
            state.errors.push(message(event.error));
        });
        // Hosts can sleep indefinitely instead of polling the guest for device loss.
        // Settle state first and notify from the promise microtask, never inside a Wasm call.
        options.onDeviceLossWatch?.();
        void device.lost.then(info => {
            state.lost = info.message || `WebGPU device lost: ${info.reason}`;
            if (!closed) options.onDeviceLost?.();
        });
        return state;
    }
    function stageLayout(item) {
        const entry = {
            binding: uint(item.index, "layout binding"),
            visibility: uint(item.visibility, "binding visibility", 7),
        };
        switch (item.kind) {
            case 0: case 1: case 2: case 8: case 10:
                entry.buffer = {
                    type: item.kind === 1 || item.kind === 10 ? "storage"
                        : item.kind === 2 ? "read-only-storage" : "uniform",
                    hasDynamicOffset: item.kind === 8 || item.kind === 10,
                    minBindingSize: size(item.minSize ?? 0, "minimum binding size"),
                };
                break;
            case 3: case 7:
                entry.texture = {sampleType: item.kind === 7 ? "depth" : "float"};
                break;
            case 12:
                entry.texture = {sampleType: "uint"};
                break;
            case 13:
                entry.texture = {sampleType: "unfilterable-float"};
                break;
            case 4: case 5: case 6:
                entry.sampler = {type: ["filtering", "non-filtering", "comparison"][item.kind - 4]};
                break;
            case 9: case 14: case 15:
                if (entry.visibility !== 4) throw new TypeError("Storage textures are compute-only");
                entry.storageTexture = {access: "write-only", format: item.kind === 14 ? "r32uint" : item.kind === 15 ? "r32float" : "rgba8unorm"};
                break;
            default: throw new TypeError("Unknown bind group layout entry kind");
        }
        return entry;
    }
    function bindingEntry(record, req) {
        const resource = onDevice(req.resource, record, "buffer", "view", "sampler");
        const binding = uint(req.binding, "binding index");
        if (record.entries.has(binding)) throw new TypeError("Duplicate bind group entry");
        const storage = record.slots?.get(binding);
        if (Boolean(storage) !== (req.storage === true)) throw new TypeError("Expected the matching sampled or storage binding");
        if (resource.kind === "view" && resource.texture) {
            const texture = resource.texture;
            if (storage && (storage !== texture.format || !(texture.usage & 8))) {
                throw new TypeError("Storage texture format or usage does not match the layout");
            }
            if (!storage && !(texture.usage & 4)) throw new TypeError("Texture is not sampleable");
            if (record.views.has(texture) && (storage || record.views.get(texture))) {
                throw new TypeError("A texture cannot be sampled and written in one group");
            }
            record.views.set(texture, storage);
        }
        if (resource.kind !== "buffer") return {binding, resource: resource.value};
        const offset = size(req.offset ?? 0, "binding offset");
        const span = size(req.size ?? 0, "binding size");
        return {binding, resource: {buffer: resource.value, offset, size: span || undefined}};
    }
    function passTiming(req, record) {
        if (req.queries === undefined || req.queries === 0) return undefined;
        return {querySet: onDevice(req.queries, record, "query").value,
            beginningOfPassWriteIndex: uint(req.first, "first query"),
            endOfPassWriteIndex: uint(req.last, "last query")};
    }

    function dispatch(req, bytes, context) {
        switch (req.op) {
            case "instance": {
                if (![undefined, 0, 5, "Auto", "WebGPU"].includes(req.backend)) {
                    throw new Error("Only WebGPU and Auto are supported on the browser target");
                }
                if (!gpu) throw new Error("navigator.gpu is unavailable (WebGPU needs a supported browser and secure context)");
                return add("instance", gpu, undefined, undefined, context);
            }
            case "request_adapter": {
                owner(req.instance, "instance");
                const powerPreference = choice(req.power ?? 0, ["high-performance", "low-power"], "power preference");
                const forceFallbackAdapter = Boolean(req.fallback);
                canRegister();
                return (async () => {
                    let fallback = forceFallbackAdapter;
                    let value = await gpu.requestAdapter({powerPreference, forceFallbackAdapter});
                    if (!value && !fallback) {
                        fallback = true;
                        value = await gpu.requestAdapter({forceFallbackAdapter: true});
                    }
                    if (!value) throw new Error(forceFallbackAdapter
                        ? "No fallback WebGPU adapter is available" : "No WebGPU adapter is available");
                    if (fallback && (value.info?.isFallbackAdapter ?? value.isFallbackAdapter) === false) {
                        throw new Error("The browser did not provide a fallback WebGPU adapter");
                    }
                    return add("adapter", value, undefined, {fallback}, context);
                })();
            }
            case "request_device": {
                const adapter = owner(req.adapter, "adapter");
                const required = uint(req.required ?? 0, "feature flags", 0xFFFFFFFF);
                const requiredFeatures = featureNames.filter((_, i) => required & (1 << i));
                const maxBufferSize = size(req.maxBufferSize ?? 0, "maximum buffer size");
                if (maxBufferSize > limit(adapter.value, "maxBufferSize")) {
                    throw new RangeError("Requested maximum buffer size exceeds WebGPU adapter limits");
                }
                const requiredLimits = maxBufferSize ? {maxBufferSize} : undefined;
                canRegister();
                return adapter.value.requestDevice({requiredFeatures, requiredLimits}).then(value => {
                    try {
                        canRegister();
                        const state = initializeDevice(value, adapter);
                        const id = retain("device", value, state);
                        context?.onDiscard(() => {
                            release(id);
                            value.destroy();
                        });
                        return u32(id);
                    } catch (error) {
                        value.destroy();
                        throw error;
                    }
                });
            }
            case "release": release(uint(req.id, "WebGPU handle")); return empty;
            case "queue": {
                const device = gpuDevice(req.device);
                return add("queue", device.value.queue, device, undefined, context);
            }
            case "info": case "name": case "software": {
                const obj = owner(req.id, "adapter", "device");
                const adapter = obj.kind === "device" ? obj.device.adapter : obj;
                const {vendor = "", architecture = "", device = "", description = "", isFallbackAdapter} =
                    adapter.value.info ?? adapter.value;
                const name = description || [vendor, architecture, device].filter(Boolean).join(" ") || "WebGPU";
                const software = isFallbackAdapter ?? adapter.fallback;
                if (req.op === "name") return string(name);
                if (req.op === "software") return u32(software ? 1 : 0);
                return json({name, backend: 5, software, vendor, architecture, device, description});
            }
            case "features": {
                const value = owner(req.id, "adapter", "device").value;
                return u32(featureNames.reduce((mask, name, i) => mask | (value.features.has(name) ? 1 << i : 0), 0));
            }
            case "limits": {
                const value = owner(req.id, "adapter", "device").value;
                return json(Object.fromEntries(limitNames.map(name => [name, limit(value, name)])));
            }
            case "limit": {
                const value = owner(req.id, "adapter", "device").value;
                const field = uint(req.field, "limit index", 6);
                return u64(limit(value, field === 6 ? "minUniformBufferOffsetAlignment" : limitNames[field]));
            }
            case "resource_limits": {
                const value = owner(req.id, "adapter", "device").value;
                const names = limitNames.slice(6);
                const bytes = new Uint8Array(names.length * 8);
                const view = new DataView(bytes.buffer);
                names.forEach((name, i) => view.setBigUint64(i * 8, BigInt(limit(value, name)), true));
                return bytes;
            }
            case "health": gpuDevice(req.device); return empty;
            case "push_scope": gpuDevice(req.device).value.pushErrorScope("validation"); return empty;
            case "pop_scope": return gpuDevice(req.device).value.popErrorScope().then(error => string(error?.message));
            case "lost": case "lost_message": return string(owner(req.device, "device").device.lost);
            case "uncaptured_error": return string(owner(req.device, "device").device.errors.shift());
            case "buffer": {
                const device = gpuDevice(req.device);
                const count = size(req.size, "buffer size");
                if (count === 0 || count % 4 !== 0 || count > limit(device.value, "maxBufferSize")) {
                    throw new RangeError("Buffer size must be a nonzero multiple of four within maxBufferSize");
                }
                const usage = uint(req.usage, "buffer usage", 1023);
                if (usage === 0 || (usage & 1 && usage & ~9) || (usage & 2 && usage & ~6)) {
                    throw new TypeError("Invalid buffer usage for WebGPU mapping or staging");
                }
                canRegister();
                return add("buffer", device.value.createBuffer({size: count, usage}), device, undefined, context);
            }
            case "write_buffer": {
                const queue = owner(req.queue, "queue");
                const buffer = onDevice(req.buffer, queue, "buffer");
                const offset = size(req.offset ?? 0, "buffer offset");
                transferRange(buffer, 8, offset, bytes.length, "Buffer write");
                queue.value.writeBuffer(buffer.value, offset, bytes);
                return empty;
            }
            case "map_buffer": {
                const buffer = owner(req.buffer, "buffer");
                if (buffer.mapping) throw new TypeError("Buffer is already mapped or mapping");
                const offset = size(req.offset ?? 0, "map offset");
                const count = size(req.size ?? buffer.value.size - offset, "map size");
                if (offset % 8 || count % 4 || count > buffer.value.size - offset) {
                    throw new RangeError("Buffer mapping requires an aligned range within the buffer");
                }
                const write = Boolean(req.write);
                if (!(buffer.value.usage & (write ? 2 : 1))) throw new TypeError("Buffer does not support requested map mode");
                const mapping = {write, bytes: undefined};
                buffer.mapping = mapping;
                function clear() {
                    if (buffer.mapping !== mapping) return;
                    buffer.mapping = undefined;
                    try { buffer.value.unmap(); } catch { /* Lost or already unmapped. */ }
                }
                context?.onDiscard(clear);
                return (async () => {
                    try {
                        await buffer.value.mapAsync(write ? 2 : 1, offset, count);
                        if (buffer.mapping !== mapping || closed) throw new Error("WebGPU buffer mapping was discarded");
                        mapping.bytes = new Uint8Array(buffer.value.getMappedRange(offset, count));
                        return empty;
                    } catch (error) {
                        clear();
                        throw error;
                    }
                })();
            }
            case "read_mapped": {
                const {mapping} = owner(req.buffer, "buffer");
                return span(mapping, req.offset, req.size);
            }
            case "write_mapped": {
                const {mapping} = owner(req.buffer, "buffer");
                if (!mapping?.write) throw new TypeError("Buffer is not mapped for writing");
                span(mapping, req.offset, bytes.length).set(bytes);
                return empty;
            }
            case "unmap_buffer": {
                const buffer = owner(req.buffer, "buffer");
                if (!buffer.mapping?.bytes) throw new TypeError("Buffer is not mapped");
                buffer.value.unmap();
                buffer.mapping = undefined;
                return empty;
            }
            case "submitted": return owner(req.queue, "queue").value.onSubmittedWorkDone().then(() => empty);
            case "shader": case "shader_checked": {
                const device = gpuDevice(req.device);
                const code = bytes.length > 0 ? utf8.decode(bytes) : req.source;
                if (typeof code !== "string" || !code) throw new TypeError("WGSL source is empty");
                canRegister();
                const value = device.value.createShaderModule({code});
                if (req.op === "shader_checked") {
                    const meta = {value};
                    return compilationInfo(meta).then(info => {
                        const errors = info.filter(item => item.type === "error");
                        if (errors.length) throw new TypeError(errors.map(
                            item => `WGSL ${item.lineNum}:${item.linePos}: ${item.message}`).join("\n"));
                        return add("shader", value, device, {compilation: meta.compilation}, context);
                    });
                }
                return add("shader", value, device, undefined, context);
            }
            case "compilation_info": return compilationInfo(owner(req.shader, "shader")).then(json);
            case "bind_group_layout": {
                const device = gpuDevice(req.device);
                const entries = req.bindings.map(stageLayout);
                const slots = new Map(entries.filter(e => e.storageTexture).map(e => [e.binding, e.storageTexture.format]));
                if (slots.size > 1 || slots.size && !device.value.limits.maxStorageTexturesPerShaderStage) {
                    throw new TypeError("Expected one supported compute storage texture");
                }
                return add("bind-group-layout", device.value.createBindGroupLayout({entries}), device, {slots}, context);
            }
            case "pipeline_layout": {
                const device = gpuDevice(req.device);
                const groups = req.layouts.map(id => onDevice(id, {device}, "bind-group-layout"));
                if (groups.filter(g => g.slots?.size).length > 1) throw new TypeError("Only one writable texture per pipeline");
                return add("pipeline-layout", device.value.createPipelineLayout({
                    bindGroupLayouts: groups.map(group => group.value),
                }), device, {groups}, context);
            }
            case "bindings": {
                const layout = owner(req.layout, "bind-group-layout");
                return add("bindings", layout.value, layout.device, {entries: new Map(), views: new Map(), slots: layout.slots}, context);
            }
            case "bind": {
                const builder = owner(req.builder, "bindings");
                const entry = bindingEntry(builder, req);
                builder.entries.set(entry.binding, entry);
                return empty;
            }
            case "bind_group": {
                const builder = owner(req.builder, "bindings");
                const value = builder.device.value.createBindGroup({
                    layout: builder.value, entries: Array.from(builder.entries.values()),
                });
                return add("bind-group", value, builder.device, undefined, context);
            }
            case "compute_pipeline": case "compute_pipeline_async": {
                const device = gpuDevice(req.device);
                const shader = onDevice(req.shader, {device}, "shader");
                const spec = req.layout ? onDevice(req.layout, {device}, "pipeline-layout") : undefined;
                const layout = spec?.value ?? "auto";
                const desc = {layout, compute: {module: shader.value, entryPoint: req.entry ?? "main"}};
                if (req.op === "compute_pipeline_async") {
                    return device.value.createComputePipelineAsync(desc)
                        .then(value => add("compute-pipeline", value, device, {groups: spec?.groups}, context));
                }
                return add("compute-pipeline", device.value.createComputePipeline(desc), device, {groups: spec?.groups}, context);
            }
            case "pipeline_group": {
                const pipeline = owner(req.pipeline, "compute-pipeline", "render-pipeline");
                return add("bind-group-layout", pipeline.value.getBindGroupLayout(uint(req.index, "group index")),
                    pipeline.device, {slots: pipeline.groups?.[req.index]?.slots}, context);
            }
            case "encoder": {
                const device = gpuDevice(req.device);
                return add("encoder", device.value.createCommandEncoder(), device, {locked: false}, context);
            }
            case "clear_buffer": {
                const cmd = activeEncoder(req.encoder);
                const buffer = onDevice(req.buffer, cmd, "buffer");
                const offset = size(req.offset ?? 0, "clear offset");
                const count = req.size ? size(req.size, "clear size") : buffer.value.size - offset;
                transferRange(buffer, 8, offset, count, "Buffer clear");
                cmd.value.clearBuffer(buffer.value, offset, count);
                return empty;
            }
            case "copy_buffer": {
                const cmd = activeEncoder(req.encoder);
                const source = onDevice(req.source, cmd, "buffer");
                const destination = onDevice(req.destination, cmd, "buffer");
                const sourceOffset = size(req.sourceOffset ?? 0, "source offset");
                const destinationOffset = size(req.destinationOffset ?? 0, "destination offset");
                const count = size(req.size, "copy size");
                transferRange(source, 4, sourceOffset, count, "Buffer copy source");
                transferRange(destination, 8, destinationOffset, count, "Buffer copy destination");
                if (source.value === destination.value) throw new TypeError("Buffer copy cannot read and write the same buffer");
                cmd.value.copyBufferToBuffer(source.value, sourceOffset, destination.value, destinationOffset, count);
                return empty;
            }
            case "finish": {
                const cmd = activeEncoder(req.encoder);
                const result = add("commands", cmd.value.finish(), cmd.device, undefined, context);
                release(cmd.id);
                return result;
            }
            case "submit": {
                const queue = owner(req.queue, "queue");
                const commands = onDevice(req.commands, queue, "commands");
                queue.value.submit([commands.value]);
                release(commands.id);
                return empty;
            }
            case "begin_compute": {
                const cmd = activeEncoder(req.encoder);
                return makePass("compute-pass", cmd,
                    value => value.beginComputePass({timestampWrites: passTiming(req, cmd)}), context);
            }
            case "set_pipeline": {
                const pass = owner(req.pass, "compute-pass", "render-pass");
                const pipeline = onDevice(req.pipeline, pass, pass.kind === "compute-pass" ? "compute-pipeline" : "render-pipeline");
                pass.value.setPipeline(pipeline.value);
                return empty;
            }
            case "set_group": {
                const pass = owner(req.pass, "compute-pass", "render-pass");
                const group = onDevice(req.group, pass, "bind-group");
                pass.value.setBindGroup(uint(req.index, "bind group index"), group.value, req.offsets ?? []);
                return empty;
            }
            case "dispatch": {
                const pass = owner(req.pass, "compute-pass");
                pass.value.dispatchWorkgroups(uint(req.x, "workgroup x"), uint(req.y ?? 1, "workgroup y"),
                    uint(req.z ?? 1, "workgroup z"));
                return empty;
            }
            case "indirect": case "dispatch_indirect": {
                const pass = req.op === "dispatch_indirect"
                    ? owner(req.pass, "compute-pass") : owner(req.pass, "compute-pass", "render-pass");
                const buffer = onDevice(req.buffer, pass, "buffer");
                const offset = size(req.offset ?? 0, "indirect offset");
                if (pass.kind === "compute-pass") pass.value.dispatchWorkgroupsIndirect(buffer.value, offset);
                else if (req.indexed) pass.value.drawIndexedIndirect(buffer.value, offset);
                else pass.value.drawIndirect(buffer.value, offset);
                return empty;
            }
            case "end_pass": {
                const pass = owner(req.pass, "compute-pass", "render-pass");
                pass.value.end();
                owners.delete(pass.id);
                pass.parent.locked = false;
                // The guest receives ownership of the same handle back on end.
                context?.onDiscard(() => release(pass.parent.id));
                return u32(pass.parent.id);
            }
            case "timestamp_queries": {
                const device = gpuDevice(req.device);
                return add("query", device.value.createQuerySet({type: "timestamp", count: uint(req.count, "query count")}),
                    device, undefined, context);
            }
            case "resolve_timestamps": {
                const cmd = activeEncoder(req.encoder);
                const query = onDevice(req.queries, cmd, "query");
                const buffer = onDevice(req.buffer, cmd, "buffer");
                cmd.value.resolveQuerySet(query.value, uint(req.first, "first query"), uint(req.count, "query count"),
                    buffer.value, size(req.offset ?? 0, "resolve offset"));
                return empty;
            }
            default: return renderDispatch(req, bytes, context);
        }
    }

    const vertexFormats = [
        "float32", "float32x2", "float32x3", "float32x4", "unorm8x4", "uint32", "sint32",
        "uint8", "uint8x2", "uint8x4", "sint8", "sint8x2", "sint8x4", "unorm8", "unorm8x2",
        "snorm8", "snorm8x2", "snorm8x4", "uint16", "uint16x2", "uint16x4",
        "sint16", "sint16x2", "sint16x4", "unorm16", "unorm16x2", "unorm16x4",
        "snorm16", "snorm16x2", "snorm16x4", "float16", "float16x2", "float16x4",
        "uint32x2", "uint32x3", "uint32x4", "sint32x2", "sint32x3", "sint32x4",
        "unorm10-10-10-2", "unorm8x4-bgra",
    ];
    const blendFactors = [
        undefined, "zero", "one", "src", "one-minus-src", "src-alpha", "one-minus-src-alpha",
        "dst", "one-minus-dst", "dst-alpha", "one-minus-dst-alpha", "src-alpha-saturated", "constant",
        "one-minus-constant",
    ];
    const blendOps = [undefined, "add", "subtract", "reverse-subtract", "min", "max"];
    const canvasFormats = [undefined, "bgra8unorm", "rgba8unorm"];
    const canvasAlpha = ["opaque", "opaque", "premultiplied"];
    const addressModes = ["clamp-to-edge", "repeat", "mirror-repeat"];
    const filters = ["nearest", "linear"];

    function blendComponent([src, dst, op]) {
        return {srcFactor: choice(src, blendFactors, "blend source factor"),
            dstFactor: choice(dst, blendFactors, "blend destination factor"),
            operation: choice(op, blendOps, "blend operation")};
    }
    function renderDescriptor(req, device) {
        const shader = onDevice(req.shader, {device}, "shader");
        const layout = req.layout ? onDevice(req.layout, {device}, "pipeline-layout").value : "auto";
        const buffers = (req.streams ?? []).map(stream => ({
            arrayStride: size(stream.stride, "vertex stride"), stepMode: stream.perInstance ? "instance" : "vertex",
            attributes: stream.attributes.map(attr => ({
                shaderLocation: uint(attr.location, "vertex location"), offset: size(attr.offset, "vertex offset"),
                format: choice(attr.format, vertexFormats, "vertex format"),
            })),
        }));
        const primitive = {
            topology: choice(req.topology ?? 4,
                [undefined, "point-list", "line-list", "line-strip", "triangle-list", "triangle-strip"], "topology"),
            cullMode: choice(req.cull ?? 1, [undefined, "none", "front", "back"], "cull mode"),
        };
        if (req.stripIndex) primitive.stripIndexFormat = choice(req.stripIndex, [undefined, "uint16", "uint32"], "strip index format");
        const desc = {
            layout, primitive, vertex: {module: shader.value, entryPoint: req.vertex ?? "vs", buffers},
            multisample: {count: uint(req.sampleCount ?? 1, "sample count"), alphaToCoverageEnabled: Boolean(req.alphaToCoverage)},
        };
        if (!req.depthOnly && req.fragment !== null) {
            let blend;
            if (req.color?.enabled) blend = {color: blendComponent(req.color.rgb), alpha: blendComponent(req.color.alpha)};
            else if (req.blend) {
                if (![1, 2].includes(req.blend)) throw new TypeError("Invalid source-over blend mode");
                const premul = {srcFactor: "one", dstFactor: "one-minus-src-alpha", operation: "add"};
                blend = {color: {...premul, srcFactor: req.blend === 2 ? "src-alpha" : "one"}, alpha: premul};
            }
            const color = {format: choice(req.format ?? 0, formats, "render format"),
                writeMask: uint(req.color?.mask ?? 15, "color write mask", 15), blend};
            desc.fragment = {module: shader.value, entryPoint: req.fragment ?? "fs", targets: [color]};
        }
        if (req.depth) {
            const depthStencil = {
                format: choice(req.depth, formats, "depth format"), depthWriteEnabled: Boolean(req.depthWrite ?? true),
                depthCompare: choice(req.compare ?? 4, compares, "depth comparison"),
                depthBias: number(req.depthBias ?? 0, "depth bias"),
                depthBiasSlopeScale: number(req.depthBiasSlopeScale ?? 0, "depth bias slope scale"),
            };
            if (req.stencil) {
                if (![1, 2].includes(req.stencil)) throw new TypeError("Unknown stencil mode");
                const face = req.stencil === 1 ? {compare: "always", passOp: "replace"}
                    : {compare: "equal", passOp: "keep"};
                depthStencil.stencilFront = face;
                depthStencil.stencilBack = face;
                depthStencil.stencilWriteMask = req.stencil === 1 ? 0xff : 0;
            }
            desc.depthStencil = depthStencil;
        }
        return desc;
    }
    function rgba(packed, straight) {
        const v = uint(packed ?? 0, "clear color");
        const a = (v & 255) / 255;
        const alphaScale = straight ? 1 : a;
        return {r: (v >>> 24) / 255 * alphaScale, g: ((v >>> 16) & 255) / 255 * alphaScale,
            b: ((v >>> 8) & 255) / 255 * alphaScale, a};
    }
    function texelBytes(format) {
        if (format === "r8unorm") return 1;
        if (format === "rg8unorm") return 2;
        if (format === "rgba8unorm" || format === "bgra8unorm"
            || format === "r32uint" || format === "r32float") return 4;
        throw new TypeError("Copy requires an uncompressed 8-bit color, R32Uint or R32Float texture");
    }
    function textureExtent(req, texture) {
        const level = uint(req.level ?? 0, "mip level");
        if (level >= texture.mipLevelCount) throw new RangeError("Texture mip level is out of bounds");
        const maxWidth = Math.max(1, Math.floor(texture.width / 2 ** level));
        const maxHeight = Math.max(1, Math.floor(texture.height / 2 ** level));
        const x = uint(req.x ?? 0, "texture x");
        const y = uint(req.y ?? 0, "texture y");
        const width = uint(req.width ?? maxWidth - x, "copy width");
        const height = uint(req.height ?? maxHeight - y, "copy height");
        if (!width || !height || width > maxWidth - x || height > maxHeight - y) {
            throw new RangeError("Texture copy is outside the mip extent");
        }
        return {image: {texture, mipLevel: level, origin: {x, y}}, extent: {width, height}};
    }
    function alignedRow(width) { return Math.ceil(width / 256) * 256; }
    function copyLayout(req, texture, width, height, pitch, bufferSize, alignment) {
        const row = width * texelBytes(texture.format);
        const offset = size(req.offset ?? 0, "texel offset");
        const bytesPerRow = uint(req.bytesPerRow ?? pitch(row), "row pitch");
        if (offset > bufferSize || offset % texelBytes(texture.format) || bytesPerRow < row
            || bytesPerRow % alignment || (height - 1) * bytesPerRow + row > bufferSize - offset) {
            throw new RangeError("Texture copy requires compatible row pitch and enough bytes");
        }
        return {offset, bytesPerRow};
    }
    function surfaceDimensions(surface, width, height) {
        width = uint(width, "canvas width", limit(surface.device.value, "maxTextureDimension2D"));
        height = uint(height, "canvas height", limit(surface.device.value, "maxTextureDimension2D"));
        surface.width = width;
        surface.height = height;
        surface.canvas.width = width;
        surface.canvas.height = height;
        if (!width || !height) surface.value.unconfigure();
        else surface.value.configure({device: surface.device.value, format: surface.format, alphaMode: surface.alpha,
            usage: 16 | 2});
    }
    function surfaceSettings(surface) {
        const values = [surface.width, surface.height, canvasFormats.indexOf(surface.format), 1,
            surface.alpha === "opaque" ? 1 : 2, 0];
        const bytes = new Uint8Array(4 * values.length);
        const view = new DataView(bytes.buffer);
        values.forEach((value, i) => view.setUint32(4 * i, value, true));
        return bytes;
    }
    function surfacePresent(surface, texture) {
        if (!surface.width || !surface.height) return u32(2);
        // A canvas layout/size change belongs to its owner. Refuse an inconsistent texture.
        if (surface.canvas.width !== surface.width || surface.canvas.height !== surface.height) {
            throw new RangeError("Canvas size changed; call surface resize before presenting");
        }
        const source = texture.value;
        if (surface.width !== source.width || surface.height !== source.height || texture.straight
            || !["rgba8unorm", "bgra8unorm"].includes(source.format) || source.sampleCount !== 1
            || !(source.usage & 16) || !(source.usage & 4)) {
            throw new TypeError("Present requires a matching-size sampleable premultiplied color render target");
        }
        const device = surface.device.value;
        const cmd = device.createCommandEncoder();
        const current = surface.value.getCurrentTexture();
        if (current.format === source.format && (source.usage & 1)) {
            cmd.copyTextureToTexture({texture: source}, {texture: current},
                {width: source.width, height: source.height});
        } else {
            // Different channel orders are normalized by textureLoad; no readback or resampling.
            if (!surface.blit) {
                const module = device.createShaderModule({code: `
                    @group(0) @binding(0) var source: texture_2d<f32>;
                    @vertex fn vs(@builtin(vertex_index) n: u32) -> @builtin(position) vec4<f32> {
                        let p = array(vec2(-1.0, -1.0), vec2(3.0, -1.0), vec2(-1.0, 3.0));
                        return vec4(p[n], 0.0, 1.0);
                    }
                    @fragment fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
                        return textureLoad(source, vec2<i32>(p.xy), 0);
                    }
                `});
                surface.blit = device.createRenderPipeline({layout: "auto", vertex: {module, entryPoint: "vs"},
                    fragment: {module, entryPoint: "fs", targets: [{format: current.format}]}});
                surface.blitLayout = surface.blit.getBindGroupLayout(0);
            }
            if (surface.lastSource?.deref() !== source) {
                surface.lastSource = new WeakRef(source);
                surface.blitGroup = device.createBindGroup({layout: surface.blitLayout,
                    entries: [{binding: 0, resource: source.createView()}]});
            }
            const pass = cmd.beginRenderPass({colorAttachments: [{view: current.createView(), loadOp: "clear",
                storeOp: "store", clearValue: {r: 0, g: 0, b: 0, a: 0}}]});
            pass.setPipeline(surface.blit);
            pass.setBindGroup(0, surface.blitGroup);
            pass.draw(3);
            pass.end();
        }
        device.queue.submit([cmd.finish()]);
        return u32(1);
    }

    // Radish's ordered quad batches use the same WGSL and instance format as the native provider.
    // Upload at most one bounded packet at a time; presentation remains entirely on the GPU.
    function quadPaint(req, bytes) {
        const device = gpuDevice(req.device);
        const gpu = device.value;
        const target = onDevice(req.target, {device}, "texture");
        const tex = target.value;
        if (target.straight || tex.format !== "rgba8unorm" || tex.sampleCount !== 1 || !(tex.usage & 16)) {
            throw new TypeError("Quad paint expects a single-sample premultiplied RGBA render target");
        }
        if (bytes.length > 4096 * 64 || bytes.length % 64 || !Array.isArray(req.runs)
            || req.runs.length > bytes.length / 64 || !Array.isArray(req.areas) || req.areas.length > 8) {
            throw new RangeError("Invalid browser quad packet");
        }
        const filter = choice(req.filter, ["nearest", "linear"], "quad filter");
        const blend = uint(req.blend, "quad blend", 1);
        const background = uint(req.background, "quad background");
        let done = 0;
        const runs = req.runs.map(([start, count, atlasId, lcd]) => {
            uint(lcd, "quad LCD colour");
            if (start !== done || !uint(count, "quad count", bytes.length / 64 - done)) {
                throw new RangeError("Quad runs must consecutively cover their vertices");
            }
            done += count;
            const atlas = onDevice(atlasId, {device}, "texture");
            if (atlas === target || atlas.value.sampleCount !== 1 || !(atlas.value.usage & 4)
                || !["rgba8unorm", "bgra8unorm"].includes(atlas.value.format)) {
                throw new TypeError("Quad atlas must be a distinct sampleable RGBA or BGRA texture");
            }
            return {start, count, atlas, lcd};
        });
        if (done * 64 !== bytes.length) throw new RangeError("Incomplete quad run table");
        const areas = req.areas.map(([x, y, w, h]) => {
            uint(x, "damage x", tex.width);
            uint(y, "damage y", tex.height);
            if (!uint(w, "damage width", tex.width - x) || !uint(h, "damage height", tex.height - y)) {
                throw new RangeError("Empty paint damage");
            }
            return [x, y, w, h];
        });

        const paint = device.quadPaint ??= {
            uniform: gpu.createBuffer({size: 16, usage: 64 | 8}),
            vertices: undefined, capacity: 0, samplers: new Map(), pipelines: new Map(),
        };
        // Pack viewport floats and the RGBA word without viewing them through one numerical type.
        const uniforms = new ArrayBuffer(16);
        const data = new DataView(uniforms);
        data.setFloat32(0, tex.width, true);
        data.setFloat32(4, tex.height, true);
        data.setUint32(8, background, true);
        gpu.queue.writeBuffer(paint.uniform, 0, uniforms);
        if (bytes.length > paint.capacity) {
            const capacity = Math.max(4096, 2 ** Math.ceil(Math.log2(bytes.length)));
            const fresh = gpu.createBuffer({size: capacity, usage: 32 | 8});
            paint.vertices?.destroy();
            paint.vertices = fresh;
            paint.capacity = capacity;
        }
        if (bytes.length) gpu.queue.writeBuffer(paint.vertices, 0, bytes);
        const alpha = (background & 255) / 255;
        const rgba = {r: ((background >>> 24) / 255) * alpha, g: (((background >>> 16) & 255) / 255) * alpha,
            b: (((background >>> 8) & 255) / 255) * alpha, a: alpha};
        const encoder = gpu.createCommandEncoder();
        const pass = encoder.beginRenderPass({colorAttachments: [{
            view: tex.createView(), loadOp: req.clear ? "clear" : "load", storeOp: "store", clearValue: rgba,
        }]});

        if (areas.length) {
            if (!paint.replace) {
                const module = gpu.createShaderModule({code: String(req.replaceShader)});
                paint.replace = gpu.createRenderPipeline({layout: "auto", vertex: {module, entryPoint: "vs"},
                    fragment: {module, entryPoint: "fs", targets: [{format: "rgba8unorm"}]}});
                paint.replaceGroup = gpu.createBindGroup({layout: paint.replace.getBindGroupLayout(0),
                    entries: [{binding: 0, resource: {buffer: paint.uniform}}]});
            }
            pass.setPipeline(paint.replace);
            pass.setBindGroup(0, paint.replaceGroup);
            for (const area of areas) {
                pass.setScissorRect(...area);
                pass.draw(3);
            }
            pass.setScissorRect(0, 0, tex.width, tex.height);
        }

        if (runs.length) {
            paint.module ??= gpu.createShaderModule({code: String(req.quadShader)});
            if (!paint.samplers.has(filter)) {
                paint.samplers.set(filter, gpu.createSampler({minFilter: filter, magFilter: filter}));
            }
            pass.setVertexBuffer(0, paint.vertices);
            const component = {operation: "add", srcFactor: "one", dstFactor: blend ? "one" : "one-minus-src-alpha"};
            // LCD coverage: the blend constant is the text colour, and an opaque target keeps its alpha.
            const lcdBlend = {color: {operation: "add", srcFactor: "constant", dstFactor: "one-minus-src"},
                alpha: {operation: "add", srcFactor: "zero", dstFactor: "one"}};
            for (const {start, count, atlas, lcd} of runs) {
                const key = lcd ? 4 : (atlas.straight ? 1 : 0) + blend * 2;
                if (!paint.pipelines.has(key)) {
                    const pipeline = gpu.createRenderPipeline({layout: "auto", vertex: {
                        module: paint.module, entryPoint: "vs", buffers: [{arrayStride: 64, stepMode: "instance",
                            attributes: ["float32x4", "float32x4", "float32x4", "float32", "uint32", "uint32"]
                                .map((format, shaderLocation) => ({format, shaderLocation,
                                    offset: shaderLocation < 3 ? shaderLocation * 16 : 48 + (shaderLocation - 3) * 4}))}],
                    }, fragment: {module: paint.module, entryPoint: lcd ? "fs_lcd" : atlas.straight ? "fs" : "fs_premul",
                        targets: [{format: "rgba8unorm", blend: lcd ? lcdBlend : {color: component, alpha: component}}]}});
                    paint.pipelines.set(key, pipeline);
                }
                const pipeline = paint.pipelines.get(key);
                const groups = atlas.quadGroups ??= new Map();
                const groupKey = `${key}:${filter}`;
                if (!groups.has(groupKey)) {
                    groups.set(groupKey, gpu.createBindGroup({layout: pipeline.getBindGroupLayout(0), entries: [
                        {binding: 0, resource: {buffer: paint.uniform}},
                        {binding: 1, resource: atlas.value.createView()},
                        {binding: 2, resource: paint.samplers.get(filter)},
                    ]}));
                }
                pass.setPipeline(pipeline);
                pass.setBindGroup(0, groups.get(groupKey));
                if (lcd) {
                    pass.setBlendConstant({r: (lcd >>> 24) / 255, g: ((lcd >>> 16) & 255) / 255,
                        b: ((lcd >>> 8) & 255) / 255, a: 1});
                }
                pass.draw(6, count, 0, start);
            }
        }
        pass.end();
        gpu.queue.submit([encoder.finish()]);
        return empty;
    }

    function renderDispatch(req, bytes, context) {
        if (req.op === "quad_paint") return quadPaint(req, bytes);
        switch (req.op) {
            case "texture": {
                const device = gpuDevice(req.device);
                const bound = limit(device.value, "maxTextureDimension2D");
                const width = uint(req.width, "texture width", bound);
                const height = uint(req.height, "texture height", bound);
                const format = choice(req.format ?? 0, formats, "texture format");
                const usage = uint(req.usage, "texture usage", 31);
                const mipLevelCount = uint(req.mipCount ?? 1, "texture mip count");
                const sampleCount = uint(req.sampleCount ?? 1, "texture sample count");
                if (!width || !height || !usage || !mipLevelCount || mipLevelCount > 1 + Math.floor(Math.log2(Math.max(width, height)))
                    || ![1, 4].includes(sampleCount) || (sampleCount > 1 && (mipLevelCount !== 1 || !(usage & 16)))) {
                    throw new RangeError("Invalid texture extent, usage, mip or sample count");
                }
                // Render and sample only: the copy and readback paths handle 8-bit texels.
                if (format === "rgba16float" && ((usage & ~(4 | 16)) || mipLevelCount !== 1
                    || (sampleCount !== 1 && !(sampleCount === 4 && !(usage & 4))))) {
                    throw new TypeError("rgba16float supports render attachment, texture binding and four-sample color only");
                }
                if ((format === "r32uint" || format === "r32float")
                    && ((usage & ~(1 | 2 | 4 | 8)) || ((usage & 8) && (!(usage & 4)
                        || !device.value.limits.maxStorageTexturesPerShaderStage || width * height > 16777216
                        || width > 16384 || height > 16384)) || mipLevelCount !== 1 || sampleCount !== 1)) {
                    throw new TypeError("Invalid R32 texture usage, size or storage capability");
                }
                const value = device.value.createTexture({size: {width, height}, format, usage, mipLevelCount, sampleCount});
                return add("texture", value, device, {straight: req.alpha === 1 || req.alpha === "straight"}, context);
            }
            case "view": {
                const texture = owner(req.texture, "texture");
                if (!(texture.value.usage & (4 | 8 | 16))) throw new TypeError("Copy-only textures cannot be viewed");
                return add("view", texture.value.createView(), texture.device, {texture: texture.value}, context);
            }
            case "sampler": {
                const device = gpuDevice(req.device);
                const linear = req.linear ? 1 : 0;
                const desc = {
                    addressModeU: choice(req.addressU ?? 0, addressModes, "U wrap"),
                    addressModeV: choice(req.addressV ?? 0, addressModes, "V wrap"),
                    addressModeW: choice(req.addressW ?? 0, addressModes, "W wrap"),
                    minFilter: choice(req.min ?? linear, filters, "minification filter"),
                    magFilter: choice(req.mag ?? linear, filters, "magnification filter"),
                    mipmapFilter: choice(req.mip ?? linear, filters, "mipmap filter"),
                    lodMinClamp: number(req.lodMin ?? 0, "minimum sampler LOD"),
                    lodMaxClamp: number(req.lodMax ?? 32, "maximum sampler LOD"),
                    compare: req.compare ? choice(req.compare, compares, "sampler comparison") : undefined,
                    maxAnisotropy: uint(req.anisotropy ?? 1, "sampler anisotropy", 16),
                };
                if (desc.lodMinClamp < 0 || desc.lodMaxClamp < desc.lodMinClamp || desc.maxAnisotropy < 1
                    || desc.maxAnisotropy > 1 && [desc.minFilter, desc.magFilter, desc.mipmapFilter].includes("nearest")) {
                    throw new RangeError("Invalid sampler LOD or anisotropy");
                }
                return add("sampler", device.value.createSampler(desc), device, undefined, context);
            }
            case "write_texture": {
                const queue = req.queue ? owner(req.queue, "queue") : {device: gpuDevice(req.device)};
                const tex = onDevice(req.texture, queue, "texture");
                const {image, extent} = textureExtent(req, tex.value);
                if (!(tex.value.usage & 2)) throw new TypeError("Texture does not allow copy destination");
                const layout = copyLayout(req, tex.value, extent.width, extent.height, row => row, bytes.length, 1);
                (queue.value ?? queue.device.value.queue).writeTexture(image, bytes, layout, extent);
                return empty;
            }
            case "copy_texture_to_buffer": case "copy_buffer_to_texture": {
                const cmd = activeEncoder(req.encoder);
                const texture = onDevice(req.texture, cmd, "texture").value;
                const buffer = onDevice(req.buffer, cmd, "buffer");
                const {image, extent} = textureExtent(req, texture);
                const layout = copyLayout(req, texture, extent.width, extent.height, alignedRow, buffer.value.size, 256);
                const toBuffer = req.op === "copy_texture_to_buffer";
                if (buffer.mapping || !(texture.usage & (toBuffer ? 1 : 2)) || !(buffer.value.usage & (toBuffer ? 8 : 4))) {
                    throw new TypeError("Texture/buffer copy has incompatible usages");
                }
                const destination = {...layout, buffer: buffer.value};
                if (toBuffer) cmd.value.copyTextureToBuffer(image, destination, extent);
                else cmd.value.copyBufferToTexture(destination, image, extent);
                return empty;
            }
            case "copy_texture": {
                const cmd = activeEncoder(req.encoder);
                const source = onDevice(req.source, cmd, "texture").value;
                const destination = onDevice(req.destination, cmd, "texture").value;
                const {image, extent} = textureExtent(req, source);
                const dst = textureExtent({...extent, x: req.dstX, y: req.dstY, level: req.dstLevel}, destination).image;
                if (source.format !== destination.format || !(source.usage & 1) || !(destination.usage & 2)) {
                    throw new TypeError("Texture copy requires matching formats and copy usage");
                }
                cmd.value.copyTextureToTexture(image, dst, extent);
                return empty;
            }
            case "readback": {
                const device = gpuDevice(req.device);
                const texture = onDevice(req.texture, {device}, "texture").value;
                if (!(texture.usage & 1)) throw new TypeError("Texture does not allow copy source");
                const pitch = alignedRow(texture.width * texelBytes(texture.format));
                const size = pitch * texture.height;
                if (size > limit(device.value, "maxBufferSize")) throw new RangeError("Readback exceeds maxBufferSize");
                canRegister();
                const value = device.value.createBuffer({size, usage: 1 | 8});
                const cmd = device.value.createCommandEncoder();
                cmd.copyTextureToBuffer({texture}, {buffer: value, bytesPerRow: pitch}, {width: texture.width, height: texture.height});
                device.value.queue.submit([cmd.finish()]);
                return add("buffer", value, device, undefined, context);
            }
            case "render_pipeline": case "render_pipeline_async": {
                const device = gpuDevice(req.device);
                const desc = renderDescriptor(req, device);
                if (req.op === "render_pipeline_async") return device.value.createRenderPipelineAsync(desc)
                    .then(value => add("render-pipeline", value, device, undefined, context));
                return add("render-pipeline", device.value.createRenderPipeline(desc), device, undefined, context);
            }
            case "begin_render": {
                const cmd = activeEncoder(req.encoder);
                const desc = {colorAttachments: [], timestampWrites: passTiming(req, cmd)};
                if (req.target) {
                    const target = onDevice(req.target, cmd, "texture");
                    const resolve = req.resolve ? onDevice(req.resolve, cmd, "texture").value : undefined;
                    desc.colorAttachments.push({
                        view: target.value.createView({mipLevelCount: 1}), resolveTarget: resolve?.createView({mipLevelCount: 1}),
                        loadOp: req.load ? "load" : "clear", clearValue: rgba(req.clear, target.straight),
                        storeOp: req.discard ? "discard" : "store",
                    });
                }
                if (req.depth) {
                    const depth = onDevice(req.depth, cmd, "texture");
                    const depthStencilAttachment = {
                        view: depth.value.createView({mipLevelCount: 1}), depthLoadOp: req.depthLoad ? "load" : "clear",
                        depthClearValue: number(req.depthClear ?? 1, "depth clear value"),
                        depthStoreOp: req.depthDiscard || req.depthStore === "discard" ? "discard" : "store",
                    };
                    if (depth.value.format === "depth24plus-stencil8") Object.assign(depthStencilAttachment, {
                        stencilClearValue: uint(req.stencilClear ?? 0, "stencil clear value"),
                        stencilLoadOp: req.depthLoad ? "load" : "clear", stencilStoreOp: depthStencilAttachment.depthStoreOp,
                    });
                    desc.depthStencilAttachment = depthStencilAttachment;
                }
                if (!req.target && !req.depth) throw new TypeError("Render pass needs a color or depth attachment");
                return makePass("render-pass", cmd, value => value.beginRenderPass(desc), context);
            }
            case "vertex": case "index": {
                const pass = owner(req.pass, "render-pass");
                const buffer = onDevice(req.buffer, pass, "buffer");
                const offset = size(req.offset ?? 0, "vertex/index offset");
                const count = req.size ? size(req.size, "vertex/index size") : undefined;
                if (req.op === "vertex") pass.value.setVertexBuffer(uint(req.slot ?? 0, "vertex slot"), buffer.value, offset, count);
                else pass.value.setIndexBuffer(buffer.value, req.wide ? "uint32" : "uint16", offset, count);
                return empty;
            }
            case "draw": {
                const pass = owner(req.pass, "render-pass");
                pass.value.draw(uint(req.vertices, "vertices"), uint(req.instances ?? 1, "instances"),
                    uint(req.firstVertex ?? 0, "first vertex"), uint(req.firstInstance ?? 0, "first instance"));
                return empty;
            }
            case "draw_indexed": {
                const pass = owner(req.pass, "render-pass");
                const base = number(req.baseVertex ?? 0, "base vertex");
                if (!Number.isInteger(base) || base < -0x8000_0000 || base > 0x7fff_ffff) {
                    throw new RangeError("Base vertex is outside i32");
                }
                pass.value.drawIndexed(uint(req.indices, "indices"), uint(req.instances ?? 1, "instances"),
                    uint(req.firstIndex ?? 0, "first index"), base, uint(req.firstInstance ?? 0, "first instance"));
                return empty;
            }
            case "draw_indirect": case "draw_indexed_indirect": {
                const pass = owner(req.pass, "render-pass");
                const buffer = onDevice(req.buffer, pass, "buffer");
                const offset = size(req.offset ?? 0, "indirect offset");
                if (req.op === "draw_indirect") pass.value.drawIndirect(buffer.value, offset);
                else pass.value.drawIndexedIndirect(buffer.value, offset);
                return empty;
            }
            case "scissor": {
                const pass = owner(req.pass, "render-pass");
                pass.value.setScissorRect(uint(req.x, "scissor x"), uint(req.y, "scissor y"),
                    uint(req.width, "scissor width"), uint(req.height, "scissor height"));
                return empty;
            }
            case "viewport": {
                const pass = owner(req.pass, "render-pass");
                pass.value.setViewport(number(req.x, "viewport x"), number(req.y, "viewport y"),
                    number(req.width, "viewport width"), number(req.height, "viewport height"),
                    number(req.near ?? 0, "viewport near depth"), number(req.far ?? 1, "viewport far depth"));
                return empty;
            }
            case "stencil": owner(req.pass, "render-pass").value.setStencilReference(uint(req.value, "stencil reference")); return empty;
            case "blend_constant": {
                owner(req.pass, "render-pass").value.setBlendConstant({r: number(req.r, "blend red"),
                    g: number(req.g, "blend green"), b: number(req.b, "blend blue"), a: number(req.a, "blend alpha")});
                return empty;
            }
            case "surface": {
                const device = gpuDevice(req.device);
                const canvas = canvases.get(req.name);
                if (!canvas || typeof canvas.getContext !== "function") {
                    throw new TypeError("Unknown canvas; register it under options.webgpu.canvases");
                }
                if (carrotWebGpuCanvases.has(canvas)) throw new TypeError("Canvas already has a live WebGPU surface");
                const format = choice(req.format || gpu.getPreferredCanvasFormat(), canvasFormats, "canvas format");
                const alpha = choice(req.alpha ?? "opaque", canvasAlpha, "canvas alpha mode");
                const value = canvas.getContext("webgpu");
                if (!value) throw new Error("Could not obtain a WebGPU canvas context");
                canRegister();
                const id = retain("surface", value, device, {canvas, format, alpha});
                carrotWebGpuCanvases.set(canvas, id);
                try {
                    const surface = owner(id, "surface");
                    surfaceDimensions(surface, req.width ?? canvas.width, req.height ?? canvas.height);
                    context?.onDiscard(() => release(id));
                    return u32(id);
                } catch (error) {
                    release(id);
                    throw error;
                }
            }
            case "surface_settings": return surfaceSettings(owner(req.surface, "surface"));
            case "surface_resize": {
                const surface = owner(req.surface, "surface");
                if (req.device && gpuDevice(req.device) !== surface.device) {
                    throw new TypeError("Surface and resize device differ");
                }
                surfaceDimensions(surface, req.width, req.height);
                return empty;
            }
            case "surface_texture": {
                const surface = owner(req.surface, "surface");
                if (!surface.width || !surface.height) throw new Error("WebGPU surface is suspended");
                return add("texture", surface.value.getCurrentTexture(), surface.device, {straight: false}, context);
            }
            case "present": {
                const surface = owner(req.surface, "surface");
                if (req.device && gpuDevice(req.device) !== surface.device) {
                    throw new TypeError("Surface and presentation device differ");
                }
                return surfacePresent(surface, onDevice(req.texture, surface, "texture"));
            }
            default: throw new TypeError(`Unknown WebGPU operation: ${String(req.op)}`);
        }
    }

    function invoke(request, _objects, context) {
        try {
            if (closed) throw new Error("WebGPU session is closed");
            if (!(request instanceof Uint8Array) || request.length < 6 || request.length > maxBytes) {
                throw new TypeError("Invalid WebGPU packet size");
            }
            const n = new DataView(request.buffer, request.byteOffset, 4).getUint32(0, true);
            if (n < 2 || n > request.length - 4) throw new TypeError("Invalid WebGPU packet header size");
            const req = JSON.parse(utf8.decode(request.subarray(4, 4 + n)));
            if (!req || typeof req !== "object" || typeof req.op !== "string") throw new TypeError("Invalid WebGPU packet header");
            const result = dispatch(req, request.subarray(4 + n), context);
            return result instanceof Promise
                ? result.then(value => frame(0, value)).catch(errorFrame)
                : frame(0, result);
        } catch (error) {
            return errorFrame(error);
        }
    }

    function dispose() {
        if (closed) return;
        closed = true;
        const devices = new Set();
        for (const [id, record] of owners) {
            if (record.device) devices.add(record.device.value);
            release(id);
        }
        for (const device of devices) device.destroy();
    }

    return Object.freeze({invoke, dispose, unsafeObject: id => owners.get(id)?.value});
}
