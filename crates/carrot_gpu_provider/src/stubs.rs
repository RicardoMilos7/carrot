//! Compatibility exports that are not part of the core Carrot bridge paths.
//!
//! Every v29 dispatch-table symbol remains present. Where wgpu 31 has a direct
//! equivalent the entry is fully implemented; labels are stored on the provider
//! handle because wgpu object labels are immutable after creation, and external
//! texture reference counting is implemented over provider-owned handles.

#![allow(clippy::missing_safety_doc, non_snake_case)]

use std::sync::Mutex;

use wgpu as w;

use crate::api_device::{wgpuDeviceCreateComputePipeline, wgpuDeviceCreateRenderPipeline};
use crate::bindings as b;
use crate::conv;
use crate::objects::*;

macro_rules! label_setter {
    ($name:ident, $ty:ty) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn $name(handle: $ty, label: b::WGPUStringView) {
            unsafe { set_label(handle, label) };
        }
    };
}

label_setter!(wgpuBindGroupLayoutSetLabel, b::WGPUBindGroupLayout);
label_setter!(wgpuBindGroupSetLabel, b::WGPUBindGroup);
label_setter!(wgpuCommandBufferSetLabel, b::WGPUCommandBuffer);
label_setter!(wgpuCommandEncoderSetLabel, b::WGPUCommandEncoder);
label_setter!(wgpuComputePassEncoderSetLabel, b::WGPUComputePassEncoder);
label_setter!(wgpuComputePipelineSetLabel, b::WGPUComputePipeline);
label_setter!(wgpuDeviceSetLabel, b::WGPUDevice);
label_setter!(wgpuExternalTextureSetLabel, b::WGPUExternalTexture);
label_setter!(wgpuPipelineLayoutSetLabel, b::WGPUPipelineLayout);
label_setter!(wgpuQuerySetSetLabel, b::WGPUQuerySet);
label_setter!(wgpuRenderBundleEncoderSetLabel, b::WGPURenderBundleEncoder);
label_setter!(wgpuRenderBundleSetLabel, b::WGPURenderBundle);
label_setter!(wgpuRenderPassEncoderSetLabel, b::WGPURenderPassEncoder);
label_setter!(wgpuRenderPipelineSetLabel, b::WGPURenderPipeline);
label_setter!(wgpuSamplerSetLabel, b::WGPUSampler);
label_setter!(wgpuShaderModuleSetLabel, b::WGPUShaderModule);
label_setter!(wgpuTextureSetLabel, b::WGPUTexture);
label_setter!(wgpuTextureViewSetLabel, b::WGPUTextureView);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQuerySetDestroy(query_set: b::WGPUQuerySet) {
    if let Some(data) = unsafe { as_query_set(query_set) } {
        data.query_set.destroy();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuExternalTextureAddRef(texture: b::WGPUExternalTexture) {
    unsafe { add_ref(texture) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuExternalTextureRelease(texture: b::WGPUExternalTexture) {
    unsafe { release(texture) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceGetLostFuture(_device: b::WGPUDevice) -> b::WGPUFuture {
    // Device-lost is delivered through the callback installed at device
    // creation; the compatibility future completes immediately.
    b::WGPUFuture { id: 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateComputePipelineAsync(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUComputePipelineDescriptor,
    callback_info: b::WGPUCreateComputePipelineAsyncCallbackInfo,
) -> b::WGPUFuture {
    // wgpu 31 has no separate async pipeline creation entry; create the
    // pipeline and report the outcome through the requested callback.
    let pipeline = unsafe { wgpuDeviceCreateComputePipeline(device, descriptor) };
    let (status, pipeline, message) = if pipeline.is_null() {
        (b::WGPUCreatePipelineAsyncStatus_ValidationError, pipeline, "invalid compute pipeline descriptor")
    } else {
        (b::WGPUCreatePipelineAsyncStatus_Success, pipeline, "")
    };
    let view = conv::c_view(message);
    if let Some(callback) = callback_info.callback {
        unsafe { callback(status, pipeline, view, callback_info.userdata1, callback_info.userdata2) };
    } else if !pipeline.is_null() {
        unsafe { release(pipeline) };
    }
    b::WGPUFuture { id: 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateRenderPipelineAsync(
    device: b::WGPUDevice,
    descriptor: *const b::WGPURenderPipelineDescriptor,
    callback_info: b::WGPUCreateRenderPipelineAsyncCallbackInfo,
) -> b::WGPUFuture {
    let pipeline = unsafe { wgpuDeviceCreateRenderPipeline(device, descriptor) };
    let (status, pipeline, message) = if pipeline.is_null() {
        (b::WGPUCreatePipelineAsyncStatus_ValidationError, pipeline, "invalid render pipeline descriptor")
    } else {
        (b::WGPUCreatePipelineAsyncStatus_Success, pipeline, "")
    };
    let view = conv::c_view(message);
    if let Some(callback) = callback_info.callback {
        unsafe { callback(status, pipeline, view, callback_info.userdata1, callback_info.userdata2) };
    } else if !pipeline.is_null() {
        unsafe { release(pipeline) };
    }
    b::WGPUFuture { id: 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateRenderBundleEncoder(
    device: b::WGPUDevice,
    descriptor: *const b::WGPURenderBundleEncoderDescriptor,
) -> b::WGPURenderBundleEncoder {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let raw_formats = if desc.colorFormatCount > 0 && !desc.colorFormats.is_null() {
        unsafe { std::slice::from_raw_parts(desc.colorFormats, desc.colorFormatCount) }
    } else {
        &[]
    };
    let mut color_formats: Vec<Option<w::TextureFormat>> = Vec::with_capacity(raw_formats.len());
    for format in raw_formats {
        if *format as u32 == b::WGPUTextureFormat_Undefined as u32 {
            color_formats.push(None);
        } else if let Some(converted) = conv::texture_format_from_c(*format) {
            color_formats.push(Some(converted));
        } else {
            return std::ptr::null_mut();
        }
    }
    let depth_stencil = if desc.depthStencilFormat as u32 == b::WGPUTextureFormat_Undefined as u32 {
        None
    } else {
        let Some(format) = conv::texture_format_from_c(desc.depthStencilFormat) else {
            return std::ptr::null_mut();
        };
        Some(w::RenderBundleDepthStencil {
            format,
            depth_read_only: desc.depthReadOnly != 0,
            stencil_read_only: desc.stencilReadOnly != 0,
        })
    };
    let sample_count = if desc.sampleCount == 0 { 1 } else { desc.sampleCount };
    let encoder: w::RenderBundleEncoder<'static> =
        d.device.create_render_bundle_encoder(&w::RenderBundleEncoderDescriptor {
            label: label.as_deref(),
            color_formats: &color_formats,
            depth_stencil,
            sample_count,
            multiview: None,
        });
    new_handle::<b::WGPURenderBundleEncoderImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::RenderBundleEncoder(Mutex::new(Some(encoder))),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderFinish(
    encoder: b::WGPURenderBundleEncoder,
    descriptor: *const b::WGPURenderBundleDescriptor,
) -> b::WGPURenderBundle {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return std::ptr::null_mut();
    };
    let Some(encoder) = lock(holder).take() else {
        return std::ptr::null_mut();
    };
    let label = if descriptor.is_null() { None } else { unsafe { conv::opt_str_view((*descriptor).label) } };
    let bundle = encoder.finish(&w::RenderBundleDescriptor { label: label.as_deref() });
    new_handle::<b::WGPURenderBundleImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::RenderBundle(bundle),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderSetPipeline(
    encoder: b::WGPURenderBundleEncoder,
    pipeline: b::WGPURenderPipeline,
) {
    let (Some(holder), Some(pipeline)) =
        (unsafe { as_render_bundle_encoder(encoder) }, unsafe { as_render_pipeline(pipeline) })
    else {
        return;
    };
    if let Some(enc) = lock(holder).as_mut() {
        enc.set_pipeline(pipeline);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderSetBindGroup(
    encoder: b::WGPURenderBundleEncoder,
    group_index: u32,
    group: b::WGPUBindGroup,
    dynamic_offset_count: usize,
    dynamic_offsets: *const u32,
) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    let offsets: Vec<w::DynamicOffset> = if dynamic_offset_count > 0 && !dynamic_offsets.is_null() {
        unsafe { std::slice::from_raw_parts(dynamic_offsets, dynamic_offset_count) }.to_vec()
    } else {
        Vec::new()
    };
    let group = unsafe { as_bind_group(group) };
    if let Some(enc) = lock(holder).as_mut() {
        match group {
            Some(group) => enc.set_bind_group(group_index, group, &offsets),
            None => enc.set_bind_group::<Option<&w::BindGroup>>(group_index, None, &offsets),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderSetVertexBuffer(
    encoder: b::WGPURenderBundleEncoder,
    slot: u32,
    buffer: b::WGPUBuffer,
    offset: u64,
    size: u64,
) {
    let (Some(holder), Some(buffer)) = (unsafe { as_render_bundle_encoder(encoder) }, unsafe { as_buffer(buffer) })
    else {
        return;
    };
    let end = if size == 0 { buffer.size() } else { offset.saturating_add(size) };
    let slice = buffer.slice(offset..end);
    if let Some(enc) = lock(holder).as_mut() {
        enc.set_vertex_buffer(slot, slice);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderSetIndexBuffer(
    encoder: b::WGPURenderBundleEncoder,
    buffer: b::WGPUBuffer,
    format: b::WGPUIndexFormat,
    offset: u64,
    size: u64,
) {
    let (Some(holder), Some(buffer)) = (unsafe { as_render_bundle_encoder(encoder) }, unsafe { as_buffer(buffer) })
    else {
        return;
    };
    let Some(format) = conv::index_format_from_c(format) else {
        return;
    };
    let end = if size == 0 { buffer.size() } else { offset.saturating_add(size) };
    let slice = buffer.slice(offset..end);
    if let Some(enc) = lock(holder).as_mut() {
        enc.set_index_buffer(slice, format);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderDraw(
    encoder: b::WGPURenderBundleEncoder,
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    if let Some(enc) = lock(holder).as_mut() {
        enc.draw(
            first_vertex..first_vertex.saturating_add(vertex_count),
            first_instance..first_instance.saturating_add(instance_count),
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderDrawIndexed(
    encoder: b::WGPURenderBundleEncoder,
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    if let Some(enc) = lock(holder).as_mut() {
        enc.draw_indexed(
            first_index..first_index.saturating_add(index_count),
            base_vertex,
            first_instance..first_instance.saturating_add(instance_count),
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderDrawIndirect(
    encoder: b::WGPURenderBundleEncoder,
    buffer: b::WGPUBuffer,
    offset: u64,
) {
    let (Some(holder), Some(buffer)) = (unsafe { as_render_bundle_encoder(encoder) }, unsafe { as_buffer(buffer) })
    else {
        return;
    };
    if let Some(enc) = lock(holder).as_mut() {
        enc.draw_indirect(buffer, offset);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderDrawIndexedIndirect(
    encoder: b::WGPURenderBundleEncoder,
    buffer: b::WGPUBuffer,
    offset: u64,
) {
    let (Some(holder), Some(buffer)) = (unsafe { as_render_bundle_encoder(encoder) }, unsafe { as_buffer(buffer) })
    else {
        return;
    };
    if let Some(enc) = lock(holder).as_mut() {
        enc.draw_indexed_indirect(buffer, offset);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderSetImmediates(
    encoder: b::WGPURenderBundleEncoder,
    offset: u32,
    data: *const u8,
    size: usize,
) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    let slice = if size > 0 && !data.is_null() { unsafe { std::slice::from_raw_parts(data, size) } } else { &[] };
    if let Some(enc) = lock(holder).as_mut() {
        enc.set_immediates(offset, slice);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderInsertDebugMarker(
    encoder: b::WGPURenderBundleEncoder,
    marker: b::WGPUStringView,
) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    let marker = unsafe { conv::str_view(marker) };
    if let Some(enc) = lock(holder).as_mut() {
        enc.insert_debug_marker(&marker);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderPushDebugGroup(
    encoder: b::WGPURenderBundleEncoder,
    group: b::WGPUStringView,
) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    let group = unsafe { conv::str_view(group) };
    if let Some(enc) = lock(holder).as_mut() {
        enc.push_debug_group(&group);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderPopDebugGroup(encoder: b::WGPURenderBundleEncoder) {
    let Some(holder) = (unsafe { as_render_bundle_encoder(encoder) }) else {
        return;
    };
    if let Some(enc) = lock(holder).as_mut() {
        enc.pop_debug_group();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderAddRef(encoder: b::WGPURenderBundleEncoder) {
    unsafe { add_ref(encoder) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleEncoderRelease(encoder: b::WGPURenderBundleEncoder) {
    unsafe { release(encoder) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleAddRef(bundle: b::WGPURenderBundle) {
    unsafe { add_ref(bundle) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderBundleRelease(bundle: b::WGPURenderBundle) {
    unsafe { release(bundle) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderExecuteBundles(
    pass: b::WGPURenderPassEncoder,
    bundle_count: usize,
    bundles: *const b::WGPURenderBundle,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    if bundle_count > 0 && bundles.is_null() {
        return;
    }
    let raw = if bundle_count > 0 { unsafe { std::slice::from_raw_parts(bundles, bundle_count) } } else { &[] };
    let mut resolved: Vec<&w::RenderBundle> = Vec::with_capacity(raw.len());
    for handle in raw {
        let Some(bundle) = (unsafe { as_render_bundle(*handle) }) else {
            return;
        };
        resolved.push(bundle);
    }
    if let Some(pass) = lock(pass).as_mut() {
        pass.execute_bundles(resolved);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSetLogCallback(_callback: b::WGPULogCallback, _userdata: *mut std::ffi::c_void) {
    // wgpu 31 has no public C-style log callback hook; logging is controlled
    // by the Rust log/environment configuration. Keep the symbol for ABI
    // compatibility without pretending to route messages.
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSetLogLevel(_level: b::WGPULogLevel) {
    // wgpu 31 configures filtering through the log crate, not this v29 hook.
}
