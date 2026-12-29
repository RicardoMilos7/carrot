//! Shared allocation, limit and descriptor helpers.

use std::ffi::{c_char, c_void};

use wgpu as w;

use crate::bindings as b;
use crate::conv;

unsafe extern "C" {
    pub fn malloc(size: usize) -> *mut c_void;
    pub fn free(ptr: *mut c_void);
}

pub unsafe fn alloc_bytes(len: usize) -> *mut u8 {
    let size = len.max(1);
    unsafe { malloc(size) as *mut u8 }
}

/// Allocate a C string view with a heap buffer that `*FreeMembers` can free.
pub unsafe fn alloc_string(s: &str) -> b::WGPUStringView {
    if s.is_empty() {
        return b::WGPUStringView { data: std::ptr::null(), length: 0 };
    }
    let ptr = unsafe { alloc_bytes(s.len()) };
    if ptr.is_null() {
        return b::WGPUStringView { data: std::ptr::null(), length: 0 };
    }
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr(), ptr, s.len());
    }
    b::WGPUStringView { data: ptr as *const c_char, length: s.len() }
}

pub unsafe fn free_string(view: &mut b::WGPUStringView) {
    if !view.data.is_null() {
        unsafe { free(view.data as *mut c_void) };
        view.data = std::ptr::null();
        view.length = 0;
    }
}

pub unsafe fn alloc_slice<T>(values: &[T]) -> *mut T {
    if values.is_empty() {
        return std::ptr::null_mut();
    }
    let ptr = unsafe { alloc_bytes(std::mem::size_of_val(values)) } as *mut T;
    if !ptr.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(values.as_ptr(), ptr, values.len()) };
    }
    ptr
}

pub unsafe fn free_ptr<T>(ptr: *mut T) {
    if !ptr.is_null() {
        unsafe { free(ptr as *mut c_void) };
    }
}

/// Convert adapter/device limits to the C layout.
pub unsafe fn limits_to_c(limits: &w::Limits, out: *mut b::WGPULimits) {
    if out.is_null() {
        return;
    }
    let c = unsafe { &mut *out };
    c.nextInChain = std::ptr::null_mut();
    c.maxTextureDimension1D = limits.max_texture_dimension_1d;
    c.maxTextureDimension2D = limits.max_texture_dimension_2d;
    c.maxTextureDimension3D = limits.max_texture_dimension_3d;
    c.maxTextureArrayLayers = limits.max_texture_array_layers;
    c.maxBindGroups = limits.max_bind_groups;
    c.maxBindGroupsPlusVertexBuffers = limits.max_bind_groups_plus_vertex_buffers;
    c.maxBindingsPerBindGroup = limits.max_bindings_per_bind_group;
    c.maxDynamicUniformBuffersPerPipelineLayout = limits.max_dynamic_uniform_buffers_per_pipeline_layout;
    c.maxDynamicStorageBuffersPerPipelineLayout = limits.max_dynamic_storage_buffers_per_pipeline_layout;
    c.maxSampledTexturesPerShaderStage = limits.max_sampled_textures_per_shader_stage;
    c.maxSamplersPerShaderStage = limits.max_samplers_per_shader_stage;
    c.maxStorageBuffersPerShaderStage = limits.max_storage_buffers_per_shader_stage;
    c.maxStorageTexturesPerShaderStage = limits.max_storage_textures_per_shader_stage;
    c.maxUniformBuffersPerShaderStage = limits.max_uniform_buffers_per_shader_stage;
    c.maxUniformBufferBindingSize = limits.max_uniform_buffer_binding_size;
    c.maxStorageBufferBindingSize = limits.max_storage_buffer_binding_size;
    c.minUniformBufferOffsetAlignment = limits.min_uniform_buffer_offset_alignment;
    c.minStorageBufferOffsetAlignment = limits.min_storage_buffer_offset_alignment;
    c.maxVertexBuffers = limits.max_vertex_buffers;
    c.maxBufferSize = limits.max_buffer_size;
    c.maxVertexAttributes = limits.max_vertex_attributes;
    c.maxVertexBufferArrayStride = limits.max_vertex_buffer_array_stride;
    c.maxInterStageShaderVariables = limits.max_inter_stage_shader_variables;
    c.maxColorAttachments = limits.max_color_attachments;
    c.maxColorAttachmentBytesPerSample = limits.max_color_attachment_bytes_per_sample;
    c.maxComputeWorkgroupStorageSize = limits.max_compute_workgroup_storage_size;
    c.maxComputeInvocationsPerWorkgroup = limits.max_compute_invocations_per_workgroup;
    c.maxComputeWorkgroupSizeX = limits.max_compute_workgroup_size_x;
    c.maxComputeWorkgroupSizeY = limits.max_compute_workgroup_size_y;
    c.maxComputeWorkgroupSizeZ = limits.max_compute_workgroup_size_z;
    c.maxComputeWorkgroupsPerDimension = limits.max_compute_workgroups_per_dimension;
    c.maxImmediateSize = limits.max_immediate_size;
}

/// Convert required C limits over an adapter's limits. Sentinel values mean
/// "use the adapter's value".
pub unsafe fn limits_from_c(base: &w::Limits, c: *const b::WGPULimits) -> w::Limits {
    let mut out = base.clone();
    if c.is_null() {
        return out;
    }
    let c = unsafe { &*c };
    macro_rules! take_u32 {
        ($field:ident, $dst:ident) => {
            if c.$field != u32::MAX && c.$field != 0 {
                out.$dst = c.$field;
            }
        };
    }
    take_u32!(maxTextureDimension1D, max_texture_dimension_1d);
    take_u32!(maxTextureDimension2D, max_texture_dimension_2d);
    take_u32!(maxTextureDimension3D, max_texture_dimension_3d);
    take_u32!(maxTextureArrayLayers, max_texture_array_layers);
    take_u32!(maxBindGroups, max_bind_groups);
    take_u32!(maxBindGroupsPlusVertexBuffers, max_bind_groups_plus_vertex_buffers);
    take_u32!(maxBindingsPerBindGroup, max_bindings_per_bind_group);
    take_u32!(maxDynamicUniformBuffersPerPipelineLayout, max_dynamic_uniform_buffers_per_pipeline_layout);
    take_u32!(maxDynamicStorageBuffersPerPipelineLayout, max_dynamic_storage_buffers_per_pipeline_layout);
    take_u32!(maxSampledTexturesPerShaderStage, max_sampled_textures_per_shader_stage);
    take_u32!(maxSamplersPerShaderStage, max_samplers_per_shader_stage);
    take_u32!(maxStorageBuffersPerShaderStage, max_storage_buffers_per_shader_stage);
    take_u32!(maxStorageTexturesPerShaderStage, max_storage_textures_per_shader_stage);
    take_u32!(maxUniformBuffersPerShaderStage, max_uniform_buffers_per_shader_stage);
    if c.maxUniformBufferBindingSize != u64::MAX && c.maxUniformBufferBindingSize != 0 {
        out.max_uniform_buffer_binding_size = c.maxUniformBufferBindingSize;
    }
    if c.maxStorageBufferBindingSize != u64::MAX && c.maxStorageBufferBindingSize != 0 {
        out.max_storage_buffer_binding_size = c.maxStorageBufferBindingSize;
    }
    take_u32!(minUniformBufferOffsetAlignment, min_uniform_buffer_offset_alignment);
    take_u32!(minStorageBufferOffsetAlignment, min_storage_buffer_offset_alignment);
    take_u32!(maxVertexBuffers, max_vertex_buffers);
    if c.maxBufferSize != u64::MAX && c.maxBufferSize != 0 {
        out.max_buffer_size = c.maxBufferSize;
    }
    take_u32!(maxVertexAttributes, max_vertex_attributes);
    take_u32!(maxVertexBufferArrayStride, max_vertex_buffer_array_stride);
    take_u32!(maxInterStageShaderVariables, max_inter_stage_shader_variables);
    take_u32!(maxColorAttachments, max_color_attachments);
    take_u32!(maxColorAttachmentBytesPerSample, max_color_attachment_bytes_per_sample);
    take_u32!(maxComputeWorkgroupStorageSize, max_compute_workgroup_storage_size);
    take_u32!(maxComputeInvocationsPerWorkgroup, max_compute_invocations_per_workgroup);
    take_u32!(maxComputeWorkgroupSizeX, max_compute_workgroup_size_x);
    take_u32!(maxComputeWorkgroupSizeY, max_compute_workgroup_size_y);
    take_u32!(maxComputeWorkgroupSizeZ, max_compute_workgroup_size_z);
    take_u32!(maxComputeWorkgroupsPerDimension, max_compute_workgroups_per_dimension);
    take_u32!(maxImmediateSize, max_immediate_size);
    out
}

pub unsafe fn c_buffer_layout(layout: &b::WGPUTexelCopyBufferLayout) -> w::TexelCopyBufferLayout {
    w::TexelCopyBufferLayout {
        offset: layout.offset,
        bytes_per_row: if layout.bytesPerRow == 0 { None } else { Some(layout.bytesPerRow) },
        rows_per_image: if layout.rowsPerImage == 0 { None } else { Some(layout.rowsPerImage) },
    }
}

pub unsafe fn c_origin(o: &b::WGPUOrigin3D) -> w::Origin3d {
    w::Origin3d { x: o.x, y: o.y, z: o.z }
}

pub unsafe fn c_extent(e: &b::WGPUExtent3D) -> w::Extent3d {
    w::Extent3d { width: e.width, height: e.height, depth_or_array_layers: e.depthOrArrayLayers }
}

/// Build the `wgpu::TexelCopyTextureInfo` from a C struct.
pub unsafe fn c_copy_texture(info: &b::WGPUTexelCopyTextureInfo) -> Option<w::TexelCopyTextureInfo<'_>> {
    let texture = unsafe { crate::objects::as_texture(info.texture) }?;
    Some(w::TexelCopyTextureInfo {
        texture,
        mip_level: info.mipLevel,
        origin: unsafe { c_origin(&info.origin) },
        aspect: conv::texture_aspect_from_c(info.aspect),
    })
}

pub unsafe fn c_copy_buffer(info: &b::WGPUTexelCopyBufferInfo) -> Option<w::TexelCopyBufferInfo<'_>> {
    let buffer = unsafe { crate::objects::as_buffer(info.buffer) }?;
    Some(w::TexelCopyBufferInfo { buffer, layout: unsafe { c_buffer_layout(&info.layout) } })
}
