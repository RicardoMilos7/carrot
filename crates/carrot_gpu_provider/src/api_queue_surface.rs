//! Queue and surface exports.

#![allow(clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::sync::Mutex;

use wgpu as w;

use crate::bindings as b;
use crate::conv;
use crate::helpers::*;
use crate::objects::*;

// ---------------------------------------------------------------------------
// Queue
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueSubmit(
    queue: b::WGPUQueue,
    command_count: usize,
    commands: *const b::WGPUCommandBuffer,
) {
    let Some(queue) = (unsafe { as_queue(queue) }) else {
        return;
    };
    if command_count == 0 || commands.is_null() {
        queue.submit([]);
        return;
    }
    let raw = unsafe { std::slice::from_raw_parts(commands, command_count) };
    let mut buffers: Vec<w::CommandBuffer> = Vec::with_capacity(command_count);
    for ptr in raw {
        let Some(cb) = (unsafe { take_command_buffer(*ptr) }) else {
            return;
        };
        buffers.push(cb);
    }
    queue.submit(buffers);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueWriteBuffer(
    queue: b::WGPUQueue,
    buffer: b::WGPUBuffer,
    buffer_offset: u64,
    data: *const c_void,
    size: usize,
) {
    let (Some(queue), Some(buffer)) = (unsafe { as_queue(queue) }, unsafe { as_buffer(buffer) }) else {
        return;
    };
    let bytes = unsafe { conv::bytes_from_raw(data, size) };
    queue.write_buffer(buffer, buffer_offset, &bytes);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueWriteTexture(
    queue: b::WGPUQueue,
    destination: *const b::WGPUTexelCopyTextureInfo,
    data: *const c_void,
    data_size: usize,
    data_layout: *const b::WGPUTexelCopyBufferLayout,
    write_size: *const b::WGPUExtent3D,
) {
    if destination.is_null() || data_layout.is_null() || write_size.is_null() {
        return;
    }
    let Some(queue) = (unsafe { as_queue(queue) }) else {
        return;
    };
    let Some(dst) = (unsafe { c_copy_texture(&*destination) }) else {
        return;
    };
    let bytes = unsafe { conv::bytes_from_raw(data, data_size) };
    let layout = unsafe { c_buffer_layout(&*data_layout) };
    let size = unsafe { c_extent(&*write_size) };
    queue.write_texture(dst, &bytes, layout, size);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueOnSubmittedWorkDone(
    queue: b::WGPUQueue,
    callback_info: b::WGPUQueueWorkDoneCallbackInfo,
) -> b::WGPUFuture {
    let Some(queue) = (unsafe { as_queue(queue) }) else {
        call_work_done(callback_info, b::WGPUQueueWorkDoneStatus_Error, "invalid queue");
        return b::WGPUFuture { id: 0 };
    };
    let callback = callback_info.callback;
    let u1 = callback_info.userdata1 as usize;
    let u2 = callback_info.userdata2 as usize;
    queue.on_submitted_work_done(move || {
        if let Some(callback) = callback {
            let view = conv::c_view("");
            unsafe {
                callback(b::WGPUQueueWorkDoneStatus_Success, view, u1 as *mut c_void, u2 as *mut c_void);
            }
        }
    });
    b::WGPUFuture { id: 0 }
}

unsafe fn call_work_done(info: b::WGPUQueueWorkDoneCallbackInfo, status: b::WGPUQueueWorkDoneStatus, message: &str) {
    if let Some(callback) = info.callback {
        let view = conv::c_view(message);
        unsafe { callback(status, view, info.userdata1, info.userdata2) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueGetTimestampPeriod(queue: b::WGPUQueue) -> f32 {
    unsafe { as_queue(queue) }.map(|q| q.get_timestamp_period()).unwrap_or(0.0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueSetLabel(queue: b::WGPUQueue, label: b::WGPUStringView) {
    unsafe { set_label(queue, label) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQueueCompactBlas(queue: b::WGPUQueue, blas: b::WGPUBlas) -> b::WGPUBlas {
    let (Some(queue), Some(blas)) = (unsafe { as_queue(queue) }, unsafe { as_blas_data(blas) }) else {
        return std::ptr::null_mut();
    };
    if !blas.ready_for_compaction.load(std::sync::atomic::Ordering::Relaxed) {
        return std::ptr::null_mut();
    }
    let compacted = queue.compact_blas(&blas.blas);
    new_handle::<b::WGPUBlasImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::Blas(BlasData {
            blas: compacted,
            sizes: blas.sizes.clone(),
            flags: blas.flags & !w::AccelerationStructureFlags::ALLOW_COMPACTION,
            ready_for_compaction: std::sync::atomic::AtomicBool::new(false),
        }),
    })
}

// ---------------------------------------------------------------------------
// Surface
// ---------------------------------------------------------------------------

fn composite_alpha_to_c(mode: w::CompositeAlphaMode) -> b::WGPUCompositeAlphaMode {
    match mode {
        w::CompositeAlphaMode::Auto => b::WGPUCompositeAlphaMode_Auto,
        w::CompositeAlphaMode::Opaque => b::WGPUCompositeAlphaMode_Opaque,
        w::CompositeAlphaMode::PreMultiplied => b::WGPUCompositeAlphaMode_Premultiplied,
        w::CompositeAlphaMode::PostMultiplied => b::WGPUCompositeAlphaMode_Unpremultiplied,
        w::CompositeAlphaMode::Inherit => b::WGPUCompositeAlphaMode_Inherit,
    }
}

fn composite_alpha_from_c(mode: b::WGPUCompositeAlphaMode) -> w::CompositeAlphaMode {
    match mode as u32 {
        x if x == b::WGPUCompositeAlphaMode_Opaque as u32 => w::CompositeAlphaMode::Opaque,
        x if x == b::WGPUCompositeAlphaMode_Premultiplied as u32 => w::CompositeAlphaMode::PreMultiplied,
        x if x == b::WGPUCompositeAlphaMode_Unpremultiplied as u32 => w::CompositeAlphaMode::PostMultiplied,
        x if x == b::WGPUCompositeAlphaMode_Inherit as u32 => w::CompositeAlphaMode::Inherit,
        _ => w::CompositeAlphaMode::Auto,
    }
}

fn present_mode_to_c(mode: w::PresentMode) -> b::WGPUPresentMode {
    match mode {
        w::PresentMode::Fifo | w::PresentMode::AutoVsync => b::WGPUPresentMode_Fifo,
        w::PresentMode::FifoRelaxed => b::WGPUPresentMode_FifoRelaxed,
        w::PresentMode::Immediate | w::PresentMode::AutoNoVsync => b::WGPUPresentMode_Immediate,
        w::PresentMode::Mailbox => b::WGPUPresentMode_Mailbox,
    }
}

fn present_mode_from_c(mode: b::WGPUPresentMode) -> w::PresentMode {
    match mode as u32 {
        x if x == b::WGPUPresentMode_Fifo as u32 => w::PresentMode::Fifo,
        x if x == b::WGPUPresentMode_FifoRelaxed as u32 => w::PresentMode::FifoRelaxed,
        x if x == b::WGPUPresentMode_Immediate as u32 => w::PresentMode::Immediate,
        x if x == b::WGPUPresentMode_Mailbox as u32 => w::PresentMode::Mailbox,
        _ => w::PresentMode::AutoVsync,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfaceGetCapabilities(
    surface: b::WGPUSurface,
    adapter: b::WGPUAdapter,
    capabilities: *mut b::WGPUSurfaceCapabilities,
) -> b::WGPUStatus {
    if capabilities.is_null() {
        return b::WGPUStatus_Error;
    }
    let (Some(surface), Some(adapter)) = (unsafe { as_surface(surface) }, unsafe { as_adapter(adapter) }) else {
        return b::WGPUStatus_Error;
    };
    let caps = surface.surface.get_capabilities(adapter);
    let formats: Vec<b::WGPUTextureFormat> = caps.formats.iter().map(|f| conv::texture_format_to_c(*f)).collect();
    let present_modes: Vec<b::WGPUPresentMode> = caps.present_modes.iter().map(|m| present_mode_to_c(*m)).collect();
    let alpha_modes: Vec<b::WGPUCompositeAlphaMode> =
        caps.alpha_modes.iter().map(|m| composite_alpha_to_c(*m)).collect();
    let formats_ptr = unsafe { alloc_slice(&formats) };
    let present_ptr = unsafe { alloc_slice(&present_modes) };
    let alpha_ptr = unsafe { alloc_slice(&alpha_modes) };
    let out = unsafe { &mut *capabilities };
    out.nextInChain = std::ptr::null_mut();
    out.usages = conv::texture_usage_to_c(caps.usages);
    out.formatCount = formats.len();
    out.formats = formats_ptr;
    out.presentModeCount = present_modes.len();
    out.presentModes = present_ptr;
    out.alphaModeCount = alpha_modes.len();
    out.alphaModes = alpha_ptr;
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfaceCapabilitiesFreeMembers(capabilities: b::WGPUSurfaceCapabilities) {
    unsafe {
        if !capabilities.formats.is_null() {
            free_ptr(capabilities.formats as *mut c_void);
        }
        if !capabilities.presentModes.is_null() {
            free_ptr(capabilities.presentModes as *mut c_void);
        }
        if !capabilities.alphaModes.is_null() {
            free_ptr(capabilities.alphaModes as *mut c_void);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfaceConfigure(surface: b::WGPUSurface, config: *const b::WGPUSurfaceConfiguration) {
    if config.is_null() {
        return;
    }
    let Some(surface) = (unsafe { as_surface(surface) }) else {
        return;
    };
    let config = unsafe { &*config };
    let Some(device) = (unsafe { as_device(config.device) }) else {
        return;
    };
    let Some(format) = conv::texture_format_from_c(config.format) else {
        return;
    };
    let mut desired_latency = 2u32;
    let mut chain = config.nextInChain;
    while !chain.is_null() {
        let ch = unsafe { &*chain };
        if ch.sType as u32 == b::WGPUSType_SurfaceConfigurationExtras as u32 {
            let extra = unsafe { &*(chain as *const b::WGPUSurfaceConfigurationExtras) };
            if extra.desiredMaximumFrameLatency != 0 {
                desired_latency = extra.desiredMaximumFrameLatency;
            }
        }
        chain = ch.next;
    }
    let view_formats: Vec<w::TextureFormat> = if config.viewFormatCount > 0 && !config.viewFormats.is_null() {
        unsafe { std::slice::from_raw_parts(config.viewFormats, config.viewFormatCount) }
            .iter()
            .filter_map(|f| conv::texture_format_from_c(*f))
            .collect()
    } else {
        Vec::new()
    };
    let wgpu_config = w::SurfaceConfiguration {
        usage: conv::texture_usage_from_c(config.usage),
        format,
        color_space: w::SurfaceColorSpace::Auto,
        width: config.width,
        height: config.height,
        present_mode: present_mode_from_c(config.presentMode),
        desired_maximum_frame_latency: desired_latency,
        alpha_mode: composite_alpha_from_c(config.alphaMode),
        view_formats,
    };
    // Dropping a pending frame before reconfiguring is required by wgpu.
    let _ = lock(&surface.frame).take();
    surface.surface.configure(&device.device, &wgpu_config);
    *lock(&surface.queue) = Some(device.queue.clone());
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfaceUnconfigure(surface: b::WGPUSurface) {
    let Some(surface) = (unsafe { as_surface(surface) }) else {
        return;
    };
    let _ = lock(&surface.frame).take();
    let _ = lock(&surface.queue).take();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfaceGetCurrentTexture(
    surface: b::WGPUSurface,
    surface_texture: *mut b::WGPUSurfaceTexture,
) {
    if surface_texture.is_null() {
        return;
    }
    let out = unsafe { &mut *surface_texture };
    out.nextInChain = std::ptr::null_mut();
    out.texture = std::ptr::null_mut();
    out.status = b::WGPUSurfaceGetCurrentTextureStatus_Error;
    let Some(surface) = (unsafe { as_surface(surface) }) else {
        return;
    };
    // Replace any frame that was not presented.
    let _ = lock(&surface.frame).take();
    match surface.surface.get_current_texture() {
        w::CurrentSurfaceTexture::Success(frame) => {
            let handle = new_handle::<b::WGPUTextureImpl>(Object {
                label: Mutex::new(String::new()),
                inner: Inner::Texture(TextureData { texture: frame.texture.clone(), binding_view_dimension: None }),
            });
            *lock(&surface.frame) = Some(frame);
            out.texture = handle;
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal;
        }
        w::CurrentSurfaceTexture::Suboptimal(frame) => {
            let handle = new_handle::<b::WGPUTextureImpl>(Object {
                label: Mutex::new(String::new()),
                inner: Inner::Texture(TextureData { texture: frame.texture.clone(), binding_view_dimension: None }),
            });
            *lock(&surface.frame) = Some(frame);
            out.texture = handle;
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal;
        }
        w::CurrentSurfaceTexture::Timeout => {
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_Timeout;
        }
        w::CurrentSurfaceTexture::Occluded => {
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_Occluded;
        }
        w::CurrentSurfaceTexture::Outdated => {
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_Outdated;
        }
        w::CurrentSurfaceTexture::Lost => {
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_Lost;
        }
        w::CurrentSurfaceTexture::Validation => {
            out.status = b::WGPUSurfaceGetCurrentTextureStatus_Error;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfacePresent(surface: b::WGPUSurface) -> b::WGPUStatus {
    let Some(surface) = (unsafe { as_surface(surface) }) else {
        return b::WGPUStatus_Error;
    };
    let Some(frame) = lock(&surface.frame).take() else {
        return b::WGPUStatus_Error;
    };
    let Some(queue) = lock(&surface.queue).clone() else {
        return b::WGPUStatus_Error;
    };
    queue.present(frame);
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSurfaceSetLabel(surface: b::WGPUSurface, label: b::WGPUStringView) {
    unsafe { set_label(surface, label) };
}
