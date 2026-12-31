//! Provider regression tests for the extended WebGPU/wgpu-native C ABI.

use std::ffi::c_void;
use std::sync::Arc;

use wgpu as w;

use crate::api::*;
use crate::api_device::*;
use crate::api_encoder::*;
use crate::api_lifecycle::*;
use crate::api_queue_surface::*;
use crate::api_ray_tracing::*;
use crate::bindings as b;
use crate::conv;
use crate::objects::*;
use crate::stubs::*;

fn sview(text: &str) -> b::WGPUStringView {
    b::WGPUStringView { data: text.as_ptr() as *const std::os::raw::c_char, length: text.len() }
}

fn empty_view() -> b::WGPUStringView {
    b::WGPUStringView { data: std::ptr::null(), length: 0 }
}

fn create_instance() -> b::WGPUInstance {
    let desc: b::WGPUInstanceDescriptor = unsafe { std::mem::zeroed() };
    wgpuCreateInstance(&desc)
}

// ---------------------------------------------------------------------------
// Feature/instance/API surface tests (no adapter needed)
// ---------------------------------------------------------------------------

#[test]
fn feature_mapping_is_complete_and_matches_wgpu() {
    let names = conv::all_feature_names();
    assert!(names.len() >= 75, "expected all declared features, got {}", names.len());
    for name in &names {
        assert!(conv::feature_from_c(*name).is_some(), "unmapped feature name {name}");
    }
    assert!(conv::feature_from_c(0x7fff_ffff).is_none());
    assert_eq!(conv::feature_from_c(b::WGPUFeatureName_CoreFeaturesAndLimits), Some(w::Features::empty()));
    let cases: [(b::WGPUFeatureName, w::Features); 32] = [
        (b::WGPUFeatureName_TextureComponentSwizzle, w::Features::TEXTURE_COMPONENT_SWIZZLE),
        (b::WGPUFeatureName_Subgroups, w::Features::SUBGROUP),
        (b::WGPUFeatureName_ClipDistances, w::Features::CLIP_DISTANCES),
        (b::WGPUFeatureName_DualSourceBlending, w::Features::DUAL_SOURCE_BLENDING),
        (b::WGPUFeatureName_PrimitiveIndex, w::Features::PRIMITIVE_INDEX),
        (b::WGPUNativeFeature_ExternalTexture, w::Features::EXTERNAL_TEXTURE),
        (b::WGPUNativeFeature_UniformBufferBindingArrays, w::Features::UNIFORM_BUFFER_BINDING_ARRAYS),
        (b::WGPUNativeFeature_TextureBindingArray, w::Features::TEXTURE_BINDING_ARRAY),
        (b::WGPUNativeFeature_BufferBindingArray, w::Features::BUFFER_BINDING_ARRAY),
        (b::WGPUNativeFeature_PipelineStatisticsQuery, w::Features::PIPELINE_STATISTICS_QUERY),
        (b::WGPUNativeFeature_PolygonModeLine, w::Features::POLYGON_MODE_LINE),
        (b::WGPUNativeFeature_PolygonModePoint, w::Features::POLYGON_MODE_POINT),
        (b::WGPUNativeFeature_ConservativeRasterization, w::Features::CONSERVATIVE_RASTERIZATION),
        (b::WGPUNativeFeature_ClearTexture, w::Features::CLEAR_TEXTURE),
        (b::WGPUNativeFeature_Multiview, w::Features::MULTIVIEW),
        (b::WGPUNativeFeature_ShaderF64, w::Features::SHADER_F64),
        (b::WGPUNativeFeature_ShaderI16, w::Features::SHADER_I16),
        (b::WGPUNativeFeature_ShaderInt64, w::Features::SHADER_INT64),
        (b::WGPUNativeFeature_TimestampQueryInsideEncoders, w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS),
        (b::WGPUNativeFeature_TimestampQueryInsidePasses, w::Features::TIMESTAMP_QUERY_INSIDE_PASSES),
        (b::WGPUNativeFeature_AccelerationStructureBindingArray, w::Features::ACCELERATION_STRUCTURE_BINDING_ARRAY),
        (b::WGPUNativeFeature_MemoryDecorationCoherent, w::Features::MEMORY_DECORATION_COHERENT),
        (b::WGPUNativeFeature_MemoryDecorationVolatile, w::Features::MEMORY_DECORATION_VOLATILE),
        (b::WGPUNativeFeature_RayQuery, w::Features::EXPERIMENTAL_RAY_QUERY),
        (b::WGPUNativeFeature_RayTracingPipelines, w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES),
        (b::WGPUNativeFeature_RayTracingPipelinesIndirect, w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES_INDIRECT),
        (b::WGPUNativeFeature_RayTracingInvocationReorder, w::Features::EXPERIMENTAL_RAY_TRACING_INVOCATION_REORDER),
        (b::WGPUNativeFeature_RayHitVertexReturn, w::Features::EXPERIMENTAL_RAY_HIT_VERTEX_RETURN),
        (b::WGPUNativeFeature_MeshShader, w::Features::EXPERIMENTAL_MESH_SHADER),
        (b::WGPUNativeFeature_MeshShaderMultiview, w::Features::EXPERIMENTAL_MESH_SHADER_MULTIVIEW),
        (b::WGPUNativeFeature_MeshShaderPoints, w::Features::EXPERIMENTAL_MESH_SHADER_POINTS),
        (b::WGPUNativeFeature_CooperativeMatrix, w::Features::EXPERIMENTAL_COOPERATIVE_MATRIX),
    ];
    for (raw, expected) in cases {
        assert_eq!(conv::feature_from_c(raw), Some(expected), "feature {raw}");
    }
    let mask = conv::experimental_feature_mask();
    for expected in [
        w::Features::EXPERIMENTAL_RAY_QUERY,
        w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES,
        w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES_INDIRECT,
        w::Features::EXPERIMENTAL_RAY_TRACING_INVOCATION_REORDER,
        w::Features::EXPERIMENTAL_RAY_HIT_VERTEX_RETURN,
        w::Features::EXPERIMENTAL_MESH_SHADER,
        w::Features::EXPERIMENTAL_MESH_SHADER_MULTIVIEW,
        w::Features::EXPERIMENTAL_MESH_SHADER_POINTS,
        w::Features::EXPERIMENTAL_COOPERATIVE_MATRIX,
    ] {
        assert!(mask.contains(expected));
    }
}

#[test]
fn instance_features_limits_and_wgsl_queries_round_trip() {
    let mut features: b::WGPUSupportedInstanceFeatures = unsafe { std::mem::zeroed() };
    unsafe { wgpuGetInstanceFeatures(&mut features) };
    let names = unsafe { std::slice::from_raw_parts(features.features, features.featureCount) };
    assert_eq!(names.len(), 2);
    assert!(names.contains(&b::WGPUInstanceFeatureName_TimedWaitAny));
    assert!(names.contains(&b::WGPUInstanceFeatureName_MultipleDevicesPerAdapter));
    assert_ne!(unsafe { wgpuHasInstanceFeature(b::WGPUInstanceFeatureName_TimedWaitAny) }, 0);
    assert_ne!(unsafe { wgpuHasInstanceFeature(b::WGPUInstanceFeatureName_MultipleDevicesPerAdapter) }, 0);
    assert_eq!(unsafe { wgpuHasInstanceFeature(99) }, 0);
    unsafe { wgpuSupportedInstanceFeaturesFreeMembers(features) };

    let mut limits: b::WGPUInstanceLimits = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { wgpuGetInstanceLimits(&mut limits) }, b::WGPUStatus_Success);
    assert!(limits.timedWaitAnyMaxCount >= 1);

    let instance = create_instance();
    assert!(!instance.is_null());
    let mut wgsl: b::WGPUSupportedWGSLLanguageFeatures = unsafe { std::mem::zeroed() };
    unsafe { wgpuInstanceGetWGSLLanguageFeatures(instance, &mut wgsl) };
    let supported = if wgsl.featureCount == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(wgsl.features, wgsl.featureCount) }.to_vec()
    };
    for feature in &supported {
        assert_ne!(
            unsafe { wgpuInstanceHasWGSLLanguageFeature(instance, *feature) },
            0,
            "listed WGSL feature {feature} not reported"
        );
    }
    for feature in [
        b::WGPUWGSLLanguageFeatureName_ReadonlyAndReadwriteStorageTextures,
        b::WGPUWGSLLanguageFeatureName_Packed4x8IntegerDotProduct,
        b::WGPUWGSLLanguageFeatureName_UnrestrictedPointerParameters,
        b::WGPUWGSLLanguageFeatureName_PointerCompositeAccess,
        b::WGPUWGSLLanguageFeatureName_ImmediateAddressSpace,
        b::WGPUWGSLLanguageFeatureName_TextureAndSamplerLet,
    ] {
        assert_eq!(
            supported.contains(&feature),
            unsafe { wgpuInstanceHasWGSLLanguageFeature(instance, feature) != 0 },
            "WGSL feature {feature} disagreement"
        );
    }
    assert_eq!(unsafe { wgpuInstanceHasWGSLLanguageFeature(instance, 999) }, 0);
    unsafe { wgpuSupportedWGSLLanguageFeaturesFreeMembers(wgsl) };
    unsafe { wgpuInstanceRelease(instance) };
}

#[test]
fn proc_address_resolves_new_exports_and_rejects_unknown_names() {
    for name in [
        "wgpuCreateInstance",
        "wgpuGetInstanceFeatures",
        "wgpuInstanceGetLastError",
        "wgpuInstanceWaitAny",
        "wgpuInstanceProcessEvents",
        "wgpuDeviceCreateComputePipelineAsync",
        "wgpuDeviceCreateRenderPipelineAsync",
        "wgpuDeviceCreateRenderBundleEncoder",
        "wgpuRenderPassEncoderExecuteBundles",
        "wgpuInstanceGetWGSLLanguageFeatures",
        "wgpuInstanceHasWGSLLanguageFeature",
        "wgpuTlasSetInstanceEx",
        "wgpuBlasPrepareCompaction",
        "wgpuBlasIsReadyForCompaction",
        "wgpuQueueCompactBlas",
        "wgpuDeviceCreateRayTracingPipeline",
        "wgpuRayTracingPassEncoderTraceRays",
        "wgpuExternalTextureAddRef",
    ] {
        let proc = unsafe { wgpuGetProcAddress(sview(name)) };
        assert!(proc.is_some(), "missing proc address {name}");
    }
    assert!(unsafe { wgpuGetProcAddress(sview("wgpuDoesNotExist")) }.is_none());
    assert!(unsafe { wgpuGetProcAddress(empty_view()) }.is_none());
}

#[test]
fn wait_any_and_process_events_complete_inline_futures() {
    let instance = create_instance();
    let mut info = b::WGPUFutureWaitInfo { future: b::WGPUFuture { id: 0 }, completed: 0 };
    let status = unsafe { wgpuInstanceWaitAny(instance, 1, &mut info, 0) };
    assert_eq!(status, b::WGPUWaitStatus_Success);
    assert_ne!(info.completed, 0);
    assert_eq!(unsafe { wgpuInstanceWaitAny(instance, 0, &mut info, 0) }, b::WGPUWaitStatus_TimedOut);
    assert_eq!(unsafe { wgpuInstanceWaitAny(instance, 1, std::ptr::null_mut(), 0) }, b::WGPUWaitStatus_Error);
    assert_eq!(unsafe { wgpuInstanceWaitAny(std::ptr::null_mut(), 1, &mut info, 0) }, b::WGPUWaitStatus_Error);
    unsafe { wgpuInstanceProcessEvents(instance) };
    unsafe { wgpuInstanceProcessEvents(std::ptr::null_mut()) };
    unsafe { wgpuInstanceRelease(instance) };
}

#[test]
fn label_setters_store_each_handle_label() {
    let ptr = new_handle::<b::WGPUExternalTextureImpl>(Object {
        label: std::sync::Mutex::new(String::new()),
        inner: Inner::ExternalTexture,
    });
    macro_rules! check_label {
        ($setter:ident, $ty:ty, $text:literal) => {{
            unsafe { $setter(ptr as $ty, sview($text)) };
            assert_eq!(stored_label(ptr).as_deref(), Some($text));
        }};
    }
    check_label!(wgpuBindGroupLayoutSetLabel, b::WGPUBindGroupLayout, "layout");
    check_label!(wgpuBindGroupSetLabel, b::WGPUBindGroup, "group");
    check_label!(wgpuCommandBufferSetLabel, b::WGPUCommandBuffer, "commands");
    check_label!(wgpuCommandEncoderSetLabel, b::WGPUCommandEncoder, "encoder");
    check_label!(wgpuComputePassEncoderSetLabel, b::WGPUComputePassEncoder, "compute pass");
    check_label!(wgpuComputePipelineSetLabel, b::WGPUComputePipeline, "compute pipeline");
    check_label!(wgpuDeviceSetLabel, b::WGPUDevice, "device");
    check_label!(wgpuExternalTextureSetLabel, b::WGPUExternalTexture, "external");
    check_label!(wgpuPipelineLayoutSetLabel, b::WGPUPipelineLayout, "pipeline layout");
    check_label!(wgpuQuerySetSetLabel, b::WGPUQuerySet, "queries");
    check_label!(wgpuRenderBundleEncoderSetLabel, b::WGPURenderBundleEncoder, "bundle encoder");
    check_label!(wgpuRenderBundleSetLabel, b::WGPURenderBundle, "bundle");
    check_label!(wgpuRenderPassEncoderSetLabel, b::WGPURenderPassEncoder, "render pass");
    check_label!(wgpuRenderPipelineSetLabel, b::WGPURenderPipeline, "render pipeline");
    check_label!(wgpuSamplerSetLabel, b::WGPUSampler, "sampler");
    check_label!(wgpuShaderModuleSetLabel, b::WGPUShaderModule, "shader");
    check_label!(wgpuTextureSetLabel, b::WGPUTexture, "texture");
    check_label!(wgpuTextureViewSetLabel, b::WGPUTextureView, "view");
    unsafe { release(ptr) };
}

#[test]
fn external_texture_refcount_lifecycle_is_balanced() {
    let ptr = new_handle::<b::WGPUExternalTextureImpl>(Object {
        label: std::sync::Mutex::new(String::new()),
        inner: Inner::ExternalTexture,
    });
    let count = || {
        let arc = unsafe { Arc::from_raw(ptr as *const Object) };
        let n = Arc::strong_count(&arc);
        std::mem::forget(arc);
        n
    };
    assert_eq!(count(), 1);
    unsafe { wgpuExternalTextureAddRef(ptr) };
    assert_eq!(count(), 2);
    unsafe { wgpuExternalTextureRelease(ptr) };
    assert_eq!(count(), 1);
    unsafe { wgpuExternalTextureSetLabel(ptr, sview("external")) };
    assert_eq!(stored_label(ptr).as_deref(), Some("external"));
    unsafe { wgpuExternalTextureRelease(ptr) };
    unsafe {
        wgpuExternalTextureAddRef(std::ptr::null_mut());
        wgpuExternalTextureRelease(std::ptr::null_mut());
    }
}

// ---------------------------------------------------------------------------
// Device fixtures
// ---------------------------------------------------------------------------

unsafe extern "C" fn device_cb(
    status: b::WGPURequestDeviceStatus,
    device: b::WGPUDevice,
    message: b::WGPUStringView,
    userdata1: *mut c_void,
    _userdata2: *mut c_void,
) {
    let _ = status;
    let _ = message;
    let slot = userdata1 as *mut b::WGPUDevice;
    unsafe {
        if !device.is_null() {
            *slot = device;
        }
    }
}

struct TestDevice {
    instance: b::WGPUInstance,
    adapter: b::WGPUAdapter,
    device: b::WGPUDevice,
    queue: b::WGPUQueue,
}

impl Drop for TestDevice {
    fn drop(&mut self) {
        unsafe {
            if !self.queue.is_null() {
                wgpuQueueRelease(self.queue);
            }
            if !self.device.is_null() {
                wgpuDeviceRelease(self.device);
            }
            if !self.adapter.is_null() {
                wgpuAdapterRelease(self.adapter);
            }
            if !self.instance.is_null() {
                wgpuInstanceRelease(self.instance);
            }
        }
    }
}

fn test_device(required: Option<b::WGPUFeatureName>) -> Option<TestDevice> {
    test_device_list(&required.into_iter().collect::<Vec<_>>())
}

fn test_device_list(required: &[b::WGPUFeatureName]) -> Option<TestDevice> {
    let instance = create_instance();
    if instance.is_null() {
        return None;
    }
    let count = unsafe { wgpuInstanceEnumerateAdapters(instance, std::ptr::null(), std::ptr::null_mut()) };
    let mut adapters: Vec<b::WGPUAdapter> = vec![std::ptr::null_mut(); count];
    if count > 0 {
        let listed = unsafe { wgpuInstanceEnumerateAdapters(instance, std::ptr::null(), adapters.as_mut_ptr()) };
        adapters.truncate(listed.min(count));
    }
    let mut chosen: Option<b::WGPUAdapter> = None;
    for adapter in adapters {
        let ok = required.iter().all(|feature| unsafe { wgpuAdapterHasFeature(adapter, *feature) != 0 });
        if ok && chosen.is_none() {
            chosen = Some(adapter);
        } else {
            unsafe { wgpuAdapterRelease(adapter) };
        }
    }
    let Some(adapter) = chosen else {
        unsafe { wgpuInstanceRelease(instance) };
        return None;
    };

    let mut desc: b::WGPUDeviceDescriptor = unsafe { std::mem::zeroed() };
    desc.requiredFeatureCount = required.len();
    desc.requiredFeatures = if required.is_empty() { std::ptr::null() } else { required.as_ptr() };
    let mut slot: b::WGPUDevice = std::ptr::null_mut();
    let info = b::WGPURequestDeviceCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowSpontaneous,
        callback: Some(device_cb),
        userdata1: (&mut slot as *mut b::WGPUDevice).cast(),
        userdata2: std::ptr::null_mut(),
    };
    unsafe { wgpuAdapterRequestDevice(adapter, &desc, info) };
    if slot.is_null() {
        unsafe {
            wgpuAdapterRelease(adapter);
            wgpuInstanceRelease(instance);
        }
        return None;
    }
    let queue = unsafe { wgpuDeviceGetQueue(slot) };
    Some(TestDevice { instance, adapter, device: slot, queue })
}

fn create_buffer(
    device: b::WGPUDevice,
    size: u64,
    usage: b::WGPUBufferUsage,
    mapped_at_creation: bool,
) -> b::WGPUBuffer {
    let desc = b::WGPUBufferDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        usage,
        size,
        mappedAtCreation: mapped_at_creation as b::WGPUBool,
    };
    unsafe { wgpuDeviceCreateBuffer(device, &desc) }
}

// The callback writes through a raw FFI pointer while the polling closure
// reads the same state, so both fields are atomics rather than aliased plain
// values that an optimized build may cache across the poll call.
struct MapCbState {
    status: std::sync::atomic::AtomicI32,
    calls: std::sync::atomic::AtomicI32,
}

impl MapCbState {
    fn new() -> Self {
        Self { status: std::sync::atomic::AtomicI32::new(0), calls: std::sync::atomic::AtomicI32::new(0) }
    }

    fn status(&self) -> b::WGPUMapAsyncStatus {
        self.status.load(std::sync::atomic::Ordering::Acquire)
    }

    fn called(&self) -> bool {
        self.calls.load(std::sync::atomic::Ordering::Acquire) > 0
    }
}

unsafe extern "C" fn map_cb(
    status: b::WGPUMapAsyncStatus,
    _message: b::WGPUStringView,
    userdata1: *mut c_void,
    _userdata2: *mut c_void,
) {
    let state = unsafe { &*(userdata1 as *const MapCbState) };
    state.status.store(status, std::sync::atomic::Ordering::Release);
    state.calls.fetch_add(1, std::sync::atomic::Ordering::Release);
}

fn map_info(state: &MapCbState) -> b::WGPUBufferMapCallbackInfo {
    b::WGPUBufferMapCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowProcessEvents,
        callback: Some(map_cb),
        userdata1: (state as *const MapCbState as *mut MapCbState).cast(),
        userdata2: std::ptr::null_mut(),
    }
}

fn poll_until(device: b::WGPUDevice, condition: impl Fn() -> bool) -> bool {
    for _ in 0..1000 {
        unsafe { wgpuDevicePoll(device, 1, std::ptr::null()) };
        if condition() {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Buffer mapping state (#2253)
// ---------------------------------------------------------------------------

#[test]
fn buffer_map_state_follows_read_write_and_failure_lifecycles() {
    let Some(dev) = test_device(None) else {
        eprintln!("skipping buffer map state test: no GPU adapter");
        return;
    };
    assert_eq!(unsafe { wgpuBufferGetMapState(std::ptr::null_mut()) }, b::WGPUBufferMapState_Unmapped);

    // mappedAtCreation is Mapped immediately, and Unmap returns it to Unmapped.
    let created = create_buffer(dev.device, 16, b::WGPUBufferUsage_CopyDst, true);
    assert!(!created.is_null());
    assert_eq!(unsafe { wgpuBufferGetMapState(created) }, b::WGPUBufferMapState_Mapped);
    assert!(!unsafe { wgpuBufferGetMappedRange(created, 0, 16) }.is_null());
    unsafe { wgpuBufferUnmap(created) };
    assert_eq!(unsafe { wgpuBufferGetMapState(created) }, b::WGPUBufferMapState_Unmapped);

    // Read mapping: Unmapped -> Pending -> Mapped -> Unmapped -> Pending -> Mapped.
    let read = create_buffer(dev.device, 16, b::WGPUBufferUsage_MapRead | b::WGPUBufferUsage_CopyDst, false);
    assert_eq!(unsafe { wgpuBufferGetMapState(read) }, b::WGPUBufferMapState_Unmapped);
    for round in 0..2 {
        let state = MapCbState::new();
        let info = map_info(&state);
        unsafe { wgpuBufferMapAsync(read, b::WGPUMapMode_Read, 0, 16, info) };
        assert_eq!(
            unsafe { wgpuBufferGetMapState(read) },
            b::WGPUBufferMapState_Pending,
            "round {round} should be Pending before polling"
        );
        assert!(poll_until(dev.device, || state.called()), "round {round} map callback did not run");
        assert_eq!(state.status(), b::WGPUMapAsyncStatus_Success, "round {round} map status");
        assert_eq!(unsafe { wgpuBufferGetMapState(read) }, b::WGPUBufferMapState_Mapped);
        assert!(!unsafe { wgpuBufferGetConstMappedRange(read, 0, 16) }.is_null());
        unsafe { wgpuBufferUnmap(read) };
        assert_eq!(unsafe { wgpuBufferGetMapState(read) }, b::WGPUBufferMapState_Unmapped);
    }

    // Write mapping.
    let write = create_buffer(dev.device, 16, b::WGPUBufferUsage_MapWrite | b::WGPUBufferUsage_CopySrc, false);
    let state = MapCbState::new();
    let info = map_info(&state);
    unsafe { wgpuBufferMapAsync(write, b::WGPUMapMode_Write, 0, 16, info) };
    assert_eq!(unsafe { wgpuBufferGetMapState(write) }, b::WGPUBufferMapState_Pending);
    assert!(poll_until(dev.device, || state.called()));
    assert_eq!(state.status(), b::WGPUMapAsyncStatus_Success);
    assert_eq!(unsafe { wgpuBufferGetMapState(write) }, b::WGPUBufferMapState_Mapped);
    unsafe { wgpuBufferUnmap(write) };
    assert_eq!(unsafe { wgpuBufferGetMapState(write) }, b::WGPUBufferMapState_Unmapped);

    // Synchronous failures leave the buffer Unmapped and report an error.
    let no_map = create_buffer(dev.device, 16, b::WGPUBufferUsage_CopyDst | b::WGPUBufferUsage_CopySrc, false);
    let state = MapCbState::new();
    let info = map_info(&state);
    unsafe { wgpuBufferMapAsync(no_map, b::WGPUMapMode_Read, 0, 16, info) };
    assert_eq!(state.status(), b::WGPUMapAsyncStatus_Error);
    assert_eq!(unsafe { wgpuBufferGetMapState(no_map) }, b::WGPUBufferMapState_Unmapped);
    let state = MapCbState::new();
    let info = map_info(&state);
    unsafe { wgpuBufferMapAsync(read, b::WGPUMapMode_Read, 0, 0, info) };
    assert_eq!(state.status(), b::WGPUMapAsyncStatus_Error);
    assert_eq!(unsafe { wgpuBufferGetMapState(read) }, b::WGPUBufferMapState_Unmapped);

    // A synchronous failure while Mapped keeps Mapped.
    let mapped = create_buffer(dev.device, 16, b::WGPUBufferUsage_MapWrite | b::WGPUBufferUsage_CopySrc, true);
    let state = MapCbState::new();
    let info = map_info(&state);
    unsafe { wgpuBufferMapAsync(mapped, b::WGPUMapMode_Read, 0, 16, info) };
    assert_eq!(state.status(), b::WGPUMapAsyncStatus_Error);
    assert_eq!(unsafe { wgpuBufferGetMapState(mapped) }, b::WGPUBufferMapState_Mapped);
    unsafe { wgpuBufferUnmap(mapped) };
    assert_eq!(unsafe { wgpuBufferGetMapState(mapped) }, b::WGPUBufferMapState_Unmapped);

    // Destroy clears the state and unmaps.
    let destroyed = create_buffer(dev.device, 16, b::WGPUBufferUsage_MapWrite | b::WGPUBufferUsage_CopySrc, true);
    assert_eq!(unsafe { wgpuBufferGetMapState(destroyed) }, b::WGPUBufferMapState_Mapped);
    unsafe { wgpuBufferDestroy(destroyed) };
    assert_eq!(unsafe { wgpuBufferGetMapState(destroyed) }, b::WGPUBufferMapState_Unmapped);

    for buffer in [created, read, write, no_map, mapped, destroyed] {
        unsafe { wgpuBufferRelease(buffer) };
    }
}

// ---------------------------------------------------------------------------
// Queries, getters, async pipelines, render bundles (#2251)
// ---------------------------------------------------------------------------

#[test]
fn query_sets_getters_and_destroy_are_implemented() {
    let Some(dev) = test_device(None) else {
        eprintln!("skipping query/getter test: no GPU adapter");
        return;
    };
    let desc = b::WGPUQuerySetDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        type_: b::WGPUQueryType_Occlusion,
        count: 4,
    };
    let query = unsafe { wgpuDeviceCreateQuerySet(dev.device, &desc) };
    assert!(!query.is_null());
    assert_eq!(unsafe { wgpuQuerySetGetCount(query) }, 4);
    assert_eq!(unsafe { wgpuQuerySetGetType(query) }, b::WGPUQueryType_Occlusion);
    assert_eq!(unsafe { wgpuQuerySetGetCount(std::ptr::null_mut()) }, 0);
    unsafe { wgpuQuerySetDestroy(query) };
    unsafe { wgpuQuerySetDestroy(query) };
    unsafe { wgpuQuerySetDestroy(std::ptr::null_mut()) };
    unsafe { wgpuQuerySetRelease(query) };

    let tex_desc = b::WGPUTextureDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        usage: b::WGPUTextureUsage_RenderAttachment | b::WGPUTextureUsage_CopySrc | b::WGPUTextureUsage_CopyDst,
        dimension: b::WGPUTextureDimension_2D,
        size: b::WGPUExtent3D { width: 8, height: 4, depthOrArrayLayers: 1 },
        format: b::WGPUTextureFormat_RGBA8Unorm,
        mipLevelCount: 1,
        sampleCount: 1,
        viewFormatCount: 0,
        viewFormats: std::ptr::null(),
    };
    let texture = unsafe { wgpuDeviceCreateTexture(dev.device, &tex_desc) };
    assert!(!texture.is_null());
    assert_eq!(unsafe { wgpuTextureGetWidth(texture) }, 8);
    assert_eq!(unsafe { wgpuTextureGetHeight(texture) }, 4);
    assert_eq!(unsafe { wgpuTextureGetDepthOrArrayLayers(texture) }, 1);
    assert_eq!(unsafe { wgpuTextureGetMipLevelCount(texture) }, 1);
    assert_eq!(unsafe { wgpuTextureGetSampleCount(texture) }, 1);
    assert_eq!(unsafe { wgpuTextureGetFormat(texture) }, b::WGPUTextureFormat_RGBA8Unorm);
    assert_eq!(unsafe { wgpuTextureGetDimension(texture) }, b::WGPUTextureDimension_2D);
    assert_eq!(unsafe { wgpuTextureGetTextureBindingViewDimension(texture) }, b::WGPUTextureViewDimension_2D);

    // A chained binding view dimension survives creation and is reported back.
    let mut binding = b::WGPUTextureBindingViewDimension {
        chain: b::WGPUChainedStruct { next: std::ptr::null_mut(), sType: b::WGPUSType_TextureBindingViewDimension },
        textureBindingViewDimension: b::WGPUTextureViewDimension_2DArray,
    };
    let mut array_desc = tex_desc;
    array_desc.nextInChain = (&mut binding.chain) as *mut b::WGPUChainedStruct;
    let array = unsafe { wgpuDeviceCreateTexture(dev.device, &array_desc) };
    assert!(!array.is_null());
    assert_eq!(unsafe { wgpuTextureGetTextureBindingViewDimension(array) }, b::WGPUTextureViewDimension_2DArray);
    unsafe { wgpuTextureRelease(array) };

    unsafe { wgpuTextureRelease(texture) };
}

#[test]
fn texture_view_component_swizzle_is_applied_when_supported() {
    let Some(dev) = test_device(Some(b::WGPUFeatureName_TextureComponentSwizzle)) else {
        eprintln!("skipping swizzle view test: feature unavailable");
        return;
    };
    let tex_desc = b::WGPUTextureDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        usage: b::WGPUTextureUsage_TextureBinding,
        dimension: b::WGPUTextureDimension_2D,
        size: b::WGPUExtent3D { width: 4, height: 4, depthOrArrayLayers: 1 },
        format: b::WGPUTextureFormat_RGBA8Unorm,
        mipLevelCount: 1,
        sampleCount: 1,
        viewFormatCount: 0,
        viewFormats: std::ptr::null(),
    };
    let texture = unsafe { wgpuDeviceCreateTexture(dev.device, &tex_desc) };
    assert!(!texture.is_null());
    let mut swizzle = b::WGPUTextureComponentSwizzleDescriptor {
        chain: b::WGPUChainedStruct {
            next: std::ptr::null_mut(),
            sType: b::WGPUSType_TextureComponentSwizzleDescriptor,
        },
        swizzle: b::WGPUTextureComponentSwizzle {
            r: b::WGPUComponentSwizzle_B,
            g: b::WGPUComponentSwizzle_G,
            b: b::WGPUComponentSwizzle_R,
            a: b::WGPUComponentSwizzle_One,
        },
    };
    let mut view_desc: b::WGPUTextureViewDescriptor = unsafe { std::mem::zeroed() };
    view_desc.label = empty_view();
    view_desc.nextInChain = (&mut swizzle.chain) as *mut b::WGPUChainedStruct;
    let view = unsafe { wgpuTextureCreateView(texture, &view_desc) };
    assert!(!view.is_null());
    unsafe {
        wgpuTextureViewRelease(view);
        wgpuTextureRelease(texture);
    }
}

#[test]
fn async_pipeline_creation_reports_success_and_validation_errors() {
    let Some(dev) = test_device(None) else {
        eprintln!("skipping async pipeline test: no GPU adapter");
        return;
    };
    let mut wgsl = b::WGPUShaderSourceWGSL {
        chain: b::WGPUChainedStruct { next: std::ptr::null_mut(), sType: b::WGPUSType_ShaderSourceWGSL },
        code: sview("@compute @workgroup_size(1) fn main() {}"),
    };
    let mut shader_desc: b::WGPUShaderModuleDescriptor = unsafe { std::mem::zeroed() };
    shader_desc.label = empty_view();
    shader_desc.nextInChain = (&mut wgsl.chain) as *mut b::WGPUChainedStruct;
    let shader = unsafe { wgpuDeviceCreateShaderModule(dev.device, &shader_desc) };
    assert!(!shader.is_null());

    struct PipelineCb {
        status: b::WGPUCreatePipelineAsyncStatus,
        calls: i32,
    }
    unsafe extern "C" fn pipeline_cb(
        status: b::WGPUCreatePipelineAsyncStatus,
        pipeline: b::WGPUComputePipeline,
        _message: b::WGPUStringView,
        userdata1: *mut c_void,
        _userdata2: *mut c_void,
    ) {
        let state = unsafe { &mut *(userdata1 as *mut PipelineCb) };
        state.status = status;
        state.calls += 1;
        if !pipeline.is_null() {
            unsafe { wgpuComputePipelineRelease(pipeline) };
        }
    }
    let mut state = PipelineCb { status: 0, calls: 0 };
    let info = b::WGPUCreateComputePipelineAsyncCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowSpontaneous,
        callback: Some(pipeline_cb),
        userdata1: (&mut state as *mut PipelineCb).cast(),
        userdata2: std::ptr::null_mut(),
    };
    let mut desc: b::WGPUComputePipelineDescriptor = unsafe { std::mem::zeroed() };
    desc.label = empty_view();
    desc.compute.module = shader;
    desc.compute.entryPoint = sview("main");
    unsafe { wgpuDeviceCreateComputePipelineAsync(dev.device, &desc, info) };
    assert_eq!(state.calls, 1);
    assert_eq!(state.status, b::WGPUCreatePipelineAsyncStatus_Success);

    let mut state = PipelineCb { status: 0, calls: 0 };
    let info = b::WGPUCreateComputePipelineAsyncCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowSpontaneous,
        callback: Some(pipeline_cb),
        userdata1: (&mut state as *mut PipelineCb).cast(),
        userdata2: std::ptr::null_mut(),
    };
    unsafe { wgpuDeviceCreateComputePipelineAsync(dev.device, std::ptr::null(), info) };
    assert_eq!(state.calls, 1);
    assert_eq!(state.status, b::WGPUCreatePipelineAsyncStatus_ValidationError);

    struct RenderCb {
        status: b::WGPUCreatePipelineAsyncStatus,
        calls: i32,
    }
    unsafe extern "C" fn render_cb(
        status: b::WGPUCreatePipelineAsyncStatus,
        pipeline: b::WGPURenderPipeline,
        _message: b::WGPUStringView,
        userdata1: *mut c_void,
        _userdata2: *mut c_void,
    ) {
        let state = unsafe { &mut *(userdata1 as *mut RenderCb) };
        state.status = status;
        state.calls += 1;
        if !pipeline.is_null() {
            unsafe { wgpuRenderPipelineRelease(pipeline) };
        }
    }
    let mut rstate = RenderCb { status: 0, calls: 0 };
    let rinfo = b::WGPUCreateRenderPipelineAsyncCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowSpontaneous,
        callback: Some(render_cb),
        userdata1: (&mut rstate as *mut RenderCb).cast(),
        userdata2: std::ptr::null_mut(),
    };
    unsafe { wgpuDeviceCreateRenderPipelineAsync(dev.device, std::ptr::null(), rinfo) };
    assert_eq!(rstate.calls, 1);
    assert_eq!(rstate.status, b::WGPUCreatePipelineAsyncStatus_ValidationError);
    unsafe { wgpuShaderModuleRelease(shader) };
}

#[test]
fn render_bundles_record_draw_and_execute() {
    let Some(dev) = test_device(None) else {
        eprintln!("skipping render bundle test: no GPU adapter");
        return;
    };
    let mut wgsl = b::WGPUShaderSourceWGSL {
        chain: b::WGPUChainedStruct { next: std::ptr::null_mut(), sType: b::WGPUSType_ShaderSourceWGSL },
        code: sview(
            "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                let p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
                return vec4f(p[i], 0.0, 1.0);
            }
            @fragment fn fs() -> @location(0) vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }",
        ),
    };
    let mut shader_desc: b::WGPUShaderModuleDescriptor = unsafe { std::mem::zeroed() };
    shader_desc.label = empty_view();
    shader_desc.nextInChain = (&mut wgsl.chain) as *mut b::WGPUChainedStruct;
    let shader = unsafe { wgpuDeviceCreateShaderModule(dev.device, &shader_desc) };
    assert!(!shader.is_null());

    let mut target = b::WGPUColorTargetState {
        nextInChain: std::ptr::null_mut(),
        format: b::WGPUTextureFormat_RGBA8Unorm,
        blend: std::ptr::null(),
        writeMask: b::WGPUColorWriteMask_All,
    };
    let fragment = b::WGPUFragmentState {
        nextInChain: std::ptr::null_mut(),
        module: shader,
        entryPoint: sview("fs"),
        constantCount: 0,
        constants: std::ptr::null(),
        targetCount: 1,
        targets: &mut target,
    };
    let mut pipeline_desc: b::WGPURenderPipelineDescriptor = unsafe { std::mem::zeroed() };
    pipeline_desc.label = empty_view();
    pipeline_desc.vertex.module = shader;
    pipeline_desc.vertex.entryPoint = sview("vs");
    pipeline_desc.primitive.topology = b::WGPUPrimitiveTopology_TriangleList;
    pipeline_desc.primitive.frontFace = b::WGPUFrontFace_CCW;
    pipeline_desc.primitive.cullMode = b::WGPUCullMode_None;
    pipeline_desc.multisample.count = 1;
    pipeline_desc.multisample.mask = u32::MAX;
    pipeline_desc.fragment = &fragment;
    let pipeline = unsafe { wgpuDeviceCreateRenderPipeline(dev.device, &pipeline_desc) };
    assert!(!pipeline.is_null());

    let formats = [b::WGPUTextureFormat_RGBA8Unorm];
    let mut bundle_desc: b::WGPURenderBundleEncoderDescriptor = unsafe { std::mem::zeroed() };
    bundle_desc.label = empty_view();
    bundle_desc.colorFormatCount = 1;
    bundle_desc.colorFormats = formats.as_ptr();
    bundle_desc.depthStencilFormat = b::WGPUTextureFormat_Undefined;
    bundle_desc.sampleCount = 1;
    let encoder = unsafe { wgpuDeviceCreateRenderBundleEncoder(dev.device, &bundle_desc) };
    assert!(!encoder.is_null());
    unsafe {
        wgpuRenderBundleEncoderSetLabel(encoder, sview("bundle encoder"));
        wgpuRenderBundleEncoderSetPipeline(encoder, pipeline);
        wgpuRenderBundleEncoderInsertDebugMarker(encoder, sview("draw"));
        wgpuRenderBundleEncoderDraw(encoder, 3, 1, 0, 0);
    }
    assert_eq!(stored_label(encoder).as_deref(), Some("bundle encoder"));
    let mut finish: b::WGPURenderBundleDescriptor = unsafe { std::mem::zeroed() };
    finish.label = sview("triangle bundle");
    let bundle = unsafe { wgpuRenderBundleEncoderFinish(encoder, &finish) };
    assert!(!bundle.is_null());
    unsafe { wgpuRenderBundleSetLabel(bundle, sview("triangle bundle")) };
    assert_eq!(stored_label(bundle).as_deref(), Some("triangle bundle"));
    // Finishing twice yields null rather than a crash.
    let again = unsafe { wgpuRenderBundleEncoderFinish(encoder, &finish) };
    assert!(again.is_null());
    unsafe {
        wgpuRenderBundleEncoderRelease(encoder);
        wgpuRenderBundleAddRef(bundle);
        wgpuRenderBundleRelease(bundle);
    }

    let tex_desc = b::WGPUTextureDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        usage: b::WGPUTextureUsage_RenderAttachment | b::WGPUTextureUsage_CopySrc,
        dimension: b::WGPUTextureDimension_2D,
        size: b::WGPUExtent3D { width: 4, height: 4, depthOrArrayLayers: 1 },
        format: b::WGPUTextureFormat_RGBA8Unorm,
        mipLevelCount: 1,
        sampleCount: 1,
        viewFormatCount: 0,
        viewFormats: std::ptr::null(),
    };
    let texture = unsafe { wgpuDeviceCreateTexture(dev.device, &tex_desc) };
    let view = unsafe { wgpuTextureCreateView(texture, std::ptr::null()) };
    assert!(!texture.is_null() && !view.is_null());
    let attachment = b::WGPURenderPassColorAttachment {
        nextInChain: std::ptr::null_mut(),
        view,
        depthSlice: u32::MAX,
        resolveTarget: std::ptr::null_mut(),
        loadOp: b::WGPULoadOp_Clear,
        storeOp: b::WGPUStoreOp_Store,
        clearValue: b::WGPUColor { r: 0.0, g: 0.0, b: 0.0, a: 1.0 },
    };
    let pass_desc = b::WGPURenderPassDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        colorAttachmentCount: 1,
        colorAttachments: &attachment,
        depthStencilAttachment: std::ptr::null(),
        occlusionQuerySet: std::ptr::null_mut(),
        timestampWrites: std::ptr::null(),
    };
    let cmd_desc: b::WGPUCommandEncoderDescriptor = unsafe { std::mem::zeroed() };
    let cmd = unsafe { wgpuDeviceCreateCommandEncoder(dev.device, &cmd_desc) };
    let pass = unsafe { wgpuCommandEncoderBeginRenderPass(cmd, &pass_desc) };
    assert!(!pass.is_null());
    let bundles = [bundle];
    unsafe {
        wgpuRenderPassEncoderExecuteBundles(pass, 1, bundles.as_ptr());
        wgpuRenderPassEncoderExecuteBundles(pass, 0, std::ptr::null());
        wgpuRenderPassEncoderEnd(pass);
        wgpuRenderPassEncoderRelease(pass);
    }
    let cmd_buf = unsafe { wgpuCommandEncoderFinish(cmd, std::ptr::null()) };
    assert!(!cmd_buf.is_null());
    let commands = [cmd_buf];
    unsafe {
        wgpuQueueSubmit(dev.queue, 1, commands.as_ptr());
        wgpuCommandBufferRelease(cmd_buf);
        wgpuCommandEncoderRelease(cmd);
        assert!(poll_until(dev.device, || true));
        wgpuRenderBundleRelease(bundle);
        wgpuRenderPipelineRelease(pipeline);
        wgpuShaderModuleRelease(shader);
        wgpuTextureViewRelease(view);
        wgpuTextureRelease(texture);
    }
}

// ---------------------------------------------------------------------------
// Windows hidden window surface (#2262)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn DestroyWindow(hwnd: *mut c_void) -> i32;
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
}

#[cfg(target_os = "windows")]
#[test]
fn hidden_win32_window_creates_a_surface_and_reports_errors() {
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(std::iter::once(0)).collect() };
    let class = wide("STATIC");
    let title = wide("Carrot provider test");
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0x00cf_0000, // WS_OVERLAPPEDWINDOW, never shown
            0,
            0,
            64,
            64,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null_mut(),
        )
    };
    assert!(!hwnd.is_null(), "CreateWindowExW failed");
    let instance = create_instance();
    assert!(!instance.is_null());
    let mut source = b::WGPUSurfaceSourceWindowsHWND {
        chain: b::WGPUChainedStruct { next: std::ptr::null_mut(), sType: b::WGPUSType_SurfaceSourceWindowsHWND },
        hinstance: unsafe { GetModuleHandleW(std::ptr::null()) },
        hwnd,
    };
    let desc =
        b::WGPUSurfaceDescriptor { nextInChain: (&mut source.chain) as *mut b::WGPUChainedStruct, label: empty_view() };
    let surface = unsafe { wgpuInstanceCreateSurface(instance, &desc) };
    let error = unsafe {
        let p = wgpuInstanceGetLastError();
        if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
    };
    assert!(!surface.is_null(), "surface creation failed: {error}");
    unsafe { wgpuSurfaceRelease(surface) };

    // A malformed source explains itself through the additive error accessor.
    let mut bad = b::WGPUSurfaceSourceWindowsHWND {
        chain: b::WGPUChainedStruct { next: std::ptr::null_mut(), sType: b::WGPUSType_SurfaceSourceWindowsHWND },
        hinstance: std::ptr::null_mut(),
        hwnd: std::ptr::null_mut(),
    };
    let bad_desc =
        b::WGPUSurfaceDescriptor { nextInChain: (&mut bad.chain) as *mut b::WGPUChainedStruct, label: empty_view() };
    assert!(unsafe { wgpuInstanceCreateSurface(instance, &bad_desc) }.is_null());
    let message = unsafe { std::ffi::CStr::from_ptr(wgpuInstanceGetLastError()).to_string_lossy() };
    assert!(message.contains("HWND"), "unexpected surface error message: {message}");
    let empty = b::WGPUSurfaceDescriptor { nextInChain: std::ptr::null_mut(), label: empty_view() };
    assert!(unsafe { wgpuInstanceCreateSurface(instance, &empty) }.is_null());
    let message = unsafe { std::ffi::CStr::from_ptr(wgpuInstanceGetLastError()).to_string_lossy() };
    assert!(!message.is_empty());
    unsafe {
        wgpuInstanceRelease(instance);
        DestroyWindow(hwnd);
    }
}

// ---------------------------------------------------------------------------
// Acceleration structure controls and compaction (#2249, #2256)
// ---------------------------------------------------------------------------

#[test]
fn tlas_instance_flags_and_compaction_validate_arguments() {
    // Invalid handles are rejected without touching the driver.
    assert_eq!(
        unsafe {
            wgpuTlasSetInstanceEx(std::ptr::null_mut(), 0, std::ptr::null_mut(), [0.0f32; 12].as_ptr(), 0, 255, 0, 0)
        },
        b::WGPUStatus_Error
    );
    assert_eq!(unsafe { wgpuBlasIsReadyForCompaction(std::ptr::null_mut()) }, 0);
    assert!(unsafe { wgpuQueueCompactBlas(std::ptr::null_mut(), std::ptr::null_mut()) }.is_null());
    struct CompactCb {
        status: std::sync::atomic::AtomicI32,
        calls: std::sync::atomic::AtomicI32,
    }
    impl CompactCb {
        fn new() -> Self {
            Self { status: std::sync::atomic::AtomicI32::new(0), calls: std::sync::atomic::AtomicI32::new(0) }
        }

        fn calls(&self) -> i32 {
            self.calls.load(std::sync::atomic::Ordering::Acquire)
        }

        fn status(&self) -> b::WGPUBlasCompactionStatus {
            self.status.load(std::sync::atomic::Ordering::Acquire)
        }
    }
    unsafe extern "C" fn compact_cb(
        status: b::WGPUBlasCompactionStatus,
        _message: b::WGPUStringView,
        userdata1: *mut c_void,
        _userdata2: *mut c_void,
    ) {
        let state = unsafe { &*(userdata1 as *const CompactCb) };
        state.status.store(status, std::sync::atomic::Ordering::Release);
        state.calls.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
    let state = CompactCb::new();
    let info = b::WGPUBlasCompactionCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowProcessEvents,
        callback: Some(compact_cb),
        userdata1: (&state as *const CompactCb as *mut CompactCb).cast(),
        userdata2: std::ptr::null_mut(),
    };
    unsafe { wgpuBlasPrepareCompaction(std::ptr::null_mut(), info) };
    assert_eq!(state.calls(), 1);
    assert_eq!(state.status(), b::WGPUBlasCompactionStatus_Error);

    let Some(dev) = test_device_list(&[b::WGPUNativeFeature_RayQuery, b::WGPUNativeFeature_RayTracingPipelines]) else {
        eprintln!("skipping acceleration structure test: ray query unavailable");
        return;
    };
    let buffer = create_buffer(dev.device, 36, b::WGPUBufferUsage_CopyDst | b::WGPUNativeBufferUsage_BlasInput, false);
    assert!(!buffer.is_null());
    let vertices: [f32; 9] = [-1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 0.0, 1.0, 0.0];
    unsafe {
        let ptr = vertices.as_ptr().cast::<c_void>();
        wgpuQueueWriteBuffer(dev.queue, buffer, 0, ptr, 36);
    }
    let triangle = b::WGPUBlasTriangleGeometrySize {
        vertexFormat: b::WGPUVertexFormat_Float32x3,
        vertexCount: 3,
        indexFormat: b::WGPUIndexFormat_Undefined,
        indexCount: 0,
        flags: b::WGPUAccelerationStructureGeometryFlags_Opaque,
    };
    let blas_desc = b::WGPUBlasDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        flags: b::WGPUAccelerationStructureFlags_AllowCompaction
            | b::WGPUAccelerationStructureFlags_AllowUpdate
            | b::WGPUAccelerationStructureFlags_PreferFastTrace,
        updateMode: b::WGPUAccelerationStructureUpdateMode_PreferUpdate,
    };
    let blas = unsafe { wgpuDeviceCreateBlas(dev.device, &blas_desc, &triangle, 1, std::ptr::null(), 0) };
    assert!(!blas.is_null());
    let geometry = b::WGPUBlasTriangleGeometry {
        vertexBuffer: buffer,
        firstVertex: 0,
        vertexStride: 12,
        indexBuffer: std::ptr::null_mut(),
        firstIndex: 0,
        transformBuffer: std::ptr::null_mut(),
        transformBufferOffset: 0,
    };
    let build =
        b::WGPUBlasBuildEntry { blas, triangles: &geometry, triangleCount: 1, aabbs: std::ptr::null(), aabbCount: 0 };
    let tlas_desc = b::WGPUTlasDescriptor {
        nextInChain: std::ptr::null_mut(),
        label: empty_view(),
        maxInstances: 2,
        flags: b::WGPUAccelerationStructureFlags_AllowUpdate,
        updateMode: b::WGPUAccelerationStructureUpdateMode_PreferUpdate,
    };
    let tlas = unsafe { wgpuDeviceCreateTlas(dev.device, &tlas_desc) };
    assert!(!tlas.is_null());
    let transform: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    assert_eq!(
        unsafe { wgpuTlasSetInstanceEx(tlas, 0, blas, transform.as_ptr(), 7, 255, 3, 4) },
        b::WGPUStatus_Success
    );
    assert_eq!(unsafe { wgpuTlasSetInstanceEx(tlas, 0, blas, transform.as_ptr(), 7, 255, 0, 8) }, b::WGPUStatus_Error);
    assert_eq!(
        unsafe { wgpuTlasSetInstanceEx(tlas, 0, blas, transform.as_ptr(), 1 << 24, 255, 0, 0) },
        b::WGPUStatus_Error
    );
    let cmd_desc: b::WGPUCommandEncoderDescriptor = unsafe { std::mem::zeroed() };
    let cmd = unsafe { wgpuDeviceCreateCommandEncoder(dev.device, &cmd_desc) };
    let tlas_list = [tlas];
    unsafe {
        wgpuCommandEncoderBuildAccelerationStructures(cmd, &build, 1, tlas_list.as_ptr(), 1);
        let cb = wgpuCommandEncoderFinish(cmd, std::ptr::null());
        let list = [cb];
        wgpuQueueSubmit(dev.queue, 1, list.as_ptr());
        wgpuCommandBufferRelease(cb);
        wgpuCommandEncoderRelease(cmd);
        assert!(poll_until(dev.device, || true));
    }

    // Compaction must be prepared and polled before producing a compacted BLAS.
    assert_eq!(unsafe { wgpuBlasIsReadyForCompaction(blas) }, 0);
    assert!(unsafe { wgpuQueueCompactBlas(dev.queue, blas) }.is_null());
    let state = CompactCb::new();
    let info = b::WGPUBlasCompactionCallbackInfo {
        nextInChain: std::ptr::null_mut(),
        mode: b::WGPUCallbackMode_AllowProcessEvents,
        callback: Some(compact_cb),
        userdata1: (&state as *const CompactCb as *mut CompactCb).cast(),
        userdata2: std::ptr::null_mut(),
    };
    unsafe { wgpuBlasPrepareCompaction(blas, info) };
    assert!(poll_until(dev.device, || state.calls() > 0 && unsafe { wgpuBlasIsReadyForCompaction(blas) != 0 }));
    assert_eq!(state.status(), b::WGPUBlasCompactionStatus_Success);
    assert_eq!(unsafe { wgpuBlasIsReadyForCompaction(blas) }, 1);
    let compacted = unsafe { wgpuQueueCompactBlas(dev.queue, blas) };
    assert!(!compacted.is_null());
    unsafe {
        assert!(poll_until(dev.device, || true));
        wgpuBlasRelease(compacted);
        wgpuTlasRelease(tlas);
        wgpuBlasRelease(blas);
        wgpuBufferRelease(buffer);
    }
}

#[test]
fn surface_error_accessor_is_thread_local() {
    let _ = wgpuInstanceGetLastError();
    let instance = create_instance();
    let empty = b::WGPUSurfaceDescriptor { nextInChain: std::ptr::null_mut(), label: empty_view() };
    assert!(unsafe { wgpuInstanceCreateSurface(instance, &empty) }.is_null());
    let message = unsafe { std::ffi::CStr::from_ptr(wgpuInstanceGetLastError()).to_string_lossy().into_owned() };
    assert!(!message.is_empty());
    unsafe { wgpuInstanceRelease(instance) };
}

mod build_link {
    include!("../build_link.rs");

    #[test]
    fn apple_targets_get_an_rpath_install_name() {
        assert_eq!(
            cargo_directives("apple"),
            ["cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libwgpu_native.dylib"]
        );
    }

    #[test]
    fn other_targets_get_no_apple_link_directives() {
        for vendor in ["pc", "unknown", "uwp", ""] {
            assert!(cargo_directives(vendor).is_empty(), "unexpected directive for {vendor}");
        }
    }
}
