// Package-private host for the browser WebGPU backend. Embedded in GPU-enabled Carrot loaders.
export function createWebGpuHost(options = {}) {
    const gpu = options.gpu ?? globalThis.navigator?.gpu;
    const canvases = new Map(options.canvases instanceof Map
        ? options.canvases : Object.entries(options.canvases ?? {}));
    const owners = new Map();
    const canvasOwners = new WeakMap();
    let next = 1;
    let closed = false;
    const maxBytes = 1 << 20;
    const maxOwners = 4096;
    const utf8 = new TextDecoder("utf-8", {fatal: true, ignoreBOM: true});
    const encoder = new TextEncoder();
    const empty = new Uint8Array(0);
    const featureNames = [
        "timestamp-query", "shader-f16", "depth-clip-control", "texture-compression-bc",
        "float32-filterable", "indirect-first-instance",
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
        "rgba8unorm", undefined, "bgra8unorm", "depth24plus", "depth24plus-stencil8",
        "r8unorm", "rg8unorm", "bc1-rgba-unorm",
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
            canvasOwners.delete(record.canvas);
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
        return shader.getCompilationInfo().then(info => Array.from(info.messages, item => ({
            type: item.type, message: item.message.slice(0, 8192), lineNum: item.lineNum,
            linePos: item.linePos, offset: item.offset, length: item.length,
        })));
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
        // The lost promise is informational; never re-enter guest code.
        void device.lost.then(info => {
            state.lost = info.message || `WebGPU device lost: ${info.reason}`;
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
            case 4: case 5: case 6:
                entry.sampler = {type: ["filtering", "non-filtering", "comparison"][item.kind - 4]};
                break;
            case 9:
                entry.storageTexture = {access: "write-only", format: "rgba8unorm"};
                break;
            default: throw new TypeError("Unknown bind group layout entry kind");
        }
        return entry;
    }
    function bindingEntry(record, req) {
        const resource = onDevice(req.resource, record, "buffer", "view", "sampler");
        const binding = uint(req.binding, "binding index");
        if (record.entries.has(binding)) throw new TypeError("Duplicate bind group entry");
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
                    let value = await gpu.requestAdapter({powerPreference, forceFallbackAdapter});
                    if (value === null && !forceFallbackAdapter) {
                        value = await gpu.requestAdapter({forceFallbackAdapter: true});
                    }
                    if (!value) throw new Error(forceFallbackAdapter
                        ? "No fallback WebGPU adapter is available" : "No WebGPU adapter is available");
                    return add("adapter", value, undefined, {fallback: forceFallbackAdapter}, context);
                })();
            }
            case "request_device": {
                const adapter = owner(req.adapter, "adapter");
                const required = uint(req.required ?? 0, "feature flags", 63);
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
            case "info": {
                const obj = owner(req.id, "adapter", "device");
                const adapter = obj.kind === "device" ? obj.device.adapter : obj;
                const {vendor = "", architecture = "", device = "", description = "", isFallbackAdapter} =
                    adapter.value.info ?? adapter.value;
                const name = description || [vendor, architecture, device].filter(Boolean).join(" ") || "WebGPU";
                return json({name, backend: 5, software: isFallbackAdapter ?? adapter.fallback,
                    vendor, architecture, device, description});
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
                const name = limitNames[uint(req.field, "limit index", limitNames.length - 1)];
                return u64(limit(value, name));
            }
            case "push_scope": gpuDevice(req.device).value.pushErrorScope("validation"); return empty;
            case "pop_scope": return gpuDevice(req.device).value.popErrorScope().then(error => string(error?.message));
            case "lost": return string(owner(req.device, "device").device.lost);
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
                if (!(buffer.value.usage & 8) || buffer.mapping) throw new TypeError("Buffer is not available for a copy write");
                if (offset % 4 || bytes.length % 4 || bytes.length > buffer.value.size - offset) {
                    throw new RangeError("Buffer write requires a four-byte aligned range within the buffer");
                }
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
                    return compilationInfo(value).then(info => {
                        const errors = info.filter(item => item.type === "error");
                        if (errors.length) throw new TypeError(errors.map(
                            item => `WGSL ${item.lineNum}:${item.linePos}: ${item.message}`).join("\n"));
                        return add("shader", value, device, undefined, context);
                    });
                }
                return add("shader", value, device, undefined, context);
            }
            case "compilation_info": return compilationInfo(owner(req.shader, "shader").value).then(json);
            case "bind_group_layout": {
                const device = gpuDevice(req.device);
                return add("bind-group-layout", device.value.createBindGroupLayout({
                    entries: req.bindings.map(stageLayout),
                }), device, undefined, context);
            }
            case "pipeline_layout": {
                const device = gpuDevice(req.device);
                return add("pipeline-layout", device.value.createPipelineLayout({
                    bindGroupLayouts: req.layouts.map(id => onDevice(id, {device}, "bind-group-layout").value),
                }), device, undefined, context);
            }
            case "bindings": {
                const layout = owner(req.layout, "bind-group-layout");
                return add("bindings", layout.value, layout.device, {entries: new Map()}, context);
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
                const layout = req.layout ? onDevice(req.layout, {device}, "pipeline-layout").value : "auto";
                const desc = {layout, compute: {module: shader.value, entryPoint: req.entry ?? "main"}};
                if (req.op === "compute_pipeline_async") {
                    return device.value.createComputePipelineAsync(desc)
                        .then(value => add("compute-pipeline", value, device, undefined, context));
                }
                return add("compute-pipeline", device.value.createComputePipeline(desc), device, undefined, context);
            }
            case "pipeline_group": {
                const pipeline = owner(req.pipeline, "compute-pipeline", "render-pipeline");
                return add("bind-group-layout", pipeline.value.getBindGroupLayout(uint(req.index, "group index")),
                    pipeline.device, undefined, context);
            }
            case "encoder": {
                const device = gpuDevice(req.device);
                return add("encoder", device.value.createCommandEncoder(), device, {locked: false}, context);
            }
            case "clear_buffer": {
                const cmd = activeEncoder(req.encoder);
                const buffer = onDevice(req.buffer, cmd, "buffer");
                cmd.value.clearBuffer(buffer.value, size(req.offset ?? 0, "clear offset"),
                    req.size ? size(req.size, "clear size") : undefined);
                return empty;
            }
            case "copy_buffer": {
                const cmd = activeEncoder(req.encoder);
                const source = onDevice(req.source, cmd, "buffer");
                const destination = onDevice(req.destination, cmd, "buffer");
                cmd.value.copyBufferToBuffer(source.value, size(req.sourceOffset ?? 0, "source offset"),
                    destination.value, size(req.destinationOffset ?? 0, "destination offset"), size(req.size, "copy size"));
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
            case "dispatch_indirect": {
                const pass = owner(req.pass, "compute-pass");
                const buffer = onDevice(req.buffer, pass, "buffer");
                pass.value.dispatchWorkgroupsIndirect(buffer.value, size(req.offset ?? 0, "indirect offset"));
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

    function renderDispatch(req, bytes, context) {
        throw new TypeError(`Unknown WebGPU operation: ${String(req.op)}`);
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
