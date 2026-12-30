//! Conversion between the WebGPU/wgpu-native C ABI values and `wgpu` Rust types.
//!
//! The numeric values of the C enums follow the WebGPU C header, while the
//! Rust enums in `wgpu-types` use their own discriminant order.  Every enum is
//! therefore translated explicitly by name.

use std::ffi::{CStr, c_char, c_void};

use wgpu as w;

use crate::bindings as b;

pub unsafe fn str_view(view: b::WGPUStringView) -> String {
    if view.data.is_null() {
        return String::new();
    }
    let bytes = if view.length == usize::MAX {
        unsafe { CStr::from_ptr(view.data as *const c_char) }.to_bytes()
    } else {
        unsafe { std::slice::from_raw_parts(view.data.cast::<u8>(), view.length) }
    };
    String::from_utf8_lossy(bytes).into_owned()
}

pub unsafe fn opt_str_view(view: b::WGPUStringView) -> Option<String> {
    let s = unsafe { str_view(view) };
    if s.is_empty() { None } else { Some(s) }
}

pub fn c_view(s: &str) -> b::WGPUStringView {
    b::WGPUStringView { data: s.as_ptr() as *const c_char, length: s.len() }
}

pub unsafe fn bytes_from_raw(ptr: *const c_void, len: usize) -> Vec<u8> {
    if ptr.is_null() || len == 0 {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec()
}

// ---------------------------------------------------------------------------
// Bitflag groups
// ---------------------------------------------------------------------------

pub fn buffer_usage_from_c(v: b::WGPUBufferUsage) -> w::BufferUsages {
    let mut out = w::BufferUsages::empty();
    if v & b::WGPUBufferUsage_CopySrc != 0 {
        out |= w::BufferUsages::COPY_SRC;
    }
    if v & b::WGPUBufferUsage_CopyDst != 0 {
        out |= w::BufferUsages::COPY_DST;
    }
    if v & b::WGPUBufferUsage_Index != 0 {
        out |= w::BufferUsages::INDEX;
    }
    if v & b::WGPUBufferUsage_Vertex != 0 {
        out |= w::BufferUsages::VERTEX;
    }
    if v & b::WGPUBufferUsage_Uniform != 0 {
        out |= w::BufferUsages::UNIFORM;
    }
    if v & b::WGPUBufferUsage_Storage != 0 {
        out |= w::BufferUsages::STORAGE;
    }
    if v & b::WGPUBufferUsage_Indirect != 0 {
        out |= w::BufferUsages::INDIRECT;
    }
    if v & b::WGPUBufferUsage_QueryResolve != 0 {
        out |= w::BufferUsages::QUERY_RESOLVE;
    }
    if v & b::WGPUNativeBufferUsage_BlasInput != 0 {
        out |= w::BufferUsages::BLAS_INPUT;
    }
    if v & b::WGPUNativeBufferUsage_TlasInput != 0 {
        out |= w::BufferUsages::TLAS_INPUT;
    }
    if v & b::WGPUBufferUsage_MapRead != 0 {
        out |= w::BufferUsages::MAP_READ;
    }
    if v & b::WGPUBufferUsage_MapWrite != 0 {
        out |= w::BufferUsages::MAP_WRITE;
    }
    out
}

pub fn buffer_usage_to_c(v: w::BufferUsages) -> b::WGPUBufferUsage {
    let mut out = 0u64;
    if v.contains(w::BufferUsages::COPY_SRC) {
        out |= b::WGPUBufferUsage_CopySrc;
    }
    if v.contains(w::BufferUsages::COPY_DST) {
        out |= b::WGPUBufferUsage_CopyDst;
    }
    if v.contains(w::BufferUsages::INDEX) {
        out |= b::WGPUBufferUsage_Index;
    }
    if v.contains(w::BufferUsages::VERTEX) {
        out |= b::WGPUBufferUsage_Vertex;
    }
    if v.contains(w::BufferUsages::UNIFORM) {
        out |= b::WGPUBufferUsage_Uniform;
    }
    if v.contains(w::BufferUsages::STORAGE) {
        out |= b::WGPUBufferUsage_Storage;
    }
    if v.contains(w::BufferUsages::INDIRECT) {
        out |= b::WGPUBufferUsage_Indirect;
    }
    if v.contains(w::BufferUsages::QUERY_RESOLVE) {
        out |= b::WGPUBufferUsage_QueryResolve;
    }
    if v.contains(w::BufferUsages::BLAS_INPUT) {
        out |= b::WGPUNativeBufferUsage_BlasInput;
    }
    if v.contains(w::BufferUsages::TLAS_INPUT) {
        out |= b::WGPUNativeBufferUsage_TlasInput;
    }
    if v.contains(w::BufferUsages::MAP_READ) {
        out |= b::WGPUBufferUsage_MapRead;
    }
    if v.contains(w::BufferUsages::MAP_WRITE) {
        out |= b::WGPUBufferUsage_MapWrite;
    }
    out
}

pub fn texture_usage_from_c(v: b::WGPUTextureUsage) -> w::TextureUsages {
    let mut out = w::TextureUsages::empty();
    if v & b::WGPUTextureUsage_CopySrc != 0 {
        out |= w::TextureUsages::COPY_SRC;
    }
    if v & b::WGPUTextureUsage_CopyDst != 0 {
        out |= w::TextureUsages::COPY_DST;
    }
    if v & b::WGPUTextureUsage_TextureBinding != 0 {
        out |= w::TextureUsages::TEXTURE_BINDING;
    }
    if v & b::WGPUTextureUsage_StorageBinding != 0 {
        out |= w::TextureUsages::STORAGE_BINDING;
    }
    if v & b::WGPUTextureUsage_RenderAttachment != 0 {
        out |= w::TextureUsages::RENDER_ATTACHMENT;
    }
    if v & b::WGPUTextureUsage_TransientAttachment != 0 {
        out |= w::TextureUsages::TRANSIENT_ATTACHMENT;
    }
    out
}

pub fn texture_usage_to_c(v: w::TextureUsages) -> b::WGPUTextureUsage {
    let mut out = 0u64;
    if v.contains(w::TextureUsages::COPY_SRC) {
        out |= b::WGPUTextureUsage_CopySrc;
    }
    if v.contains(w::TextureUsages::COPY_DST) {
        out |= b::WGPUTextureUsage_CopyDst;
    }
    if v.contains(w::TextureUsages::TEXTURE_BINDING) {
        out |= b::WGPUTextureUsage_TextureBinding;
    }
    if v.contains(w::TextureUsages::STORAGE_BINDING) {
        out |= b::WGPUTextureUsage_StorageBinding;
    }
    if v.contains(w::TextureUsages::RENDER_ATTACHMENT) {
        out |= b::WGPUTextureUsage_RenderAttachment;
    }
    if v.contains(w::TextureUsages::TRANSIENT_ATTACHMENT) {
        out |= b::WGPUTextureUsage_TransientAttachment;
    }
    out
}

pub fn shader_stage_from_c(v: b::WGPUShaderStage) -> w::ShaderStages {
    let mut out = w::ShaderStages::empty();
    if v & b::WGPUShaderStage_Vertex != 0 {
        out |= w::ShaderStages::VERTEX;
    }
    if v & b::WGPUShaderStage_Fragment != 0 {
        out |= w::ShaderStages::FRAGMENT;
    }
    if v & b::WGPUShaderStage_Compute != 0 {
        out |= w::ShaderStages::COMPUTE;
    }
    out
}

pub fn color_write_from_c(v: b::WGPUColorWriteMask) -> w::ColorWrites {
    let mut out = w::ColorWrites::empty();
    if v & b::WGPUColorWriteMask_Red != 0 {
        out |= w::ColorWrites::RED;
    }
    if v & b::WGPUColorWriteMask_Green != 0 {
        out |= w::ColorWrites::GREEN;
    }
    if v & b::WGPUColorWriteMask_Blue != 0 {
        out |= w::ColorWrites::BLUE;
    }
    if v & b::WGPUColorWriteMask_Alpha != 0 {
        out |= w::ColorWrites::ALPHA;
    }
    out
}

pub fn map_mode_from_c(v: b::WGPUMapMode) -> w::MapMode {
    if v & b::WGPUMapMode_Write != 0 { w::MapMode::Write } else { w::MapMode::Read }
}

// ---------------------------------------------------------------------------
// Enumerations
// ---------------------------------------------------------------------------

pub fn backend_mask_from_c(backends: b::WGPUInstanceBackend) -> w::Backends {
    if backends == 0 || backends == b::WGPUInstanceBackend_All {
        return w::Backends::VULKAN | w::Backends::METAL | w::Backends::DX12 | w::Backends::GL;
    }
    let mut out = w::Backends::empty();
    if backends & b::WGPUInstanceBackend_Vulkan != 0 {
        out |= w::Backends::VULKAN;
    }
    if backends & b::WGPUInstanceBackend_GL != 0 {
        out |= w::Backends::GL;
    }
    if backends & b::WGPUInstanceBackend_Metal != 0 {
        out |= w::Backends::METAL;
    }
    if backends & b::WGPUInstanceBackend_DX12 != 0 {
        out |= w::Backends::DX12;
    }
    out
}

pub fn backend_from_c(backend_type: b::WGPUBackendType) -> Option<w::Backend> {
    match backend_type as u32 {
        x if x == b::WGPUBackendType_D3D12 as u32 => Some(w::Backend::Dx12),
        x if x == b::WGPUBackendType_Metal as u32 => Some(w::Backend::Metal),
        x if x == b::WGPUBackendType_Vulkan as u32 => Some(w::Backend::Vulkan),
        x if x == b::WGPUBackendType_OpenGL as u32 || x == b::WGPUBackendType_OpenGLES as u32 => Some(w::Backend::Gl),
        _ => None,
    }
}

pub fn backend_type_to_c(backend: w::Backend) -> b::WGPUBackendType {
    match backend {
        w::Backend::Vulkan => b::WGPUBackendType_Vulkan,
        w::Backend::Metal => b::WGPUBackendType_Metal,
        w::Backend::Dx12 => b::WGPUBackendType_D3D12,
        w::Backend::Gl => {
            if cfg!(target_os = "android") {
                b::WGPUBackendType_OpenGLES
            } else {
                b::WGPUBackendType_OpenGL
            }
        }
        w::Backend::Noop | w::Backend::BrowserWebGpu => b::WGPUBackendType_Undefined,
    }
}

pub fn power_preference_from_c(v: b::WGPUPowerPreference) -> w::PowerPreference {
    match v as u32 {
        x if x == b::WGPUPowerPreference_LowPower as u32 => w::PowerPreference::LowPower,
        x if x == b::WGPUPowerPreference_HighPerformance as u32 => w::PowerPreference::HighPerformance,
        _ => w::PowerPreference::None,
    }
}

pub fn adapter_type_to_c(v: w::DeviceType) -> b::WGPUAdapterType {
    match v {
        w::DeviceType::DiscreteGpu => b::WGPUAdapterType_DiscreteGPU,
        w::DeviceType::IntegratedGpu => b::WGPUAdapterType_IntegratedGPU,
        w::DeviceType::Cpu => b::WGPUAdapterType_CPU,
        w::DeviceType::VirtualGpu | w::DeviceType::Other => b::WGPUAdapterType_Unknown,
    }
}

/// Map every feature name the v29 headers plus additive native extensions can represent to wgpu 31.
pub fn feature_from_c(v: b::WGPUFeatureName) -> Option<w::Features> {
    let v = v as u32;
    Some(match v {
        // WebGPU feature names.
        x if x == b::WGPUFeatureName_CoreFeaturesAndLimits as u32 => w::Features::empty(),
        x if x == b::WGPUFeatureName_DepthClipControl as u32 => w::Features::DEPTH_CLIP_CONTROL,
        x if x == b::WGPUFeatureName_Depth32FloatStencil8 as u32 => w::Features::DEPTH32FLOAT_STENCIL8,
        x if x == b::WGPUFeatureName_TextureCompressionBC as u32 => w::Features::TEXTURE_COMPRESSION_BC,
        x if x == b::WGPUFeatureName_TextureCompressionBCSliced3D as u32 => {
            w::Features::TEXTURE_COMPRESSION_BC_SLICED_3D
        }
        x if x == b::WGPUFeatureName_TextureCompressionETC2 as u32 => w::Features::TEXTURE_COMPRESSION_ETC2,
        x if x == b::WGPUFeatureName_TextureCompressionASTC as u32 => w::Features::TEXTURE_COMPRESSION_ASTC,
        x if x == b::WGPUFeatureName_TextureCompressionASTCSliced3D as u32 => {
            w::Features::TEXTURE_COMPRESSION_ASTC_SLICED_3D
        }
        x if x == b::WGPUFeatureName_TimestampQuery as u32 => w::Features::TIMESTAMP_QUERY,
        x if x == b::WGPUFeatureName_IndirectFirstInstance as u32 => w::Features::INDIRECT_FIRST_INSTANCE,
        x if x == b::WGPUFeatureName_ShaderF16 as u32 => w::Features::SHADER_F16,
        x if x == b::WGPUFeatureName_RG11B10UfloatRenderable as u32 => w::Features::RG11B10UFLOAT_RENDERABLE,
        x if x == b::WGPUFeatureName_BGRA8UnormStorage as u32 => w::Features::BGRA8UNORM_STORAGE,
        x if x == b::WGPUFeatureName_Float32Filterable as u32 => w::Features::FLOAT32_FILTERABLE,
        x if x == b::WGPUFeatureName_Float32Blendable as u32 => w::Features::FLOAT32_BLENDABLE,
        x if x == b::WGPUFeatureName_ClipDistances as u32 => w::Features::CLIP_DISTANCES,
        x if x == b::WGPUFeatureName_DualSourceBlending as u32 => w::Features::DUAL_SOURCE_BLENDING,
        x if x == b::WGPUFeatureName_Subgroups as u32 => w::Features::SUBGROUP,
        x if x == b::WGPUFeatureName_PrimitiveIndex as u32 => w::Features::PRIMITIVE_INDEX,
        x if x == b::WGPUFeatureName_TextureComponentSwizzle as u32 => w::Features::TEXTURE_COMPONENT_SWIZZLE,
        // WebGPU feature names with no wgpu 31 bit are reported unsupported.
        // WGPUNativeFeature extensions.
        x if x == b::WGPUNativeFeature_Immediates as u32 => w::Features::IMMEDIATES,
        x if x == b::WGPUNativeFeature_TextureAdapterSpecificFormatFeatures as u32 => {
            w::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        }
        x if x == b::WGPUNativeFeature_MultiDrawIndirectCount as u32 => w::Features::MULTI_DRAW_INDIRECT_COUNT,
        x if x == b::WGPUNativeFeature_VertexWritableStorage as u32 => w::Features::VERTEX_WRITABLE_STORAGE,
        x if x == b::WGPUNativeFeature_TextureBindingArray as u32 => w::Features::TEXTURE_BINDING_ARRAY,
        x if x == b::WGPUNativeFeature_SampledTextureAndStorageBufferArrayNonUniformIndexing as u32 => {
            w::Features::SAMPLED_TEXTURE_AND_STORAGE_BUFFER_ARRAY_NON_UNIFORM_INDEXING
        }
        x if x == b::WGPUNativeFeature_PipelineStatisticsQuery as u32 => w::Features::PIPELINE_STATISTICS_QUERY,
        x if x == b::WGPUNativeFeature_StorageResourceBindingArray as u32 => {
            w::Features::STORAGE_RESOURCE_BINDING_ARRAY
        }
        x if x == b::WGPUNativeFeature_PartiallyBoundBindingArray as u32 => w::Features::PARTIALLY_BOUND_BINDING_ARRAY,
        x if x == b::WGPUNativeFeature_TextureFormat16bitNorm as u32 => w::Features::TEXTURE_FORMAT_16BIT_NORM,
        x if x == b::WGPUNativeFeature_TextureCompressionAstcHdr as u32 => w::Features::TEXTURE_COMPRESSION_ASTC_HDR,
        x if x == b::WGPUNativeFeature_MappablePrimaryBuffers as u32 => w::Features::MAPPABLE_PRIMARY_BUFFERS,
        x if x == b::WGPUNativeFeature_BufferBindingArray as u32 => w::Features::BUFFER_BINDING_ARRAY,
        x if x == b::WGPUNativeFeature_StorageTextureArrayNonUniformIndexing as u32 => {
            w::Features::STORAGE_TEXTURE_ARRAY_NON_UNIFORM_INDEXING
        }
        x if x == b::WGPUNativeFeature_AddressModeClampToZero as u32 => w::Features::ADDRESS_MODE_CLAMP_TO_ZERO,
        x if x == b::WGPUNativeFeature_AddressModeClampToBorder as u32 => w::Features::ADDRESS_MODE_CLAMP_TO_BORDER,
        x if x == b::WGPUNativeFeature_PolygonModeLine as u32 => w::Features::POLYGON_MODE_LINE,
        x if x == b::WGPUNativeFeature_PolygonModePoint as u32 => w::Features::POLYGON_MODE_POINT,
        x if x == b::WGPUNativeFeature_ConservativeRasterization as u32 => w::Features::CONSERVATIVE_RASTERIZATION,
        x if x == b::WGPUNativeFeature_ClearTexture as u32 => w::Features::CLEAR_TEXTURE,
        x if x == b::WGPUNativeFeature_Multiview as u32 => w::Features::MULTIVIEW,
        x if x == b::WGPUNativeFeature_VertexAttribute64bit as u32 => w::Features::VERTEX_ATTRIBUTE_64BIT,
        x if x == b::WGPUNativeFeature_TextureFormatNv12 as u32 => w::Features::TEXTURE_FORMAT_NV12,
        x if x == b::WGPUNativeFeature_RayQuery as u32 => w::Features::EXPERIMENTAL_RAY_QUERY,
        x if x == b::WGPUNativeFeature_ShaderF64 as u32 => w::Features::SHADER_F64,
        x if x == b::WGPUNativeFeature_ShaderI16 as u32 => w::Features::SHADER_I16,
        x if x == b::WGPUNativeFeature_ShaderEarlyDepthTest as u32 => w::Features::SHADER_EARLY_DEPTH_TEST,
        x if x == b::WGPUNativeFeature_Subgroup as u32 => w::Features::SUBGROUP,
        x if x == b::WGPUNativeFeature_SubgroupVertex as u32 => w::Features::SUBGROUP_VERTEX,
        x if x == b::WGPUNativeFeature_SubgroupBarrier as u32 => w::Features::SUBGROUP_BARRIER,
        x if x == b::WGPUNativeFeature_TimestampQueryInsideEncoders as u32 => {
            w::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS
        }
        x if x == b::WGPUNativeFeature_TimestampQueryInsidePasses as u32 => w::Features::TIMESTAMP_QUERY_INSIDE_PASSES,
        x if x == b::WGPUNativeFeature_ShaderInt64 as u32 => w::Features::SHADER_INT64,
        x if x == b::WGPUNativeFeature_ShaderFloat32Atomic as u32 => w::Features::SHADER_FLOAT32_ATOMIC,
        x if x == b::WGPUNativeFeature_TextureAtomic as u32 => w::Features::TEXTURE_ATOMIC,
        x if x == b::WGPUNativeFeature_TextureFormatP010 as u32 => w::Features::TEXTURE_FORMAT_P010,
        x if x == b::WGPUNativeFeature_ExternalTexture as u32 => w::Features::EXTERNAL_TEXTURE,
        x if x == b::WGPUNativeFeature_PipelineCache as u32 => w::Features::PIPELINE_CACHE,
        x if x == b::WGPUNativeFeature_ShaderInt64AtomicMinMax as u32 => w::Features::SHADER_INT64_ATOMIC_MIN_MAX,
        x if x == b::WGPUNativeFeature_ShaderInt64AtomicAllOps as u32 => w::Features::SHADER_INT64_ATOMIC_ALL_OPS,
        x if x == b::WGPUNativeFeature_TextureInt64Atomic as u32 => w::Features::TEXTURE_INT64_ATOMIC,
        x if x == b::WGPUNativeFeature_UniformBufferBindingArrays as u32 => w::Features::UNIFORM_BUFFER_BINDING_ARRAYS,
        x if x == b::WGPUNativeFeature_MeshShader as u32 => w::Features::EXPERIMENTAL_MESH_SHADER,
        x if x == b::WGPUNativeFeature_RayHitVertexReturn as u32 => w::Features::EXPERIMENTAL_RAY_HIT_VERTEX_RETURN,
        x if x == b::WGPUNativeFeature_MeshShaderMultiview as u32 => w::Features::EXPERIMENTAL_MESH_SHADER_MULTIVIEW,
        x if x == b::WGPUNativeFeature_ExtendedAccelerationStructureVertexFormats as u32 => {
            w::Features::EXTENDED_ACCELERATION_STRUCTURE_VERTEX_FORMATS
        }
        x if x == b::WGPUNativeFeature_PassthroughShaders as u32 => w::Features::PASSTHROUGH_SHADERS,
        x if x == b::WGPUNativeFeature_ShaderBarycentrics as u32 => w::Features::SHADER_BARYCENTRICS,
        x if x == b::WGPUNativeFeature_SelectiveMultiview as u32 => w::Features::SELECTIVE_MULTIVIEW,
        x if x == b::WGPUNativeFeature_MeshShaderPoints as u32 => w::Features::EXPERIMENTAL_MESH_SHADER_POINTS,
        x if x == b::WGPUNativeFeature_MultisampleArray as u32 => w::Features::MULTISAMPLE_ARRAY,
        x if x == b::WGPUNativeFeature_CooperativeMatrix as u32 => w::Features::EXPERIMENTAL_COOPERATIVE_MATRIX,
        x if x == b::WGPUNativeFeature_ShaderPerVertex as u32 => w::Features::SHADER_PER_VERTEX,
        x if x == b::WGPUNativeFeature_ShaderDrawIndex as u32 => w::Features::SHADER_DRAW_INDEX,
        x if x == b::WGPUNativeFeature_AccelerationStructureBindingArray as u32 => {
            w::Features::ACCELERATION_STRUCTURE_BINDING_ARRAY
        }
        x if x == b::WGPUNativeFeature_MemoryDecorationCoherent as u32 => w::Features::MEMORY_DECORATION_COHERENT,
        x if x == b::WGPUNativeFeature_MemoryDecorationVolatile as u32 => w::Features::MEMORY_DECORATION_VOLATILE,
        x if x == b::WGPUNativeFeature_RayTracingPipelines as u32 => w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES,
        x if x == b::WGPUNativeFeature_RayTracingInvocationReorder as u32 => {
            w::Features::EXPERIMENTAL_RAY_TRACING_INVOCATION_REORDER
        }
        x if x == b::WGPUNativeFeature_RayTracingPipelinesIndirect as u32 => {
            w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES_INDIRECT
        }
        _ => return None,
    })
}

/// Enumerate all known WebGPU feature name values in the C ABI.
pub fn all_feature_names() -> Vec<b::WGPUFeatureName> {
    let mut names: Vec<b::WGPUFeatureName> = vec![
        b::WGPUFeatureName_CoreFeaturesAndLimits,
        b::WGPUFeatureName_DepthClipControl,
        b::WGPUFeatureName_Depth32FloatStencil8,
        b::WGPUFeatureName_TextureCompressionBC,
        b::WGPUFeatureName_TextureCompressionBCSliced3D,
        b::WGPUFeatureName_TextureCompressionETC2,
        b::WGPUFeatureName_TextureCompressionASTC,
        b::WGPUFeatureName_TextureCompressionASTCSliced3D,
        b::WGPUFeatureName_TimestampQuery,
        b::WGPUFeatureName_IndirectFirstInstance,
        b::WGPUFeatureName_ShaderF16,
        b::WGPUFeatureName_RG11B10UfloatRenderable,
        b::WGPUFeatureName_BGRA8UnormStorage,
        b::WGPUFeatureName_Float32Filterable,
        b::WGPUFeatureName_Float32Blendable,
        b::WGPUFeatureName_ClipDistances,
        b::WGPUFeatureName_DualSourceBlending,
        b::WGPUFeatureName_Subgroups,
        b::WGPUFeatureName_PrimitiveIndex,
        b::WGPUFeatureName_TextureComponentSwizzle,
        b::WGPUNativeFeature_Immediates,
        b::WGPUNativeFeature_TextureAdapterSpecificFormatFeatures,
        b::WGPUNativeFeature_MultiDrawIndirectCount,
        b::WGPUNativeFeature_VertexWritableStorage,
        b::WGPUNativeFeature_TextureBindingArray,
        b::WGPUNativeFeature_SampledTextureAndStorageBufferArrayNonUniformIndexing,
        b::WGPUNativeFeature_PipelineStatisticsQuery,
        b::WGPUNativeFeature_StorageResourceBindingArray,
        b::WGPUNativeFeature_PartiallyBoundBindingArray,
        b::WGPUNativeFeature_TextureFormat16bitNorm,
        b::WGPUNativeFeature_TextureCompressionAstcHdr,
        b::WGPUNativeFeature_MappablePrimaryBuffers,
        b::WGPUNativeFeature_BufferBindingArray,
        b::WGPUNativeFeature_StorageTextureArrayNonUniformIndexing,
        b::WGPUNativeFeature_AddressModeClampToZero,
        b::WGPUNativeFeature_AddressModeClampToBorder,
        b::WGPUNativeFeature_PolygonModeLine,
        b::WGPUNativeFeature_PolygonModePoint,
        b::WGPUNativeFeature_ConservativeRasterization,
        b::WGPUNativeFeature_ClearTexture,
        b::WGPUNativeFeature_Multiview,
        b::WGPUNativeFeature_VertexAttribute64bit,
        b::WGPUNativeFeature_TextureFormatNv12,
        b::WGPUNativeFeature_RayQuery,
        b::WGPUNativeFeature_ShaderF64,
        b::WGPUNativeFeature_ShaderI16,
        b::WGPUNativeFeature_ShaderEarlyDepthTest,
        b::WGPUNativeFeature_Subgroup,
        b::WGPUNativeFeature_SubgroupVertex,
        b::WGPUNativeFeature_SubgroupBarrier,
        b::WGPUNativeFeature_TimestampQueryInsideEncoders,
        b::WGPUNativeFeature_TimestampQueryInsidePasses,
        b::WGPUNativeFeature_ShaderInt64,
        b::WGPUNativeFeature_ShaderFloat32Atomic,
        b::WGPUNativeFeature_TextureAtomic,
        b::WGPUNativeFeature_TextureFormatP010,
        b::WGPUNativeFeature_ExternalTexture,
        b::WGPUNativeFeature_PipelineCache,
        b::WGPUNativeFeature_ShaderInt64AtomicMinMax,
        b::WGPUNativeFeature_ShaderInt64AtomicAllOps,
        b::WGPUNativeFeature_TextureInt64Atomic,
        b::WGPUNativeFeature_UniformBufferBindingArrays,
        b::WGPUNativeFeature_MeshShader,
        b::WGPUNativeFeature_RayHitVertexReturn,
        b::WGPUNativeFeature_MeshShaderMultiview,
        b::WGPUNativeFeature_ExtendedAccelerationStructureVertexFormats,
        b::WGPUNativeFeature_PassthroughShaders,
        b::WGPUNativeFeature_ShaderBarycentrics,
        b::WGPUNativeFeature_SelectiveMultiview,
        b::WGPUNativeFeature_MeshShaderPoints,
        b::WGPUNativeFeature_MultisampleArray,
        b::WGPUNativeFeature_CooperativeMatrix,
        b::WGPUNativeFeature_ShaderPerVertex,
        b::WGPUNativeFeature_ShaderDrawIndex,
        b::WGPUNativeFeature_AccelerationStructureBindingArray,
        b::WGPUNativeFeature_MemoryDecorationCoherent,
        b::WGPUNativeFeature_MemoryDecorationVolatile,
        b::WGPUNativeFeature_RayTracingPipelines,
        b::WGPUNativeFeature_RayTracingInvocationReorder,
        b::WGPUNativeFeature_RayTracingPipelinesIndirect,
    ];
    names.retain(|name| feature_from_c(*name).is_some());
    names
}

/// Every experimental feature bit governed by wgpu's ExperimentalFeatures token.
pub fn experimental_feature_mask() -> w::Features {
    w::Features::EXPERIMENTAL_RAY_QUERY
        | w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES
        | w::Features::EXPERIMENTAL_RAY_TRACING_INVOCATION_REORDER
        | w::Features::EXPERIMENTAL_RAY_TRACING_PIPELINES_INDIRECT
        | w::Features::EXPERIMENTAL_RAY_HIT_VERTEX_RETURN
        | w::Features::EXPERIMENTAL_MESH_SHADER
        | w::Features::EXPERIMENTAL_MESH_SHADER_MULTIVIEW
        | w::Features::EXPERIMENTAL_MESH_SHADER_POINTS
        | w::Features::EXPERIMENTAL_COOPERATIVE_MATRIX
}

pub fn acceleration_structure_flags_from_c(v: b::WGPUAccelerationStructureFlags) -> w::AccelerationStructureFlags {
    let mut out = w::AccelerationStructureFlags::empty();
    if v & b::WGPUAccelerationStructureFlags_AllowUpdate != 0 {
        out |= w::AccelerationStructureFlags::ALLOW_UPDATE;
    }
    if v & b::WGPUAccelerationStructureFlags_AllowCompaction != 0 {
        out |= w::AccelerationStructureFlags::ALLOW_COMPACTION;
    }
    if v & b::WGPUAccelerationStructureFlags_PreferFastTrace != 0 {
        out |= w::AccelerationStructureFlags::PREFER_FAST_TRACE;
    }
    if v & b::WGPUAccelerationStructureFlags_PreferFastBuild != 0 {
        out |= w::AccelerationStructureFlags::PREFER_FAST_BUILD;
    }
    if v & b::WGPUAccelerationStructureFlags_LowMemory != 0 {
        out |= w::AccelerationStructureFlags::LOW_MEMORY;
    }
    if v & b::WGPUAccelerationStructureFlags_UseTransform != 0 {
        out |= w::AccelerationStructureFlags::USE_TRANSFORM;
    }
    if v & b::WGPUAccelerationStructureFlags_AllowRayHitVertexReturn != 0 {
        out |= w::AccelerationStructureFlags::ALLOW_RAY_HIT_VERTEX_RETURN;
    }
    out
}

pub fn acceleration_structure_instance_flags_from_c(
    v: b::WGPUAccelerationStructureInstanceFlags,
) -> w::AccelerationStructureInstanceFlags {
    let mut out = w::AccelerationStructureInstanceFlags::empty();
    if v & b::WGPUAccelerationStructureInstanceFlags_FrontFaceCcw != 0 {
        out |= w::AccelerationStructureInstanceFlags::FRONT_FACE_CCW;
    }
    if v & b::WGPUAccelerationStructureInstanceFlags_ForceOpaque != 0 {
        out |= w::AccelerationStructureInstanceFlags::FORCE_OPAQUE;
    }
    if v & b::WGPUAccelerationStructureInstanceFlags_ForceNoOpaque != 0 {
        out |= w::AccelerationStructureInstanceFlags::FORCE_NO_OPAQUE;
    }
    out
}

pub fn acceleration_structure_geometry_flags_from_c(
    v: b::WGPUAccelerationStructureGeometryFlags,
) -> w::AccelerationStructureGeometryFlags {
    let mut out = w::AccelerationStructureGeometryFlags::empty();
    if v & b::WGPUAccelerationStructureGeometryFlags_Opaque != 0 {
        out |= w::AccelerationStructureGeometryFlags::OPAQUE;
    }
    if v & b::WGPUAccelerationStructureGeometryFlags_NoDuplicateAnyHitInvocation != 0 {
        out |= w::AccelerationStructureGeometryFlags::NO_DUPLICATE_ANY_HIT_INVOCATION;
    }
    out
}

pub fn acceleration_structure_update_mode_from_c(
    v: b::WGPUAccelerationStructureUpdateMode,
) -> Option<w::AccelerationStructureUpdateMode> {
    match v as u32 {
        x if x == b::WGPUAccelerationStructureUpdateMode_Build as u32 => {
            Some(w::AccelerationStructureUpdateMode::Build)
        }
        x if x == b::WGPUAccelerationStructureUpdateMode_PreferUpdate as u32 => {
            Some(w::AccelerationStructureUpdateMode::PreferUpdate)
        }
        _ => None,
    }
}

pub fn texture_format_from_c(v: b::WGPUTextureFormat) -> Option<w::TextureFormat> {
    use w::TextureFormat as T;
    let v = v as u32;
    Some(match v {
        x if x == b::WGPUTextureFormat_R8Unorm as u32 => T::R8Unorm,
        x if x == b::WGPUTextureFormat_R8Snorm as u32 => T::R8Snorm,
        x if x == b::WGPUTextureFormat_R8Uint as u32 => T::R8Uint,
        x if x == b::WGPUTextureFormat_R8Sint as u32 => T::R8Sint,
        x if x == b::WGPUTextureFormat_R16Uint as u32 => T::R16Uint,
        x if x == b::WGPUTextureFormat_R16Sint as u32 => T::R16Sint,
        x if x == b::WGPUTextureFormat_R16Unorm as u32 => T::R16Unorm,
        x if x == b::WGPUTextureFormat_R16Snorm as u32 => T::R16Snorm,
        x if x == b::WGPUTextureFormat_R16Float as u32 => T::R16Float,
        x if x == b::WGPUTextureFormat_RG8Unorm as u32 => T::Rg8Unorm,
        x if x == b::WGPUTextureFormat_RG8Snorm as u32 => T::Rg8Snorm,
        x if x == b::WGPUTextureFormat_RG8Uint as u32 => T::Rg8Uint,
        x if x == b::WGPUTextureFormat_RG8Sint as u32 => T::Rg8Sint,
        x if x == b::WGPUTextureFormat_R32Uint as u32 => T::R32Uint,
        x if x == b::WGPUTextureFormat_R32Sint as u32 => T::R32Sint,
        x if x == b::WGPUTextureFormat_R32Float as u32 => T::R32Float,
        x if x == b::WGPUTextureFormat_RG16Uint as u32 => T::Rg16Uint,
        x if x == b::WGPUTextureFormat_RG16Sint as u32 => T::Rg16Sint,
        x if x == b::WGPUTextureFormat_RG16Unorm as u32 => T::Rg16Unorm,
        x if x == b::WGPUTextureFormat_RG16Snorm as u32 => T::Rg16Snorm,
        x if x == b::WGPUTextureFormat_RG16Float as u32 => T::Rg16Float,
        x if x == b::WGPUTextureFormat_RGBA8Unorm as u32 => T::Rgba8Unorm,
        x if x == b::WGPUTextureFormat_RGBA8UnormSrgb as u32 => T::Rgba8UnormSrgb,
        x if x == b::WGPUTextureFormat_RGBA8Snorm as u32 => T::Rgba8Snorm,
        x if x == b::WGPUTextureFormat_RGBA8Uint as u32 => T::Rgba8Uint,
        x if x == b::WGPUTextureFormat_RGBA8Sint as u32 => T::Rgba8Sint,
        x if x == b::WGPUTextureFormat_BGRA8Unorm as u32 => T::Bgra8Unorm,
        x if x == b::WGPUTextureFormat_BGRA8UnormSrgb as u32 => T::Bgra8UnormSrgb,
        x if x == b::WGPUTextureFormat_RGB10A2Uint as u32 => T::Rgb10a2Uint,
        x if x == b::WGPUTextureFormat_RGB10A2Unorm as u32 => T::Rgb10a2Unorm,
        x if x == b::WGPUTextureFormat_RG11B10Ufloat as u32 => T::Rg11b10Ufloat,
        x if x == b::WGPUTextureFormat_RGB9E5Ufloat as u32 => T::Rgb9e5Ufloat,
        x if x == b::WGPUTextureFormat_RG32Float as u32 => T::Rg32Float,
        x if x == b::WGPUTextureFormat_RG32Uint as u32 => T::Rg32Uint,
        x if x == b::WGPUTextureFormat_RG32Sint as u32 => T::Rg32Sint,
        x if x == b::WGPUTextureFormat_RGBA16Unorm as u32 => T::Rgba16Unorm,
        x if x == b::WGPUTextureFormat_RGBA16Snorm as u32 => T::Rgba16Snorm,
        x if x == b::WGPUTextureFormat_RGBA16Uint as u32 => T::Rgba16Uint,
        x if x == b::WGPUTextureFormat_RGBA16Sint as u32 => T::Rgba16Sint,
        x if x == b::WGPUTextureFormat_RGBA16Float as u32 => T::Rgba16Float,
        x if x == b::WGPUTextureFormat_RGBA32Float as u32 => T::Rgba32Float,
        x if x == b::WGPUTextureFormat_RGBA32Uint as u32 => T::Rgba32Uint,
        x if x == b::WGPUTextureFormat_RGBA32Sint as u32 => T::Rgba32Sint,
        x if x == b::WGPUTextureFormat_Stencil8 as u32 => T::Stencil8,
        x if x == b::WGPUTextureFormat_Depth16Unorm as u32 => T::Depth16Unorm,
        x if x == b::WGPUTextureFormat_Depth24Plus as u32 => T::Depth24Plus,
        x if x == b::WGPUTextureFormat_Depth24PlusStencil8 as u32 => T::Depth24PlusStencil8,
        x if x == b::WGPUTextureFormat_Depth32Float as u32 => T::Depth32Float,
        x if x == b::WGPUTextureFormat_Depth32FloatStencil8 as u32 => T::Depth32FloatStencil8,
        x if x == b::WGPUTextureFormat_BC1RGBAUnorm as u32 => T::Bc1RgbaUnorm,
        x if x == b::WGPUTextureFormat_BC1RGBAUnormSrgb as u32 => T::Bc1RgbaUnormSrgb,
        x if x == b::WGPUTextureFormat_BC2RGBAUnorm as u32 => T::Bc2RgbaUnorm,
        x if x == b::WGPUTextureFormat_BC2RGBAUnormSrgb as u32 => T::Bc2RgbaUnormSrgb,
        x if x == b::WGPUTextureFormat_BC3RGBAUnorm as u32 => T::Bc3RgbaUnorm,
        x if x == b::WGPUTextureFormat_BC3RGBAUnormSrgb as u32 => T::Bc3RgbaUnormSrgb,
        x if x == b::WGPUTextureFormat_BC4RUnorm as u32 => T::Bc4RUnorm,
        x if x == b::WGPUTextureFormat_BC4RSnorm as u32 => T::Bc4RSnorm,
        x if x == b::WGPUTextureFormat_BC5RGUnorm as u32 => T::Bc5RgUnorm,
        x if x == b::WGPUTextureFormat_BC5RGSnorm as u32 => T::Bc5RgSnorm,
        x if x == b::WGPUTextureFormat_BC6HRGBUfloat as u32 => T::Bc6hRgbUfloat,
        x if x == b::WGPUTextureFormat_BC6HRGBFloat as u32 => T::Bc6hRgbFloat,
        x if x == b::WGPUTextureFormat_BC7RGBAUnorm as u32 => T::Bc7RgbaUnorm,
        x if x == b::WGPUTextureFormat_BC7RGBAUnormSrgb as u32 => T::Bc7RgbaUnormSrgb,
        x if x == b::WGPUTextureFormat_ETC2RGB8Unorm as u32 => T::Etc2Rgb8Unorm,
        x if x == b::WGPUTextureFormat_ETC2RGB8UnormSrgb as u32 => T::Etc2Rgb8UnormSrgb,
        x if x == b::WGPUTextureFormat_ETC2RGB8A1Unorm as u32 => T::Etc2Rgb8A1Unorm,
        x if x == b::WGPUTextureFormat_ETC2RGB8A1UnormSrgb as u32 => T::Etc2Rgb8A1UnormSrgb,
        x if x == b::WGPUTextureFormat_ETC2RGBA8Unorm as u32 => T::Etc2Rgba8Unorm,
        x if x == b::WGPUTextureFormat_ETC2RGBA8UnormSrgb as u32 => T::Etc2Rgba8UnormSrgb,
        x if x == b::WGPUTextureFormat_EACR11Unorm as u32 => T::EacR11Unorm,
        x if x == b::WGPUTextureFormat_EACR11Snorm as u32 => T::EacR11Snorm,
        x if x == b::WGPUTextureFormat_EACRG11Unorm as u32 => T::EacRg11Unorm,
        x if x == b::WGPUTextureFormat_EACRG11Snorm as u32 => T::EacRg11Snorm,
        x if x == b::WGPUTextureFormat_ASTC4x4Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B4x4, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC4x4UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B4x4, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC5x4Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B5x4, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC5x4UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B5x4, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC5x5Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B5x5, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC5x5UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B5x5, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC6x5Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B6x5, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC6x5UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B6x5, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC6x6Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B6x6, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC6x6UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B6x6, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC8x5Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B8x5, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC8x5UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B8x5, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC8x6Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B8x6, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC8x6UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B8x6, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC8x8Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B8x8, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC8x8UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B8x8, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC10x5Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B10x5, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC10x5UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B10x5, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC10x6Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B10x6, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC10x6UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B10x6, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC10x8Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B10x8, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC10x8UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B10x8, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC10x10Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B10x10, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC10x10UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B10x10, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC12x10Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B12x10, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC12x10UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B12x10, channel: w::AstcChannel::UnormSrgb }
        }
        x if x == b::WGPUTextureFormat_ASTC12x12Unorm as u32 => {
            T::Astc { block: w::AstcBlock::B12x12, channel: w::AstcChannel::Unorm }
        }
        x if x == b::WGPUTextureFormat_ASTC12x12UnormSrgb as u32 => {
            T::Astc { block: w::AstcBlock::B12x12, channel: w::AstcChannel::UnormSrgb }
        }
        _ => return None,
    })
}

pub fn texture_format_to_c(v: w::TextureFormat) -> b::WGPUTextureFormat {
    use w::TextureFormat as T;
    match v {
        T::R8Unorm => b::WGPUTextureFormat_R8Unorm,
        T::R8Snorm => b::WGPUTextureFormat_R8Snorm,
        T::R8Uint => b::WGPUTextureFormat_R8Uint,
        T::R8Sint => b::WGPUTextureFormat_R8Sint,
        T::R16Uint => b::WGPUTextureFormat_R16Uint,
        T::R16Sint => b::WGPUTextureFormat_R16Sint,
        T::R16Unorm => b::WGPUTextureFormat_R16Unorm,
        T::R16Snorm => b::WGPUTextureFormat_R16Snorm,
        T::R16Float => b::WGPUTextureFormat_R16Float,
        T::Rg8Unorm => b::WGPUTextureFormat_RG8Unorm,
        T::Rg8Snorm => b::WGPUTextureFormat_RG8Snorm,
        T::Rg8Uint => b::WGPUTextureFormat_RG8Uint,
        T::Rg8Sint => b::WGPUTextureFormat_RG8Sint,
        T::R32Uint => b::WGPUTextureFormat_R32Uint,
        T::R32Sint => b::WGPUTextureFormat_R32Sint,
        T::R32Float => b::WGPUTextureFormat_R32Float,
        T::Rg16Uint => b::WGPUTextureFormat_RG16Uint,
        T::Rg16Sint => b::WGPUTextureFormat_RG16Sint,
        T::Rg16Unorm => b::WGPUTextureFormat_RG16Unorm,
        T::Rg16Snorm => b::WGPUTextureFormat_RG16Snorm,
        T::Rg16Float => b::WGPUTextureFormat_RG16Float,
        T::Rgba8Unorm => b::WGPUTextureFormat_RGBA8Unorm,
        T::Rgba8UnormSrgb => b::WGPUTextureFormat_RGBA8UnormSrgb,
        T::Rgba8Snorm => b::WGPUTextureFormat_RGBA8Snorm,
        T::Rgba8Uint => b::WGPUTextureFormat_RGBA8Uint,
        T::Rgba8Sint => b::WGPUTextureFormat_RGBA8Sint,
        T::Bgra8Unorm => b::WGPUTextureFormat_BGRA8Unorm,
        T::Bgra8UnormSrgb => b::WGPUTextureFormat_BGRA8UnormSrgb,
        T::Rgb10a2Uint => b::WGPUTextureFormat_RGB10A2Uint,
        T::Rgb10a2Unorm => b::WGPUTextureFormat_RGB10A2Unorm,
        T::Rg11b10Ufloat => b::WGPUTextureFormat_RG11B10Ufloat,
        T::Rgb9e5Ufloat => b::WGPUTextureFormat_RGB9E5Ufloat,
        T::Rg32Float => b::WGPUTextureFormat_RG32Float,
        T::Rg32Uint => b::WGPUTextureFormat_RG32Uint,
        T::Rg32Sint => b::WGPUTextureFormat_RG32Sint,
        T::Rgba16Unorm => b::WGPUTextureFormat_RGBA16Unorm,
        T::Rgba16Snorm => b::WGPUTextureFormat_RGBA16Snorm,
        T::Rgba16Uint => b::WGPUTextureFormat_RGBA16Uint,
        T::Rgba16Sint => b::WGPUTextureFormat_RGBA16Sint,
        T::Rgba16Float => b::WGPUTextureFormat_RGBA16Float,
        T::Rgba32Float => b::WGPUTextureFormat_RGBA32Float,
        T::Rgba32Uint => b::WGPUTextureFormat_RGBA32Uint,
        T::Rgba32Sint => b::WGPUTextureFormat_RGBA32Sint,
        T::R64Uint => b::WGPUTextureFormat_Undefined,
        T::Stencil8 => b::WGPUTextureFormat_Stencil8,
        T::Depth16Unorm => b::WGPUTextureFormat_Depth16Unorm,
        T::Depth24Plus => b::WGPUTextureFormat_Depth24Plus,
        T::Depth24PlusStencil8 => b::WGPUTextureFormat_Depth24PlusStencil8,
        T::Depth32Float => b::WGPUTextureFormat_Depth32Float,
        T::Depth32FloatStencil8 => b::WGPUTextureFormat_Depth32FloatStencil8,
        T::Bc1RgbaUnorm => b::WGPUTextureFormat_BC1RGBAUnorm,
        T::Bc1RgbaUnormSrgb => b::WGPUTextureFormat_BC1RGBAUnormSrgb,
        T::Bc2RgbaUnorm => b::WGPUTextureFormat_BC2RGBAUnorm,
        T::Bc2RgbaUnormSrgb => b::WGPUTextureFormat_BC2RGBAUnormSrgb,
        T::Bc3RgbaUnorm => b::WGPUTextureFormat_BC3RGBAUnorm,
        T::Bc3RgbaUnormSrgb => b::WGPUTextureFormat_BC3RGBAUnormSrgb,
        T::Bc4RUnorm => b::WGPUTextureFormat_BC4RUnorm,
        T::Bc4RSnorm => b::WGPUTextureFormat_BC4RSnorm,
        T::Bc5RgUnorm => b::WGPUTextureFormat_BC5RGUnorm,
        T::Bc5RgSnorm => b::WGPUTextureFormat_BC5RGSnorm,
        T::Bc6hRgbUfloat => b::WGPUTextureFormat_BC6HRGBUfloat,
        T::Bc6hRgbFloat => b::WGPUTextureFormat_BC6HRGBFloat,
        T::Bc7RgbaUnorm => b::WGPUTextureFormat_BC7RGBAUnorm,
        T::Bc7RgbaUnormSrgb => b::WGPUTextureFormat_BC7RGBAUnormSrgb,
        T::Etc2Rgb8Unorm => b::WGPUTextureFormat_ETC2RGB8Unorm,
        T::Etc2Rgb8UnormSrgb => b::WGPUTextureFormat_ETC2RGB8UnormSrgb,
        T::Etc2Rgb8A1Unorm => b::WGPUTextureFormat_ETC2RGB8A1Unorm,
        T::Etc2Rgb8A1UnormSrgb => b::WGPUTextureFormat_ETC2RGB8A1UnormSrgb,
        T::Etc2Rgba8Unorm => b::WGPUTextureFormat_ETC2RGBA8Unorm,
        T::Etc2Rgba8UnormSrgb => b::WGPUTextureFormat_ETC2RGBA8UnormSrgb,
        T::EacR11Unorm => b::WGPUTextureFormat_EACR11Unorm,
        T::EacR11Snorm => b::WGPUTextureFormat_EACR11Snorm,
        T::EacRg11Unorm => b::WGPUTextureFormat_EACRG11Unorm,
        T::EacRg11Snorm => b::WGPUTextureFormat_EACRG11Snorm,
        T::Astc { block, channel } => astc_to_c(block, channel),
        T::NV12 => b::WGPUTextureFormat_Undefined,
        T::P010 => b::WGPUTextureFormat_Undefined,
    }
}

fn astc_to_c(block: w::AstcBlock, channel: w::AstcChannel) -> b::WGPUTextureFormat {
    use w::AstcBlock as B;
    use w::AstcChannel as C;
    let base = match block {
        B::B4x4 => b::WGPUTextureFormat_ASTC4x4Unorm,
        B::B5x4 => b::WGPUTextureFormat_ASTC5x4Unorm,
        B::B5x5 => b::WGPUTextureFormat_ASTC5x5Unorm,
        B::B6x5 => b::WGPUTextureFormat_ASTC6x5Unorm,
        B::B6x6 => b::WGPUTextureFormat_ASTC6x6Unorm,
        B::B8x5 => b::WGPUTextureFormat_ASTC8x5Unorm,
        B::B8x6 => b::WGPUTextureFormat_ASTC8x6Unorm,
        B::B8x8 => b::WGPUTextureFormat_ASTC8x8Unorm,
        B::B10x5 => b::WGPUTextureFormat_ASTC10x5Unorm,
        B::B10x6 => b::WGPUTextureFormat_ASTC10x6Unorm,
        B::B10x8 => b::WGPUTextureFormat_ASTC10x8Unorm,
        B::B10x10 => b::WGPUTextureFormat_ASTC10x10Unorm,
        B::B12x10 => b::WGPUTextureFormat_ASTC12x10Unorm,
        B::B12x12 => b::WGPUTextureFormat_ASTC12x12Unorm,
    };
    if channel == C::UnormSrgb { base + 1 } else { base }
}

pub fn texture_dimension_from_c(v: b::WGPUTextureDimension) -> w::TextureDimension {
    match v as u32 {
        x if x == b::WGPUTextureDimension_1D as u32 => w::TextureDimension::D1,
        x if x == b::WGPUTextureDimension_3D as u32 => w::TextureDimension::D3,
        _ => w::TextureDimension::D2,
    }
}

pub fn texture_view_dimension_from_c(v: b::WGPUTextureViewDimension) -> Option<w::TextureViewDimension> {
    match v as u32 {
        x if x == b::WGPUTextureViewDimension_1D as u32 => Some(w::TextureViewDimension::D1),
        x if x == b::WGPUTextureViewDimension_2D as u32 => Some(w::TextureViewDimension::D2),
        x if x == b::WGPUTextureViewDimension_2DArray as u32 => Some(w::TextureViewDimension::D2Array),
        x if x == b::WGPUTextureViewDimension_Cube as u32 => Some(w::TextureViewDimension::Cube),
        x if x == b::WGPUTextureViewDimension_CubeArray as u32 => Some(w::TextureViewDimension::CubeArray),
        x if x == b::WGPUTextureViewDimension_3D as u32 => Some(w::TextureViewDimension::D3),
        _ => None,
    }
}

pub fn texture_view_dimension_to_c(v: w::TextureViewDimension) -> b::WGPUTextureViewDimension {
    match v {
        w::TextureViewDimension::D1 => b::WGPUTextureViewDimension_1D,
        w::TextureViewDimension::D2 => b::WGPUTextureViewDimension_2D,
        w::TextureViewDimension::D2Array => b::WGPUTextureViewDimension_2DArray,
        w::TextureViewDimension::Cube => b::WGPUTextureViewDimension_Cube,
        w::TextureViewDimension::CubeArray => b::WGPUTextureViewDimension_CubeArray,
        w::TextureViewDimension::D3 => b::WGPUTextureViewDimension_3D,
    }
}

pub fn component_swizzle_from_c(v: b::WGPUComponentSwizzle, default: w::ComponentSwizzle) -> w::ComponentSwizzle {
    match v as u32 {
        x if x == b::WGPUComponentSwizzle_Zero as u32 => w::ComponentSwizzle::Zero,
        x if x == b::WGPUComponentSwizzle_One as u32 => w::ComponentSwizzle::One,
        x if x == b::WGPUComponentSwizzle_R as u32 => w::ComponentSwizzle::R,
        x if x == b::WGPUComponentSwizzle_G as u32 => w::ComponentSwizzle::G,
        x if x == b::WGPUComponentSwizzle_B as u32 => w::ComponentSwizzle::B,
        x if x == b::WGPUComponentSwizzle_A as u32 => w::ComponentSwizzle::A,
        _ => default,
    }
}

pub fn texture_component_swizzle_from_c(v: &b::WGPUTextureComponentSwizzle) -> w::TextureComponentSwizzle {
    w::TextureComponentSwizzle {
        r: component_swizzle_from_c(v.r, w::ComponentSwizzle::R),
        g: component_swizzle_from_c(v.g, w::ComponentSwizzle::G),
        b: component_swizzle_from_c(v.b, w::ComponentSwizzle::B),
        a: component_swizzle_from_c(v.a, w::ComponentSwizzle::A),
    }
}

pub fn texture_aspect_from_c(v: b::WGPUTextureAspect) -> w::TextureAspect {
    match v as u32 {
        x if x == b::WGPUTextureAspect_StencilOnly as u32 => w::TextureAspect::StencilOnly,
        x if x == b::WGPUTextureAspect_DepthOnly as u32 => w::TextureAspect::DepthOnly,
        _ => w::TextureAspect::All,
    }
}

pub fn address_mode_from_c(v: b::WGPUAddressMode) -> w::AddressMode {
    match v as u32 {
        x if x == b::WGPUAddressMode_Repeat as u32 => w::AddressMode::Repeat,
        x if x == b::WGPUAddressMode_MirrorRepeat as u32 => w::AddressMode::MirrorRepeat,
        x if x == b::WGPUNativeAddressMode_ClampToBorder as u32 => w::AddressMode::ClampToBorder,
        _ => w::AddressMode::ClampToEdge,
    }
}

pub fn filter_mode_from_c(v: b::WGPUFilterMode) -> w::FilterMode {
    match v as u32 {
        x if x == b::WGPUFilterMode_Linear as u32 => w::FilterMode::Linear,
        _ => w::FilterMode::Nearest,
    }
}

pub fn mipmap_filter_from_c(v: b::WGPUMipmapFilterMode) -> w::MipmapFilterMode {
    match v as u32 {
        x if x == b::WGPUMipmapFilterMode_Linear as u32 => w::MipmapFilterMode::Linear,
        _ => w::MipmapFilterMode::Nearest,
    }
}

pub fn compare_function_from_c(v: b::WGPUCompareFunction) -> Option<w::CompareFunction> {
    match v as u32 {
        x if x == b::WGPUCompareFunction_Never as u32 => Some(w::CompareFunction::Never),
        x if x == b::WGPUCompareFunction_Less as u32 => Some(w::CompareFunction::Less),
        x if x == b::WGPUCompareFunction_Equal as u32 => Some(w::CompareFunction::Equal),
        x if x == b::WGPUCompareFunction_LessEqual as u32 => Some(w::CompareFunction::LessEqual),
        x if x == b::WGPUCompareFunction_Greater as u32 => Some(w::CompareFunction::Greater),
        x if x == b::WGPUCompareFunction_NotEqual as u32 => Some(w::CompareFunction::NotEqual),
        x if x == b::WGPUCompareFunction_GreaterEqual as u32 => Some(w::CompareFunction::GreaterEqual),
        x if x == b::WGPUCompareFunction_Always as u32 => Some(w::CompareFunction::Always),
        _ => None,
    }
}

pub fn blend_factor_from_c(v: b::WGPUBlendFactor) -> w::BlendFactor {
    use w::BlendFactor as F;
    match v as u32 {
        x if x == b::WGPUBlendFactor_Zero as u32 => F::Zero,
        x if x == b::WGPUBlendFactor_One as u32 => F::One,
        x if x == b::WGPUBlendFactor_Src as u32 => F::Src,
        x if x == b::WGPUBlendFactor_OneMinusSrc as u32 => F::OneMinusSrc,
        x if x == b::WGPUBlendFactor_SrcAlpha as u32 => F::SrcAlpha,
        x if x == b::WGPUBlendFactor_OneMinusSrcAlpha as u32 => F::OneMinusSrcAlpha,
        x if x == b::WGPUBlendFactor_Dst as u32 => F::Dst,
        x if x == b::WGPUBlendFactor_OneMinusDst as u32 => F::OneMinusDst,
        x if x == b::WGPUBlendFactor_DstAlpha as u32 => F::DstAlpha,
        x if x == b::WGPUBlendFactor_OneMinusDstAlpha as u32 => F::OneMinusDstAlpha,
        x if x == b::WGPUBlendFactor_SrcAlphaSaturated as u32 => F::SrcAlphaSaturated,
        x if x == b::WGPUBlendFactor_Constant as u32 => F::Constant,
        x if x == b::WGPUBlendFactor_OneMinusConstant as u32 => F::OneMinusConstant,
        x if x == b::WGPUBlendFactor_Src1 as u32 => F::Src1,
        x if x == b::WGPUBlendFactor_OneMinusSrc1 as u32 => F::OneMinusSrc1,
        x if x == b::WGPUBlendFactor_Src1Alpha as u32 => F::Src1Alpha,
        x if x == b::WGPUBlendFactor_OneMinusSrc1Alpha as u32 => F::OneMinusSrc1Alpha,
        _ => F::One,
    }
}

pub fn blend_operation_from_c(v: b::WGPUBlendOperation) -> w::BlendOperation {
    use w::BlendOperation as O;
    match v as u32 {
        x if x == b::WGPUBlendOperation_Subtract as u32 => O::Subtract,
        x if x == b::WGPUBlendOperation_ReverseSubtract as u32 => O::ReverseSubtract,
        x if x == b::WGPUBlendOperation_Min as u32 => O::Min,
        x if x == b::WGPUBlendOperation_Max as u32 => O::Max,
        _ => O::Add,
    }
}

pub fn stencil_operation_from_c(v: b::WGPUStencilOperation) -> w::StencilOperation {
    use w::StencilOperation as O;
    match v as u32 {
        x if x == b::WGPUStencilOperation_Zero as u32 => O::Zero,
        x if x == b::WGPUStencilOperation_Replace as u32 => O::Replace,
        x if x == b::WGPUStencilOperation_Invert as u32 => O::Invert,
        x if x == b::WGPUStencilOperation_IncrementClamp as u32 => O::IncrementClamp,
        x if x == b::WGPUStencilOperation_DecrementClamp as u32 => O::DecrementClamp,
        x if x == b::WGPUStencilOperation_IncrementWrap as u32 => O::IncrementWrap,
        x if x == b::WGPUStencilOperation_DecrementWrap as u32 => O::DecrementWrap,
        _ => O::Keep,
    }
}

pub fn primitive_topology_from_c(v: b::WGPUPrimitiveTopology) -> w::PrimitiveTopology {
    use w::PrimitiveTopology as T;
    match v as u32 {
        x if x == b::WGPUPrimitiveTopology_PointList as u32 => T::PointList,
        x if x == b::WGPUPrimitiveTopology_LineList as u32 => T::LineList,
        x if x == b::WGPUPrimitiveTopology_LineStrip as u32 => T::LineStrip,
        x if x == b::WGPUPrimitiveTopology_TriangleStrip as u32 => T::TriangleStrip,
        _ => T::TriangleList,
    }
}

pub fn front_face_from_c(v: b::WGPUFrontFace) -> w::FrontFace {
    match v as u32 {
        x if x == b::WGPUFrontFace_CW as u32 => w::FrontFace::Cw,
        _ => w::FrontFace::Ccw,
    }
}

pub fn cull_mode_from_c(v: b::WGPUCullMode) -> Option<w::Face> {
    match v as u32 {
        x if x == b::WGPUCullMode_Front as u32 => Some(w::Face::Front),
        x if x == b::WGPUCullMode_Back as u32 => Some(w::Face::Back),
        _ => None,
    }
}

pub fn index_format_from_c(v: b::WGPUIndexFormat) -> Option<w::IndexFormat> {
    match v as u32 {
        x if x == b::WGPUIndexFormat_Uint16 as u32 => Some(w::IndexFormat::Uint16),
        x if x == b::WGPUIndexFormat_Uint32 as u32 => Some(w::IndexFormat::Uint32),
        _ => None,
    }
}

pub fn vertex_format_from_c(v: b::WGPUVertexFormat) -> Option<w::VertexFormat> {
    use w::VertexFormat as F;
    let v = v as u32;
    Some(match v {
        x if x == b::WGPUVertexFormat_Uint8 as u32 => F::Uint8,
        x if x == b::WGPUVertexFormat_Uint8x2 as u32 => F::Uint8x2,
        x if x == b::WGPUVertexFormat_Uint8x4 as u32 => F::Uint8x4,
        x if x == b::WGPUVertexFormat_Sint8 as u32 => F::Sint8,
        x if x == b::WGPUVertexFormat_Sint8x2 as u32 => F::Sint8x2,
        x if x == b::WGPUVertexFormat_Sint8x4 as u32 => F::Sint8x4,
        x if x == b::WGPUVertexFormat_Unorm8 as u32 => F::Unorm8,
        x if x == b::WGPUVertexFormat_Unorm8x2 as u32 => F::Unorm8x2,
        x if x == b::WGPUVertexFormat_Unorm8x4 as u32 => F::Unorm8x4,
        x if x == b::WGPUVertexFormat_Snorm8 as u32 => F::Snorm8,
        x if x == b::WGPUVertexFormat_Snorm8x2 as u32 => F::Snorm8x2,
        x if x == b::WGPUVertexFormat_Snorm8x4 as u32 => F::Snorm8x4,
        x if x == b::WGPUVertexFormat_Uint16 as u32 => F::Uint16,
        x if x == b::WGPUVertexFormat_Uint16x2 as u32 => F::Uint16x2,
        x if x == b::WGPUVertexFormat_Uint16x4 as u32 => F::Uint16x4,
        x if x == b::WGPUVertexFormat_Sint16 as u32 => F::Sint16,
        x if x == b::WGPUVertexFormat_Sint16x2 as u32 => F::Sint16x2,
        x if x == b::WGPUVertexFormat_Sint16x4 as u32 => F::Sint16x4,
        x if x == b::WGPUVertexFormat_Unorm16 as u32 => F::Unorm16,
        x if x == b::WGPUVertexFormat_Unorm16x2 as u32 => F::Unorm16x2,
        x if x == b::WGPUVertexFormat_Unorm16x4 as u32 => F::Unorm16x4,
        x if x == b::WGPUVertexFormat_Snorm16 as u32 => F::Snorm16,
        x if x == b::WGPUVertexFormat_Snorm16x2 as u32 => F::Snorm16x2,
        x if x == b::WGPUVertexFormat_Snorm16x4 as u32 => F::Snorm16x4,
        x if x == b::WGPUVertexFormat_Float16 as u32 => F::Float16,
        x if x == b::WGPUVertexFormat_Float16x2 as u32 => F::Float16x2,
        x if x == b::WGPUVertexFormat_Float16x4 as u32 => F::Float16x4,
        x if x == b::WGPUVertexFormat_Float32 as u32 => F::Float32,
        x if x == b::WGPUVertexFormat_Float32x2 as u32 => F::Float32x2,
        x if x == b::WGPUVertexFormat_Float32x3 as u32 => F::Float32x3,
        x if x == b::WGPUVertexFormat_Float32x4 as u32 => F::Float32x4,
        x if x == b::WGPUVertexFormat_Uint32 as u32 => F::Uint32,
        x if x == b::WGPUVertexFormat_Uint32x2 as u32 => F::Uint32x2,
        x if x == b::WGPUVertexFormat_Uint32x3 as u32 => F::Uint32x3,
        x if x == b::WGPUVertexFormat_Uint32x4 as u32 => F::Uint32x4,
        x if x == b::WGPUVertexFormat_Sint32 as u32 => F::Sint32,
        x if x == b::WGPUVertexFormat_Sint32x2 as u32 => F::Sint32x2,
        x if x == b::WGPUVertexFormat_Sint32x3 as u32 => F::Sint32x3,
        x if x == b::WGPUVertexFormat_Sint32x4 as u32 => F::Sint32x4,
        x if x == b::WGPUVertexFormat_Unorm10_10_10_2 as u32 => F::Unorm10_10_10_2,
        x if x == b::WGPUVertexFormat_Unorm8x4BGRA as u32 => F::Unorm8x4Bgra,
        _ => return None,
    })
}

pub fn vertex_step_mode_from_c(v: b::WGPUVertexStepMode) -> w::VertexStepMode {
    match v as u32 {
        x if x == b::WGPUVertexStepMode_Instance as u32 => w::VertexStepMode::Instance,
        _ => w::VertexStepMode::Vertex,
    }
}

pub fn primitive_state_from_c(v: &b::WGPUPrimitiveState) -> w::PrimitiveState {
    let strip = index_format_from_c(v.stripIndexFormat);
    let mut polygon_mode = w::PolygonMode::Fill;
    let mut conservative = false;
    let mut chain = v.nextInChain;
    while !chain.is_null() {
        let chain_ref = unsafe { &*chain };
        if chain_ref.sType as u32 == b::WGPUSType_PrimitiveStateExtras as u32 {
            let extra = chain as *const b::WGPUPrimitiveStateExtras;
            let extra = unsafe { &*extra };
            polygon_mode = match extra.polygonMode as u32 {
                x if x == b::WGPUPolygonMode_Line as u32 => w::PolygonMode::Line,
                x if x == b::WGPUPolygonMode_Point as u32 => w::PolygonMode::Point,
                _ => w::PolygonMode::Fill,
            };
            conservative = extra.conservative != 0;
        }
        chain = chain_ref.next;
    }
    w::PrimitiveState {
        topology: primitive_topology_from_c(v.topology),
        strip_index_format: strip,
        front_face: front_face_from_c(v.frontFace),
        cull_mode: cull_mode_from_c(v.cullMode),
        unclipped_depth: v.unclippedDepth != 0,
        polygon_mode,
        conservative,
    }
}

pub fn multisample_state_from_c(v: &b::WGPUMultisampleState) -> w::MultisampleState {
    w::MultisampleState {
        count: if v.count == 0 { 1 } else { v.count },
        mask: v.mask as u64,
        alpha_to_coverage_enabled: v.alphaToCoverageEnabled != 0,
    }
}

pub fn depth_stencil_state_from_c(v: &b::WGPUDepthStencilState) -> w::DepthStencilState {
    let depth_write_enabled = match v.depthWriteEnabled as u32 {
        x if x == b::WGPUOptionalBool_True as u32 => Some(true),
        x if x == b::WGPUOptionalBool_False as u32 => Some(false),
        _ => None,
    };
    let depth_compare = compare_function_from_c(v.depthCompare);
    w::DepthStencilState {
        format: texture_format_from_c(v.format).unwrap_or(w::TextureFormat::Depth24Plus),
        depth_write_enabled,
        depth_compare,
        stencil: w::StencilState {
            front: stencil_face_from_c(&v.stencilFront),
            back: stencil_face_from_c(&v.stencilBack),
            read_mask: v.stencilReadMask,
            write_mask: v.stencilWriteMask,
        },
        bias: w::DepthBiasState { constant: v.depthBias, slope_scale: v.depthBiasSlopeScale, clamp: v.depthBiasClamp },
    }
}

fn stencil_face_from_c(v: &b::WGPUStencilFaceState) -> w::StencilFaceState {
    w::StencilFaceState {
        compare: compare_function_from_c(v.compare).unwrap_or(w::CompareFunction::Always),
        fail_op: stencil_operation_from_c(v.failOp),
        depth_fail_op: stencil_operation_from_c(v.depthFailOp),
        pass_op: stencil_operation_from_c(v.passOp),
    }
}

pub fn blend_state_from_c(v: &b::WGPUBlendState) -> w::BlendState {
    w::BlendState {
        color: w::BlendComponent {
            src_factor: blend_factor_from_c(v.color.srcFactor),
            dst_factor: blend_factor_from_c(v.color.dstFactor),
            operation: blend_operation_from_c(v.color.operation),
        },
        alpha: w::BlendComponent {
            src_factor: blend_factor_from_c(v.alpha.srcFactor),
            dst_factor: blend_factor_from_c(v.alpha.dstFactor),
            operation: blend_operation_from_c(v.alpha.operation),
        },
    }
}
