//! Command encoder and pass recording exports.

#![allow(clippy::missing_safety_doc)]

use std::sync::Mutex;

use wgpu as w;

use crate::bindings as b;
use crate::conv;
use crate::helpers::*;
use crate::objects::*;

fn color_load(load_op: b::WGPULoadOp, clear: &b::WGPUColor) -> w::LoadOp<w::Color> {
    match load_op as u32 {
        x if x == b::WGPULoadOp_Clear as u32 => {
            w::LoadOp::Clear(w::Color { r: clear.r, g: clear.g, b: clear.b, a: clear.a })
        }
        _ => w::LoadOp::Load,
    }
}

fn depth_load(load_op: b::WGPULoadOp, clear: f32) -> w::LoadOp<f32> {
    match load_op as u32 {
        x if x == b::WGPULoadOp_Clear as u32 => w::LoadOp::Clear(clear),
        _ => w::LoadOp::Load,
    }
}

fn stencil_load(load_op: b::WGPULoadOp, clear: u32) -> w::LoadOp<u32> {
    match load_op as u32 {
        x if x == b::WGPULoadOp_Clear as u32 => w::LoadOp::Clear(clear),
        _ => w::LoadOp::Load,
    }
}

fn store_op(op: b::WGPUStoreOp) -> w::StoreOp {
    match op as u32 {
        x if x == b::WGPUStoreOp_Discard as u32 => w::StoreOp::Discard,
        _ => w::StoreOp::Store,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderBeginComputePass(
    encoder: b::WGPUCommandEncoder,
    descriptor: *const b::WGPUComputePassDescriptor,
) -> b::WGPUComputePassEncoder {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return std::ptr::null_mut();
    };
    let desc = if descriptor.is_null() {
        w::ComputePassDescriptor { label: None, timestamp_writes: None }
    } else {
        let d = unsafe { &*descriptor };
        let label = unsafe { conv::opt_str_view(d.label) };
        let timestamp_writes = if d.timestampWrites.is_null() {
            None
        } else {
            let tw = unsafe { &*d.timestampWrites };
            let Some(qs) = (unsafe { as_query_set(tw.querySet) }) else {
                return std::ptr::null_mut();
            };
            Some((
                &qs.query_set,
                if tw.beginningOfPassWriteIndex == u32::MAX { None } else { Some(tw.beginningOfPassWriteIndex) },
                if tw.endOfPassWriteIndex == u32::MAX { None } else { Some(tw.endOfPassWriteIndex) },
            ))
        };
        // Build and create inside this scope so the borrowed label lives long enough.
        let mut desc = w::ComputePassDescriptor { label: label.as_deref(), timestamp_writes: None };
        if let Some((qs, begin, end)) = timestamp_writes.as_ref() {
            desc.timestamp_writes = Some(w::ComputePassTimestampWrites {
                query_set: qs,
                beginning_of_pass_write_index: *begin,
                end_of_pass_write_index: *end,
            });
        }
        return {
            let mut guard = lock(encoder);
            let Some(enc) = guard.as_mut() else {
                return std::ptr::null_mut();
            };
            let pass = enc.begin_compute_pass(&desc).forget_lifetime();
            new_handle::<b::WGPUComputePassEncoderImpl>(Object {
                label: Mutex::new(String::new()),
                inner: Inner::ComputePass(Mutex::new(Some(pass))),
            })
        };
    };
    let mut guard = lock(encoder);
    let Some(enc) = guard.as_mut() else {
        return std::ptr::null_mut();
    };
    let pass = enc.begin_compute_pass(&desc).forget_lifetime();
    new_handle::<b::WGPUComputePassEncoderImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::ComputePass(Mutex::new(Some(pass))),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderBeginRenderPass(
    encoder: b::WGPUCommandEncoder,
    descriptor: *const b::WGPURenderPassDescriptor,
) -> b::WGPURenderPassEncoder {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let d = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(d.label) };

    type ColorAttachmentEntry<'a> = Option<(
        &'a w::TextureView,
        Option<&'a w::TextureView>,
        Option<u32>,
        b::WGPULoadOp,
        b::WGPUStoreOp,
        b::WGPUColor,
    )>;
    let mut color_views: Vec<ColorAttachmentEntry<'static>> = Vec::new();
    if d.colorAttachmentCount > 0 && !d.colorAttachments.is_null() {
        let atts = unsafe { std::slice::from_raw_parts(d.colorAttachments, d.colorAttachmentCount) };
        for att in atts {
            if att.view.is_null() {
                color_views.push(None);
                continue;
            }
            let Some(view) = (unsafe { as_texture_view::<'static>(att.view) }) else {
                return std::ptr::null_mut();
            };
            let resolve = if att.resolveTarget.is_null() {
                None
            } else {
                match unsafe { as_texture_view::<'static>(att.resolveTarget) } {
                    Some(view) => Some(view),
                    None => return std::ptr::null_mut(),
                }
            };
            color_views.push(Some((
                view,
                resolve,
                if att.depthSlice == u32::MAX { None } else { Some(att.depthSlice) },
                att.loadOp,
                att.storeOp,
                att.clearValue,
            )));
        }
    }
    let colors: Vec<Option<w::RenderPassColorAttachment<'static>>> = color_views
        .iter()
        .map(|entry| {
            entry.as_ref().map(|(view, resolve, depth, load, store, clear)| w::RenderPassColorAttachment {
                view,
                depth_slice: *depth,
                resolve_target: *resolve,
                ops: w::Operations { load: color_load(*load, clear), store: store_op(*store) },
            })
        })
        .collect();

    let mut depth_attachment: Option<w::RenderPassDepthStencilAttachment<'static>> = None;
    if !d.depthStencilAttachment.is_null() {
        let att = unsafe { &*d.depthStencilAttachment };
        let Some(view) = (unsafe { as_texture_view::<'static>(att.view) }) else {
            return std::ptr::null_mut();
        };
        let depth_ops = if att.depthLoadOp == 0 {
            None
        } else {
            Some(w::Operations {
                load: depth_load(att.depthLoadOp, att.depthClearValue),
                store: store_op(att.depthStoreOp),
            })
        };
        let stencil_ops = if att.stencilLoadOp == 0 {
            None
        } else {
            Some(w::Operations {
                load: stencil_load(att.stencilLoadOp, att.stencilClearValue),
                store: store_op(att.stencilStoreOp),
            })
        };
        depth_attachment = Some(w::RenderPassDepthStencilAttachment { view, depth_ops, stencil_ops });
    }

    let occlusion_query_set = if d.occlusionQuerySet.is_null() {
        None
    } else {
        match unsafe { as_query_set(d.occlusionQuerySet) } {
            Some(qs) => Some(&qs.query_set),
            None => return std::ptr::null_mut(),
        }
    };
    let timestamp_writes = if d.timestampWrites.is_null() {
        None
    } else {
        let tw = unsafe { &*d.timestampWrites };
        match unsafe { as_query_set(tw.querySet) } {
            Some(qs) => Some(w::RenderPassTimestampWrites {
                query_set: &qs.query_set,
                beginning_of_pass_write_index: if tw.beginningOfPassWriteIndex == u32::MAX {
                    None
                } else {
                    Some(tw.beginningOfPassWriteIndex)
                },
                end_of_pass_write_index: if tw.endOfPassWriteIndex == u32::MAX {
                    None
                } else {
                    Some(tw.endOfPassWriteIndex)
                },
            }),
            None => return std::ptr::null_mut(),
        }
    };

    let desc = w::RenderPassDescriptor {
        label: label.as_deref(),
        color_attachments: &colors,
        depth_stencil_attachment: depth_attachment,
        timestamp_writes,
        occlusion_query_set,
        ..Default::default()
    };
    let mut guard = lock(encoder);
    let Some(enc) = guard.as_mut() else {
        return std::ptr::null_mut();
    };
    let pass = enc.begin_render_pass(&desc).forget_lifetime();
    new_handle::<b::WGPURenderPassEncoderImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::RenderPass(Mutex::new(Some(pass))),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderClearBuffer(
    encoder: b::WGPUCommandEncoder,
    buffer: b::WGPUBuffer,
    offset: u64,
    size: u64,
) {
    let (Some(encoder), Some(buffer)) = (unsafe { as_encoder(encoder) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.clear_buffer(buffer, offset, if size == 0 { None } else { Some(size) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderCopyBufferToBuffer(
    encoder: b::WGPUCommandEncoder,
    source: b::WGPUBuffer,
    source_offset: u64,
    destination: b::WGPUBuffer,
    destination_offset: u64,
    size: u64,
) {
    let (Some(encoder), Some(source), Some(destination)) =
        (unsafe { as_encoder(encoder) }, unsafe { as_buffer(source) }, unsafe { as_buffer(destination) })
    else {
        return;
    };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.copy_buffer_to_buffer(source, source_offset, destination, destination_offset, size);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderCopyBufferToTexture(
    encoder: b::WGPUCommandEncoder,
    source: *const b::WGPUTexelCopyBufferInfo,
    destination: *const b::WGPUTexelCopyTextureInfo,
    copy_size: *const b::WGPUExtent3D,
) {
    if source.is_null() || destination.is_null() || copy_size.is_null() {
        return;
    }
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    let Some(src) = (unsafe { c_copy_buffer(&*source) }) else {
        return;
    };
    let Some(dst) = (unsafe { c_copy_texture(&*destination) }) else {
        return;
    };
    let size = unsafe { c_extent(&*copy_size) };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.copy_buffer_to_texture(src, dst, size);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderCopyTextureToBuffer(
    encoder: b::WGPUCommandEncoder,
    source: *const b::WGPUTexelCopyTextureInfo,
    destination: *const b::WGPUTexelCopyBufferInfo,
    copy_size: *const b::WGPUExtent3D,
) {
    if source.is_null() || destination.is_null() || copy_size.is_null() {
        return;
    }
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    let Some(src) = (unsafe { c_copy_texture(&*source) }) else {
        return;
    };
    let Some(dst) = (unsafe { c_copy_buffer(&*destination) }) else {
        return;
    };
    let size = unsafe { c_extent(&*copy_size) };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.copy_texture_to_buffer(src, dst, size);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderCopyTextureToTexture(
    encoder: b::WGPUCommandEncoder,
    source: *const b::WGPUTexelCopyTextureInfo,
    destination: *const b::WGPUTexelCopyTextureInfo,
    copy_size: *const b::WGPUExtent3D,
) {
    if source.is_null() || destination.is_null() || copy_size.is_null() {
        return;
    }
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    let Some(src) = (unsafe { c_copy_texture(&*source) }) else {
        return;
    };
    let Some(dst) = (unsafe { c_copy_texture(&*destination) }) else {
        return;
    };
    let size = unsafe { c_extent(&*copy_size) };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.copy_texture_to_texture(src, dst, size);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderResolveQuerySet(
    encoder: b::WGPUCommandEncoder,
    query_set: b::WGPUQuerySet,
    first_query: u32,
    query_count: u32,
    destination: b::WGPUBuffer,
    destination_offset: u64,
) {
    let (Some(encoder), Some(query_set), Some(destination)) =
        (unsafe { as_encoder(encoder) }, unsafe { as_query_set(query_set) }, unsafe { as_buffer(destination) })
    else {
        return;
    };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.resolve_query_set(
            &query_set.query_set,
            first_query..first_query.saturating_add(query_count),
            destination,
            destination_offset,
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderWriteTimestamp(
    encoder: b::WGPUCommandEncoder,
    query_set: b::WGPUQuerySet,
    query_index: u32,
) {
    let (Some(encoder), Some(query_set)) = (unsafe { as_encoder(encoder) }, unsafe { as_query_set(query_set) }) else {
        return;
    };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.write_timestamp(&query_set.query_set, query_index);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderFinish(
    encoder: b::WGPUCommandEncoder,
    descriptor: *const b::WGPUCommandBufferDescriptor,
) -> b::WGPUCommandBuffer {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return std::ptr::null_mut();
    };
    let encoder = {
        let mut guard = lock(encoder);
        guard.take()
    };
    let Some(encoder) = encoder else {
        return std::ptr::null_mut();
    };
    let label = if descriptor.is_null() { None } else { unsafe { conv::opt_str_view((*descriptor).label) } };
    let command_buffer = encoder.finish();
    let _ = label;
    new_handle::<b::WGPUCommandBufferImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::CommandBuffer(Mutex::new(Some(command_buffer))),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderInsertDebugMarker(
    encoder: b::WGPUCommandEncoder,
    marker: b::WGPUStringView,
) {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    let marker = unsafe { conv::str_view(marker) };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.insert_debug_marker(&marker);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderPushDebugGroup(encoder: b::WGPUCommandEncoder, group: b::WGPUStringView) {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    let group = unsafe { conv::str_view(group) };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.push_debug_group(&group);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderPopDebugGroup(encoder: b::WGPUCommandEncoder) {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    let mut guard = lock(encoder);
    if let Some(enc) = guard.as_mut() {
        enc.pop_debug_group();
    }
}

// ---------------------------------------------------------------------------
// Compute pass
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderSetPipeline(
    pass: b::WGPUComputePassEncoder,
    pipeline: b::WGPUComputePipeline,
) {
    let (Some(pass), Some(pipeline)) = (unsafe { as_compute_pass(pass) }, unsafe { as_compute_pipeline(pipeline) })
    else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_pipeline(pipeline);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderSetBindGroup(
    pass: b::WGPUComputePassEncoder,
    group_index: u32,
    group: b::WGPUBindGroup,
    dynamic_offset_count: usize,
    dynamic_offsets: *const u32,
) {
    let Some(pass) = (unsafe { as_compute_pass(pass) }) else {
        return;
    };
    let offsets: Vec<w::DynamicOffset> = if dynamic_offset_count > 0 && !dynamic_offsets.is_null() {
        unsafe { std::slice::from_raw_parts(dynamic_offsets, dynamic_offset_count) }.to_vec()
    } else {
        Vec::new()
    };
    let group = unsafe { as_bind_group(group) };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        match group {
            Some(group) => pass.set_bind_group(group_index, group, &offsets),
            None => pass.set_bind_group::<Option<&w::BindGroup>>(group_index, None, &offsets),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderDispatchWorkgroups(
    pass: b::WGPUComputePassEncoder,
    x: u32,
    y: u32,
    z: u32,
) {
    let Some(pass) = (unsafe { as_compute_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.dispatch_workgroups(x, y, z);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderDispatchWorkgroupsIndirect(
    pass: b::WGPUComputePassEncoder,
    buffer: b::WGPUBuffer,
    offset: u64,
) {
    let (Some(pass), Some(buffer)) = (unsafe { as_compute_pass(pass) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.dispatch_workgroups_indirect(buffer, offset);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderEnd(pass: b::WGPUComputePassEncoder) {
    if let Some(pass) = unsafe { as_compute_pass(pass) } {
        let mut guard = lock(pass);
        let _ = guard.take();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderSetImmediates(
    pass: b::WGPUComputePassEncoder,
    offset: u32,
    data: *const u8,
    size: usize,
) {
    let Some(pass) = (unsafe { as_compute_pass(pass) }) else {
        return;
    };
    let slice = if size > 0 && !data.is_null() { unsafe { std::slice::from_raw_parts(data, size) } } else { &[] };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_immediates(offset, slice);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderInsertDebugMarker(
    pass: b::WGPUComputePassEncoder,
    marker: b::WGPUStringView,
) {
    let Some(pass) = (unsafe { as_compute_pass(pass) }) else {
        return;
    };
    let marker = unsafe { conv::str_view(marker) };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.insert_debug_marker(&marker);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderPushDebugGroup(
    pass: b::WGPUComputePassEncoder,
    group: b::WGPUStringView,
) {
    let Some(pass) = (unsafe { as_compute_pass(pass) }) else {
        return;
    };
    let group = unsafe { conv::str_view(group) };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.push_debug_group(&group);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePassEncoderPopDebugGroup(pass: b::WGPUComputePassEncoder) {
    let Some(pass) = (unsafe { as_compute_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.pop_debug_group();
    }
}

// ---------------------------------------------------------------------------
// Render pass
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetPipeline(
    pass: b::WGPURenderPassEncoder,
    pipeline: b::WGPURenderPipeline,
) {
    let (Some(pass), Some(pipeline)) = (unsafe { as_render_pass(pass) }, unsafe { as_render_pipeline(pipeline) })
    else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_pipeline(pipeline);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetBindGroup(
    pass: b::WGPURenderPassEncoder,
    group_index: u32,
    group: b::WGPUBindGroup,
    dynamic_offset_count: usize,
    dynamic_offsets: *const u32,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let offsets: Vec<w::DynamicOffset> = if dynamic_offset_count > 0 && !dynamic_offsets.is_null() {
        unsafe { std::slice::from_raw_parts(dynamic_offsets, dynamic_offset_count) }.to_vec()
    } else {
        Vec::new()
    };
    let group = unsafe { as_bind_group(group) };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        match group {
            Some(group) => pass.set_bind_group(group_index, group, &offsets),
            None => pass.set_bind_group::<Option<&w::BindGroup>>(group_index, None, &offsets),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetVertexBuffer(
    pass: b::WGPURenderPassEncoder,
    slot: u32,
    buffer: b::WGPUBuffer,
    offset: u64,
    size: u64,
) {
    let (Some(pass), Some(buffer)) = (unsafe { as_render_pass(pass) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let end = if size == 0 { buffer.size() } else { offset.saturating_add(size) };
    let slice = buffer.slice(offset..end);
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_vertex_buffer(slot, slice);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetIndexBuffer(
    pass: b::WGPURenderPassEncoder,
    buffer: b::WGPUBuffer,
    format: b::WGPUIndexFormat,
    offset: u64,
    size: u64,
) {
    let (Some(pass), Some(buffer)) = (unsafe { as_render_pass(pass) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let Some(format) = conv::index_format_from_c(format) else {
        return;
    };
    let end = if size == 0 { buffer.size() } else { offset.saturating_add(size) };
    let slice = buffer.slice(offset..end);
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_index_buffer(slice, format);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetViewport(
    pass: b::WGPURenderPassEncoder,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    min_depth: f32,
    max_depth: f32,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_viewport(x, y, width, height, min_depth, max_depth);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetScissorRect(
    pass: b::WGPURenderPassEncoder,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_scissor_rect(x, y, width, height);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetBlendConstant(
    pass: b::WGPURenderPassEncoder,
    color: *const b::WGPUColor,
) {
    if color.is_null() {
        return;
    }
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let c = unsafe { &*color };
    let color = w::Color { r: c.r, g: c.g, b: c.b, a: c.a };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_blend_constant(color);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetStencilReference(pass: b::WGPURenderPassEncoder, reference: u32) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_stencil_reference(reference);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderDraw(
    pass: b::WGPURenderPassEncoder,
    vertex_count: u32,
    instance_count: u32,
    first_vertex: u32,
    first_instance: u32,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.draw(
            first_vertex..first_vertex.saturating_add(vertex_count),
            first_instance..first_instance.saturating_add(instance_count),
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderDrawIndexed(
    pass: b::WGPURenderPassEncoder,
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.draw_indexed(
            first_index..first_index.saturating_add(index_count),
            base_vertex,
            first_instance..first_instance.saturating_add(instance_count),
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderDrawIndirect(
    pass: b::WGPURenderPassEncoder,
    buffer: b::WGPUBuffer,
    offset: u64,
) {
    let (Some(pass), Some(buffer)) = (unsafe { as_render_pass(pass) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.draw_indirect(buffer, offset);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderDrawIndexedIndirect(
    pass: b::WGPURenderPassEncoder,
    buffer: b::WGPUBuffer,
    offset: u64,
) {
    let (Some(pass), Some(buffer)) = (unsafe { as_render_pass(pass) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.draw_indexed_indirect(buffer, offset);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderBeginOcclusionQuery(pass: b::WGPURenderPassEncoder, query_index: u32) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.begin_occlusion_query(query_index);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderEndOcclusionQuery(pass: b::WGPURenderPassEncoder) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.end_occlusion_query();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderWriteTimestamp(
    pass: b::WGPURenderPassEncoder,
    query_set: b::WGPUQuerySet,
    query_index: u32,
) {
    let (Some(pass), Some(query_set)) = (unsafe { as_render_pass(pass) }, unsafe { as_query_set(query_set) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.write_timestamp(&query_set.query_set, query_index);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderSetImmediates(
    pass: b::WGPURenderPassEncoder,
    offset: u32,
    data: *const u8,
    size: usize,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let slice = if size > 0 && !data.is_null() { unsafe { std::slice::from_raw_parts(data, size) } } else { &[] };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.set_immediates(offset, slice);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderInsertDebugMarker(
    pass: b::WGPURenderPassEncoder,
    marker: b::WGPUStringView,
) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let marker = unsafe { conv::str_view(marker) };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.insert_debug_marker(&marker);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderPushDebugGroup(pass: b::WGPURenderPassEncoder, group: b::WGPUStringView) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let group = unsafe { conv::str_view(group) };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.push_debug_group(&group);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderPopDebugGroup(pass: b::WGPURenderPassEncoder) {
    let Some(pass) = (unsafe { as_render_pass(pass) }) else {
        return;
    };
    let mut guard = lock(pass);
    if let Some(pass) = guard.as_mut() {
        pass.pop_debug_group();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPassEncoderEnd(pass: b::WGPURenderPassEncoder) {
    if let Some(pass) = unsafe { as_render_pass(pass) } {
        let mut guard = lock(pass);
        let _ = guard.take();
    }
}
