//! Device, buffer, texture, sampler and shader exports.

#![allow(clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::{Mutex, RwLockReadGuard};

use wgpu as w;

use crate::bindings as b;
use crate::conv;
use crate::helpers::*;
use crate::objects::*;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceDestroy(device: b::WGPUDevice) {
    if let Some(d) = unsafe { as_device(device) } {
        d.device.destroy();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDevicePoll(
    device: b::WGPUDevice,
    wait: b::WGPUBool,
    submission_index: *const b::WGPUSubmissionIndex,
) -> b::WGPUBool {
    let Some(d) = (unsafe { as_device(device) }) else {
        return 0;
    };
    let _ = submission_index;
    let poll_type =
        if wait != 0 { w::PollType::Wait { submission_index: None, timeout: None } } else { w::PollType::Poll };
    match d.device.poll(poll_type) {
        Ok(_) => 1,
        Err(_) => 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceGetQueue(device: b::WGPUDevice) -> b::WGPUQueue {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    new_handle::<b::WGPUQueueImpl>(Object { label: Mutex::new(String::new()), inner: Inner::Queue(d.queue.clone()) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceGetLimits(device: b::WGPUDevice, limits: *mut b::WGPULimits) -> b::WGPUStatus {
    let Some(d) = (unsafe { as_device(device) }) else {
        return b::WGPUStatus_Error;
    };
    let l = d.device.limits();
    unsafe { limits_to_c(&l, limits) };
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceGetFeatures(device: b::WGPUDevice, features: *mut b::WGPUSupportedFeatures) {
    if features.is_null() {
        return;
    }
    let Some(d) = (unsafe { as_device(device) }) else {
        unsafe {
            (*features).featureCount = 0;
            (*features).features = std::ptr::null();
        }
        return;
    };
    let supported = d.device.features();
    let names: Vec<b::WGPUFeatureName> = conv::all_feature_names()
        .into_iter()
        .filter(|name| conv::feature_from_c(*name).is_some_and(|f| supported.contains(f)))
        .collect();
    let ptr = unsafe { alloc_slice(&names) };
    unsafe {
        (*features).featureCount = names.len();
        (*features).features = ptr;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceHasFeature(device: b::WGPUDevice, feature: b::WGPUFeatureName) -> b::WGPUBool {
    let Some(d) = (unsafe { as_device(device) }) else {
        return 0;
    };
    let Some(feature) = conv::feature_from_c(feature) else {
        return 0;
    };
    d.device.features().contains(feature) as b::WGPUBool
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceGetAdapterInfo(
    device: b::WGPUDevice,
    info: *mut b::WGPUAdapterInfo,
) -> b::WGPUStatus {
    if info.is_null() {
        return b::WGPUStatus_Error;
    }
    let Some(d) = (unsafe { as_device(device) }) else {
        return b::WGPUStatus_Error;
    };
    let ai = d.device.adapter_info();
    let out = unsafe { &mut *info };
    out.nextInChain = std::ptr::null_mut();
    out.vendor = unsafe { alloc_string(&ai.vendor.to_string()) };
    out.architecture = unsafe { alloc_string("") };
    out.device = unsafe { alloc_string(&ai.name) };
    out.description = unsafe { alloc_string(&ai.driver) };
    out.backendType = conv::backend_type_to_c(ai.backend);
    out.adapterType = conv::adapter_type_to_c(ai.device_type);
    out.vendorID = ai.vendor;
    out.deviceID = ai.device;
    out.subgroupMinSize = 0;
    out.subgroupMaxSize = 0;
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDevicePushErrorScope(device: b::WGPUDevice, filter: b::WGPUErrorFilter) {
    let Some(d) = (unsafe { as_device(device) }) else {
        return;
    };
    let filter = match filter as u32 {
        x if x == b::WGPUErrorFilter_OutOfMemory as u32 => w::ErrorFilter::OutOfMemory,
        x if x == b::WGPUErrorFilter_Internal as u32 => w::ErrorFilter::Internal,
        _ => w::ErrorFilter::Validation,
    };
    push_error_scope(&d.device, filter, device as usize);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDevicePopErrorScope(
    device: b::WGPUDevice,
    callback_info: b::WGPUPopErrorScopeCallbackInfo,
) -> b::WGPUFuture {
    let Some(d) = (unsafe { as_device(device) }) else {
        call_pop_scope(callback_info, b::WGPUPopErrorScopeStatus_Error, b::WGPUErrorType_Unknown, "invalid device");
        return b::WGPUFuture { id: 0 };
    };
    let Some(entry) = pop_error_scope(device as usize) else {
        call_pop_scope(callback_info, b::WGPUPopErrorScopeStatus_Error, b::WGPUErrorType_Unknown, "no error scope");
        return b::WGPUFuture { id: 0 };
    };
    let detail = entry.shader_detail;
    let future = entry.guard.pop();
    // The C package expects the validation result synchronously after pop.
    // Polling wakes any errors that were recorded by earlier device work.
    let _ = d.device.poll(w::PollType::Poll);
    let result = pollster::block_on(future);
    match result {
        Some(error) => {
            let kind = error_type_to_c(&error);
            let mut message = error_message(&error);
            if message.contains("get_compilation_info")
                && let Some(detail) = detail
            {
                message = detail;
            }
            call_pop_scope(callback_info, b::WGPUPopErrorScopeStatus_Success, kind, &message);
        }
        None => call_pop_scope(callback_info, b::WGPUPopErrorScopeStatus_Success, b::WGPUErrorType_NoError, ""),
    }
    b::WGPUFuture { id: 0 }
}

unsafe fn call_pop_scope(
    info: b::WGPUPopErrorScopeCallbackInfo,
    status: b::WGPUPopErrorScopeStatus,
    kind: b::WGPUErrorType,
    message: &str,
) {
    if let Some(callback) = info.callback {
        let view = conv::c_view(message);
        unsafe { callback(status, kind, view, info.userdata1, info.userdata2) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateShaderModule(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUShaderModuleDescriptor,
) -> b::WGPUShaderModule {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let mut code = String::new();
    let mut chain = desc.nextInChain;
    while !chain.is_null() {
        let ch = unsafe { &*chain };
        if ch.sType as u32 == b::WGPUSType_ShaderSourceWGSL as u32 {
            let src = unsafe { &*(chain as *const b::WGPUShaderSourceWGSL) };
            code = unsafe { conv::str_view(src.code) };
            break;
        }
        chain = ch.next;
    }
    let internal_scope = if has_validation_scope(device as usize) {
        None
    } else {
        Some(d.device.push_error_scope(w::ErrorFilter::Validation))
    };
    let module = d.device.create_shader_module(w::ShaderModuleDescriptor {
        label: label.as_deref(),
        source: w::ShaderSource::Wgsl(code.into()),
    });
    let compilation = pollster::block_on(module.get_compilation_info());
    let detail = {
        let messages: Vec<&str> = compilation
            .messages
            .iter()
            .filter(|message| matches!(message.message_type, w::CompilationMessageType::Error))
            .map(|message| message.message.as_str())
            .collect();
        if messages.is_empty() { None } else { Some(messages.join("\n")) }
    };
    if let Some(detail) = detail.as_ref() {
        let _ = set_shader_detail(device as usize, detail.clone());
    }
    if let Some(guard) = internal_scope {
        let _ = d.device.poll(w::PollType::Poll);
        let result = pollster::block_on(guard.pop());
        if let Some(error) = result {
            let message = detail.unwrap_or_else(|| error_message(&error));
            let kind = error_type_to_c(&error);
            let handle = d.handle.load(std::sync::atomic::Ordering::Relaxed);
            unsafe { call_uncaptured_message(d.callbacks, handle, kind, &message) };
        }
    }
    new_handle::<b::WGPUShaderModuleImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::ShaderModule(module),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuShaderModuleGetCompilationInfo(
    module: b::WGPUShaderModule,
    callback_info: b::WGPUCompilationInfoCallbackInfo,
) -> b::WGPUFuture {
    let Some(module) = (unsafe { as_shader_module(module) }) else {
        return b::WGPUFuture { id: 0 };
    };
    let info = pollster::block_on(module.get_compilation_info());
    let owned_messages: Vec<(String, w::CompilationMessage)> =
        info.messages.iter().map(|m| (m.message.clone(), m.clone())).collect();
    let messages: Vec<b::WGPUCompilationMessage> = owned_messages
        .iter()
        .map(|(text, m)| b::WGPUCompilationMessage {
            nextInChain: std::ptr::null_mut(),
            message: unsafe { alloc_string(text) },
            type_: match m.message_type {
                w::CompilationMessageType::Error => b::WGPUCompilationMessageType_Error,
                w::CompilationMessageType::Warning => b::WGPUCompilationMessageType_Warning,
                w::CompilationMessageType::Info => b::WGPUCompilationMessageType_Info,
            },
            lineNum: m.location.map(|l| l.line_number as u64).unwrap_or(0),
            linePos: m.location.map(|l| l.line_position as u64).unwrap_or(0),
            offset: m.location.map(|l| l.offset as u64).unwrap_or(0),
            length: m.location.map(|l| l.length as u64).unwrap_or(0),
        })
        .collect();
    let messages_ptr = unsafe { alloc_slice(&messages) };
    let compilation = b::WGPUCompilationInfo {
        nextInChain: std::ptr::null_mut(),
        messageCount: messages.len(),
        messages: messages_ptr,
    };
    if let Some(callback) = callback_info.callback {
        unsafe {
            callback(
                b::WGPUCompilationInfoRequestStatus_Success,
                &compilation,
                callback_info.userdata1,
                callback_info.userdata2,
            );
        }
    }
    for message in &messages {
        let mut view = message.message;
        unsafe { free_string(&mut view) };
    }
    unsafe { free_ptr(messages_ptr) };
    b::WGPUFuture { id: 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateBuffer(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUBufferDescriptor,
) -> b::WGPUBuffer {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let mapped_at_creation = desc.mappedAtCreation != 0;
    let buffer = d.device.create_buffer(&w::BufferDescriptor {
        label: label.as_deref(),
        size: desc.size,
        usage: conv::buffer_usage_from_c(desc.usage),
        mapped_at_creation,
    });
    new_handle::<b::WGPUBufferImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::Buffer(BufferData::new(buffer, mapped_at_creation)),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateTexture(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUTextureDescriptor,
) -> b::WGPUTexture {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let format = match conv::texture_format_from_c(desc.format) {
        Some(f) => f,
        None => return std::ptr::null_mut(),
    };
    let view_formats: Vec<w::TextureFormat> = if desc.viewFormatCount > 0 && !desc.viewFormats.is_null() {
        unsafe { std::slice::from_raw_parts(desc.viewFormats, desc.viewFormatCount) }
            .iter()
            .filter_map(|f| conv::texture_format_from_c(*f))
            .collect()
    } else {
        Vec::new()
    };
    let mut texture_binding_view_dimension = None;
    let mut chain = desc.nextInChain;
    while !chain.is_null() {
        let ch = unsafe { &*chain };
        if ch.sType as u32 == b::WGPUSType_TextureBindingViewDimension as u32 {
            let extra = unsafe { &*(chain as *const b::WGPUTextureBindingViewDimension) };
            texture_binding_view_dimension = conv::texture_view_dimension_from_c(extra.textureBindingViewDimension);
        }
        chain = ch.next;
    }
    let texture = d.device.create_texture(&w::TextureDescriptor {
        label: label.as_deref(),
        size: w::Extent3d {
            width: desc.size.width,
            height: desc.size.height,
            depth_or_array_layers: desc.size.depthOrArrayLayers,
        },
        mip_level_count: desc.mipLevelCount.max(1),
        sample_count: desc.sampleCount.max(1),
        dimension: conv::texture_dimension_from_c(desc.dimension),
        format,
        usage: conv::texture_usage_from_c(desc.usage),
        view_formats: &view_formats,
        texture_binding_view_dimension,
    });
    new_handle::<b::WGPUTextureImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::Texture(TextureData { texture, binding_view_dimension: texture_binding_view_dimension }),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureCreateView(
    texture: b::WGPUTexture,
    descriptor: *const b::WGPUTextureViewDescriptor,
) -> b::WGPUTextureView {
    let Some(texture) = (unsafe { as_texture(texture) }) else {
        return std::ptr::null_mut();
    };
    let label = if descriptor.is_null() { None } else { unsafe { conv::opt_str_view((*descriptor).label) } };
    let desc = if descriptor.is_null() {
        w::TextureViewDescriptor::default()
    } else {
        let d = unsafe { &*descriptor };
        let mut swizzle = w::TextureComponentSwizzle::default();
        let mut chain = d.nextInChain;
        while !chain.is_null() {
            let ch = unsafe { &*chain };
            if ch.sType as u32 == b::WGPUSType_TextureComponentSwizzleDescriptor as u32 {
                let extra = unsafe { &*(chain as *const b::WGPUTextureComponentSwizzleDescriptor) };
                swizzle = conv::texture_component_swizzle_from_c(&extra.swizzle);
            }
            chain = ch.next;
        }
        w::TextureViewDescriptor {
            label: label.as_deref(),
            format: if d.format == 0 { None } else { conv::texture_format_from_c(d.format) },
            dimension: if d.dimension == 0 { None } else { conv::texture_view_dimension_from_c(d.dimension) },
            usage: if d.usage == 0 { None } else { Some(conv::texture_usage_from_c(d.usage)) },
            aspect: conv::texture_aspect_from_c(d.aspect),
            base_mip_level: d.baseMipLevel,
            mip_level_count: if d.mipLevelCount == 0 { None } else { Some(d.mipLevelCount) },
            base_array_layer: d.baseArrayLayer,
            array_layer_count: if d.arrayLayerCount == 0 { None } else { Some(d.arrayLayerCount) },
            swizzle,
        }
    };
    let view = texture.create_view(&desc);
    new_handle::<b::WGPUTextureViewImpl>(Object { label: Mutex::new(String::new()), inner: Inner::TextureView(view) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateSampler(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUSamplerDescriptor,
) -> b::WGPUSampler {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let mut border_color = None;
    let mut chain = desc.nextInChain;
    while !chain.is_null() {
        let ch = unsafe { &*chain };
        if ch.sType as u32 == b::WGPUSType_SamplerDescriptorExtras as u32 {
            let extra = unsafe { &*(chain as *const b::WGPUSamplerDescriptorExtras) };
            border_color = match extra.samplerBorderColor as u32 {
                x if x == b::WGPUSamplerBorderColor_TransparentBlack as u32 => {
                    Some(w::SamplerBorderColor::TransparentBlack)
                }
                x if x == b::WGPUSamplerBorderColor_OpaqueBlack as u32 => Some(w::SamplerBorderColor::OpaqueBlack),
                x if x == b::WGPUSamplerBorderColor_OpaqueWhite as u32 => Some(w::SamplerBorderColor::OpaqueWhite),
                _ => None,
            };
        }
        chain = ch.next;
    }
    let sampler = d.device.create_sampler(&w::SamplerDescriptor {
        label: label.as_deref(),
        address_mode_u: conv::address_mode_from_c(desc.addressModeU),
        address_mode_v: conv::address_mode_from_c(desc.addressModeV),
        address_mode_w: conv::address_mode_from_c(desc.addressModeW),
        mag_filter: conv::filter_mode_from_c(desc.magFilter),
        min_filter: conv::filter_mode_from_c(desc.minFilter),
        mipmap_filter: conv::mipmap_filter_from_c(desc.mipmapFilter),
        lod_min_clamp: desc.lodMinClamp,
        lod_max_clamp: desc.lodMaxClamp,
        compare: conv::compare_function_from_c(desc.compare),
        anisotropy_clamp: desc.maxAnisotropy.max(1),
        border_color,
    });
    new_handle::<b::WGPUSamplerImpl>(Object { label: Mutex::new(String::new()), inner: Inner::Sampler(sampler) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateBindGroupLayout(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUBindGroupLayoutDescriptor,
) -> b::WGPUBindGroupLayout {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let c_entries = if desc.entryCount > 0 && !desc.entries.is_null() {
        unsafe { std::slice::from_raw_parts(desc.entries, desc.entryCount) }
    } else {
        &[]
    };
    let entries: Vec<w::BindGroupLayoutEntry> = c_entries.iter().map(bind_group_layout_entry_from_c).collect();
    let layout =
        d.device.create_bind_group_layout(&w::BindGroupLayoutDescriptor { label: label.as_deref(), entries: &entries });
    new_handle::<b::WGPUBindGroupLayoutImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::BindGroupLayout(layout),
    })
}

fn bind_group_layout_entry_from_c(e: &b::WGPUBindGroupLayoutEntry) -> w::BindGroupLayoutEntry {
    let visibility = conv::shader_stage_from_c(e.visibility);
    let count = if e.bindingArraySize > 0 { NonZeroU32::new(e.bindingArraySize) } else { None };
    let mut chain = e.nextInChain;
    while !chain.is_null() {
        let ch = unsafe { &*chain };
        if ch.sType as u32 == b::WGPUSType_BindGroupLayoutEntryAccelerationStructure as u32 {
            let extra = unsafe { &*(chain as *const b::WGPUBindGroupLayoutEntryAccelerationStructure) };
            return w::BindGroupLayoutEntry {
                binding: e.binding,
                visibility,
                ty: w::BindingType::AccelerationStructure { vertex_return: extra.vertexReturn != 0 },
                count,
            };
        }
        chain = ch.next;
    }
    let ty = if e.buffer.type_ != 0 {
        w::BindingType::Buffer {
            ty: match e.buffer.type_ as u32 {
                x if x == b::WGPUBufferBindingType_Uniform as u32 => w::BufferBindingType::Uniform,
                x if x == b::WGPUBufferBindingType_ReadOnlyStorage as u32 => {
                    w::BufferBindingType::Storage { read_only: true }
                }
                _ => w::BufferBindingType::Storage { read_only: false },
            },
            has_dynamic_offset: e.buffer.hasDynamicOffset != 0,
            min_binding_size: if e.buffer.minBindingSize == 0 || e.buffer.minBindingSize == u64::MAX {
                None
            } else {
                NonZeroU64::new(e.buffer.minBindingSize)
            },
        }
    } else if e.sampler.type_ != 0 {
        w::BindingType::Sampler(match e.sampler.type_ as u32 {
            x if x == b::WGPUSamplerBindingType_NonFiltering as u32 => w::SamplerBindingType::NonFiltering,
            x if x == b::WGPUSamplerBindingType_Comparison as u32 => w::SamplerBindingType::Comparison,
            _ => w::SamplerBindingType::Filtering,
        })
    } else if e.storageTexture.access != 0 {
        w::BindingType::StorageTexture {
            access: match e.storageTexture.access as u32 {
                x if x == b::WGPUStorageTextureAccess_ReadOnly as u32 => w::StorageTextureAccess::ReadOnly,
                x if x == b::WGPUStorageTextureAccess_ReadWrite as u32 => w::StorageTextureAccess::ReadWrite,
                _ => w::StorageTextureAccess::WriteOnly,
            },
            format: conv::texture_format_from_c(e.storageTexture.format).unwrap_or(w::TextureFormat::Rgba8Unorm),
            view_dimension: conv::texture_view_dimension_from_c(e.storageTexture.viewDimension)
                .unwrap_or(w::TextureViewDimension::D2),
        }
    } else if e.texture.sampleType != 0 {
        w::BindingType::Texture {
            sample_type: match e.texture.sampleType as u32 {
                x if x == b::WGPUTextureSampleType_UnfilterableFloat as u32 => {
                    w::TextureSampleType::Float { filterable: false }
                }
                x if x == b::WGPUTextureSampleType_Depth as u32 => w::TextureSampleType::Depth,
                x if x == b::WGPUTextureSampleType_Sint as u32 => w::TextureSampleType::Sint,
                x if x == b::WGPUTextureSampleType_Uint as u32 => w::TextureSampleType::Uint,
                _ => w::TextureSampleType::Float { filterable: true },
            },
            view_dimension: conv::texture_view_dimension_from_c(e.texture.viewDimension)
                .unwrap_or(w::TextureViewDimension::D2),
            multisampled: e.texture.multisampled != 0,
        }
    } else {
        w::BindingType::Sampler(w::SamplerBindingType::Filtering)
    };
    w::BindGroupLayoutEntry { binding: e.binding, visibility, ty, count }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateBindGroup(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUBindGroupDescriptor,
) -> b::WGPUBindGroup {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let Some(layout) = (unsafe { as_bind_group_layout(desc.layout) }) else {
        return std::ptr::null_mut();
    };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let c_entries = if desc.entryCount > 0 && !desc.entries.is_null() {
        unsafe { std::slice::from_raw_parts(desc.entries, desc.entryCount) }
    } else {
        &[]
    };
    fn acceleration_tlas(mut chain: *mut b::WGPUChainedStruct) -> Option<b::WGPUTlas> {
        while !chain.is_null() {
            let ch = unsafe { &*chain };
            if ch.sType as u32 == b::WGPUSType_BindGroupEntryAccelerationStructure as u32 {
                let extra = unsafe { &*(chain as *const b::WGPUBindGroupEntryAccelerationStructure) };
                return Some(extra.tlas);
            }
            chain = ch.next;
        }
        None
    }
    let mut unique_tlas: Vec<b::WGPUTlas> = Vec::new();
    for e in c_entries {
        if let Some(handle) = acceleration_tlas(e.nextInChain)
            && !unique_tlas.contains(&handle)
        {
            if (unsafe { as_tlas_data(handle) }).is_none() {
                return std::ptr::null_mut();
            }
            unique_tlas.push(handle);
        }
    }
    let mut tlas_guards: Vec<(b::WGPUTlas, RwLockReadGuard<'_, w::Tlas>)> = Vec::with_capacity(unique_tlas.len());
    for handle in unique_tlas {
        let Some(data) = (unsafe { as_tlas_data(handle) }) else {
            return std::ptr::null_mut();
        };
        tlas_guards.push((handle, read_lock(&data.tlas)));
    }
    let mut entries: Vec<w::BindGroupEntry> = Vec::with_capacity(c_entries.len());
    for e in c_entries {
        let resource = if let Some(handle) = acceleration_tlas(e.nextInChain) {
            let Some(tlas) = tlas_guards.iter().find(|(current, _)| *current == handle).map(|(_, guard)| &**guard)
            else {
                return std::ptr::null_mut();
            };
            w::BindingResource::AccelerationStructure(tlas)
        } else if !e.buffer.is_null() {
            let Some(buffer) = (unsafe { as_buffer(e.buffer) }) else {
                return std::ptr::null_mut();
            };
            w::BindingResource::Buffer(w::BufferBinding {
                buffer,
                offset: e.offset,
                size: if e.size == u64::MAX { None } else { NonZeroU64::new(e.size) },
            })
        } else if !e.sampler.is_null() {
            let Some(sampler) = (unsafe { as_sampler(e.sampler) }) else {
                return std::ptr::null_mut();
            };
            w::BindingResource::Sampler(sampler)
        } else if !e.textureView.is_null() {
            let Some(view) = (unsafe { as_texture_view(e.textureView) }) else {
                return std::ptr::null_mut();
            };
            w::BindingResource::TextureView(view)
        } else {
            continue;
        };
        entries.push(w::BindGroupEntry { binding: e.binding, resource });
    }
    let group =
        d.device.create_bind_group(&w::BindGroupDescriptor { label: label.as_deref(), layout, entries: &entries });
    new_handle::<b::WGPUBindGroupImpl>(Object { label: Mutex::new(String::new()), inner: Inner::BindGroup(group) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreatePipelineLayout(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUPipelineLayoutDescriptor,
) -> b::WGPUPipelineLayout {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let c_layouts = if desc.bindGroupLayoutCount > 0 && !desc.bindGroupLayouts.is_null() {
        unsafe { std::slice::from_raw_parts(desc.bindGroupLayouts, desc.bindGroupLayoutCount) }
    } else {
        &[]
    };
    let mut layouts: Vec<Option<&w::BindGroupLayout>> = Vec::with_capacity(c_layouts.len());
    for ptr in c_layouts {
        if ptr.is_null() {
            layouts.push(None);
        } else {
            let Some(layout) = (unsafe { as_bind_group_layout(*ptr) }) else {
                return std::ptr::null_mut();
            };
            layouts.push(Some(layout));
        }
    }
    let layout = d.device.create_pipeline_layout(&w::PipelineLayoutDescriptor {
        label: label.as_deref(),
        bind_group_layouts: &layouts,
        immediate_size: desc.immediateSize,
    });
    new_handle::<b::WGPUPipelineLayoutImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::PipelineLayout(layout),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateQuerySet(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUQuerySetDescriptor,
) -> b::WGPUQuerySet {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let ty = match desc.type_ as u32 {
        x if x == b::WGPUQueryType_Timestamp as u32 => w::QueryType::Timestamp,
        _ => w::QueryType::Occlusion,
    };
    let query_set =
        d.device.create_query_set(&w::QuerySetDescriptor { label: label.as_deref(), ty, count: desc.count });
    new_handle::<b::WGPUQuerySetImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::QuerySet(QuerySetData { query_set, query_type: ty, count: desc.count }),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateCommandEncoder(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUCommandEncoderDescriptor,
) -> b::WGPUCommandEncoder {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    let label = if descriptor.is_null() { None } else { unsafe { conv::opt_str_view((*descriptor).label) } };
    let encoder = d.device.create_command_encoder(&w::CommandEncoderDescriptor { label: label.as_deref() });
    new_handle::<b::WGPUCommandEncoderImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::CommandEncoder(Mutex::new(Some(encoder))),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateComputePipeline(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUComputePipelineDescriptor,
) -> b::WGPUComputePipeline {
    unsafe { create_compute_pipeline(device, descriptor, std::ptr::null_mut()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrotGpuCreateComputePipelineCached(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUComputePipelineDescriptor,
    cache: *mut c_void,
) -> b::WGPUComputePipeline {
    unsafe { create_compute_pipeline(device, descriptor, cache) }
}

unsafe fn create_compute_pipeline(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUComputePipelineDescriptor,
    cache_handle: *mut c_void,
) -> b::WGPUComputePipeline {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let cache = if cache_handle.is_null() {
        None
    } else {
        let Some(cache) = (unsafe { crate::pipeline_cache::for_device(cache_handle, d) }) else {
            return std::ptr::null_mut();
        };
        Some(cache)
    };
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let layout = if desc.layout.is_null() { None } else { unsafe { as_pipeline_layout(desc.layout) } };
    let Some(module) = (unsafe { as_shader_module(desc.compute.module) }) else {
        return std::ptr::null_mut();
    };
    let entry = unsafe { conv::str_view(desc.compute.entryPoint) };
    let entry_point = if entry.is_empty() { None } else { Some(entry.as_str()) };
    let keys: Vec<String> = if desc.compute.constantCount > 0 && !desc.compute.constants.is_null() {
        unsafe { std::slice::from_raw_parts(desc.compute.constants, desc.compute.constantCount) }
            .iter()
            .map(|c| unsafe { conv::str_view(c.key) })
            .collect()
    } else {
        Vec::new()
    };
    let values: Vec<f64> = if desc.compute.constantCount > 0 && !desc.compute.constants.is_null() {
        unsafe { std::slice::from_raw_parts(desc.compute.constants, desc.compute.constantCount) }
            .iter()
            .map(|c| c.value)
            .collect()
    } else {
        Vec::new()
    };
    let constants: Vec<(&str, f64)> = keys.iter().zip(values.iter()).map(|(k, v)| (k.as_str(), *v)).collect();
    let pipeline = d.device.create_compute_pipeline(&w::ComputePipelineDescriptor {
        label: label.as_deref(),
        layout,
        module,
        entry_point,
        compilation_options: w::PipelineCompilationOptions {
            constants: &constants,
            zero_initialize_workgroup_memory: true,
        },
        cache,
    });
    new_handle::<b::WGPUComputePipelineImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::ComputePipeline(pipeline),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateRenderPipeline(
    device: b::WGPUDevice,
    descriptor: *const b::WGPURenderPipelineDescriptor,
) -> b::WGPURenderPipeline {
    unsafe { create_render_pipeline(device, descriptor, std::ptr::null_mut()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrotGpuCreateRenderPipelineCached(
    device: b::WGPUDevice,
    descriptor: *const b::WGPURenderPipelineDescriptor,
    cache: *mut c_void,
) -> b::WGPURenderPipeline {
    unsafe { create_render_pipeline(device, descriptor, cache) }
}

unsafe fn create_render_pipeline(
    device: b::WGPUDevice,
    descriptor: *const b::WGPURenderPipelineDescriptor,
    cache_handle: *mut c_void,
) -> b::WGPURenderPipeline {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let cache = if cache_handle.is_null() {
        None
    } else {
        let Some(cache) = (unsafe { crate::pipeline_cache::for_device(cache_handle, d) }) else {
            return std::ptr::null_mut();
        };
        Some(cache)
    };
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let layout = if desc.layout.is_null() { None } else { unsafe { as_pipeline_layout(desc.layout) } };
    let Some(module) = (unsafe { as_shader_module(desc.vertex.module) }) else {
        return std::ptr::null_mut();
    };
    let vertex_entry = unsafe { conv::str_view(desc.vertex.entryPoint) };
    let vertex_entry_point = if vertex_entry.is_empty() { None } else { Some(vertex_entry.as_str()) };
    let vertex_keys: Vec<String> = if desc.vertex.constantCount > 0 && !desc.vertex.constants.is_null() {
        unsafe { std::slice::from_raw_parts(desc.vertex.constants, desc.vertex.constantCount) }
            .iter()
            .map(|c| unsafe { conv::str_view(c.key) })
            .collect()
    } else {
        Vec::new()
    };
    let vertex_values: Vec<f64> = if desc.vertex.constantCount > 0 && !desc.vertex.constants.is_null() {
        unsafe { std::slice::from_raw_parts(desc.vertex.constants, desc.vertex.constantCount) }
            .iter()
            .map(|c| c.value)
            .collect()
    } else {
        Vec::new()
    };
    let vertex_constants: Vec<(&str, f64)> =
        vertex_keys.iter().zip(vertex_values.iter()).map(|(k, v)| (k.as_str(), *v)).collect();

    struct VBuffer {
        stride: u64,
        step: w::VertexStepMode,
        attrs: Vec<w::VertexAttribute>,
    }
    let mut vbuffers: Vec<VBuffer> = Vec::new();
    if desc.vertex.bufferCount > 0 && !desc.vertex.buffers.is_null() {
        let buffers = unsafe { std::slice::from_raw_parts(desc.vertex.buffers, desc.vertex.bufferCount) };
        for b in buffers {
            let mut attrs = Vec::new();
            if b.attributeCount > 0 && !b.attributes.is_null() {
                let raw_attrs = unsafe { std::slice::from_raw_parts(b.attributes, b.attributeCount) };
                for a in raw_attrs {
                    let Some(format) = conv::vertex_format_from_c(a.format) else {
                        return std::ptr::null_mut();
                    };
                    attrs.push(w::VertexAttribute { format, offset: a.offset, shader_location: a.shaderLocation });
                }
            }
            vbuffers.push(VBuffer { stride: b.arrayStride, step: conv::vertex_step_mode_from_c(b.stepMode), attrs });
        }
    }
    let vertex_buffers: Vec<Option<w::VertexBufferLayout>> = vbuffers
        .iter()
        .map(|b| Some(w::VertexBufferLayout { array_stride: b.stride, step_mode: b.step, attributes: &b.attrs }))
        .collect();

    let fragment_data = if desc.fragment.is_null() {
        None
    } else {
        let f = unsafe { &*desc.fragment };
        let Some(fmodule) = (unsafe { as_shader_module(f.module) }) else {
            return std::ptr::null_mut();
        };
        let fentry = unsafe { conv::str_view(f.entryPoint) };
        let fkeys: Vec<String> = if f.constantCount > 0 && !f.constants.is_null() {
            unsafe { std::slice::from_raw_parts(f.constants, f.constantCount) }
                .iter()
                .map(|c| unsafe { conv::str_view(c.key) })
                .collect()
        } else {
            Vec::new()
        };
        let fvalues: Vec<f64> = if f.constantCount > 0 && !f.constants.is_null() {
            unsafe { std::slice::from_raw_parts(f.constants, f.constantCount) }.iter().map(|c| c.value).collect()
        } else {
            Vec::new()
        };
        let mut targets: Vec<Option<w::ColorTargetState>> = Vec::new();
        if f.targetCount > 0 && !f.targets.is_null() {
            let raw_targets = unsafe { std::slice::from_raw_parts(f.targets, f.targetCount) };
            for t in raw_targets {
                if t.format == 0 {
                    targets.push(None);
                    continue;
                }
                let Some(format) = conv::texture_format_from_c(t.format) else {
                    return std::ptr::null_mut();
                };
                let blend = if t.blend.is_null() { None } else { Some(conv::blend_state_from_c(unsafe { &*t.blend })) };
                targets.push(Some(w::ColorTargetState {
                    format,
                    blend,
                    write_mask: conv::color_write_from_c(t.writeMask),
                }));
            }
        }
        Some((fmodule, fentry, fkeys, fvalues, targets))
    };

    let primitive = conv::primitive_state_from_c(&desc.primitive);
    let multisample = conv::multisample_state_from_c(&desc.multisample);
    let depth_stencil = if desc.depthStencil.is_null() {
        None
    } else {
        Some(conv::depth_stencil_state_from_c(unsafe { &*desc.depthStencil }))
    };

    let pipeline = if let Some((fmodule, fentry, fkeys, fvalues, targets)) = fragment_data.as_ref() {
        let fentry_point = if fentry.is_empty() { None } else { Some(fentry.as_str()) };
        let fconstants: Vec<(&str, f64)> = fkeys.iter().zip(fvalues.iter()).map(|(k, v)| (k.as_str(), *v)).collect();
        d.device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: label.as_deref(),
            layout,
            vertex: w::VertexState {
                module,
                entry_point: vertex_entry_point,
                compilation_options: w::PipelineCompilationOptions {
                    constants: &vertex_constants,
                    zero_initialize_workgroup_memory: true,
                },
                buffers: &vertex_buffers,
            },
            primitive,
            depth_stencil,
            multisample,
            fragment: Some(w::FragmentState {
                module: fmodule,
                entry_point: fentry_point,
                compilation_options: w::PipelineCompilationOptions {
                    constants: &fconstants,
                    zero_initialize_workgroup_memory: true,
                },
                targets,
            }),
            multiview_mask: None,
            cache,
        })
    } else {
        d.device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: label.as_deref(),
            layout,
            vertex: w::VertexState {
                module,
                entry_point: vertex_entry_point,
                compilation_options: w::PipelineCompilationOptions {
                    constants: &vertex_constants,
                    zero_initialize_workgroup_memory: true,
                },
                buffers: &vertex_buffers,
            },
            primitive,
            depth_stencil,
            multisample,
            fragment: None,
            multiview_mask: None,
            cache,
        })
    };
    new_handle::<b::WGPURenderPipelineImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::RenderPipeline(pipeline),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuComputePipelineGetBindGroupLayout(
    pipeline: b::WGPUComputePipeline,
    index: u32,
) -> b::WGPUBindGroupLayout {
    let Some(pipeline) = (unsafe { as_compute_pipeline(pipeline) }) else {
        return std::ptr::null_mut();
    };
    let layout = pipeline.get_bind_group_layout(index);
    new_handle::<b::WGPUBindGroupLayoutImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::BindGroupLayout(layout),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRenderPipelineGetBindGroupLayout(
    pipeline: b::WGPURenderPipeline,
    index: u32,
) -> b::WGPUBindGroupLayout {
    let Some(pipeline) = (unsafe { as_render_pipeline(pipeline) }) else {
        return std::ptr::null_mut();
    };
    let layout = pipeline.get_bind_group_layout(index);
    new_handle::<b::WGPUBindGroupLayoutImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::BindGroupLayout(layout),
    })
}

// ---------------------------------------------------------------------------
// Buffer access
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferGetSize(buffer: b::WGPUBuffer) -> u64 {
    unsafe { as_buffer(buffer) }.map(|b| b.size()).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferGetUsage(buffer: b::WGPUBuffer) -> b::WGPUBufferUsage {
    unsafe { as_buffer(buffer) }.map(|b| conv::buffer_usage_to_c(b.usage())).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferGetMapState(buffer: b::WGPUBuffer) -> b::WGPUBufferMapState {
    let Some(data) = (unsafe { as_buffer_data(buffer) }) else {
        return b::WGPUBufferMapState_Unmapped;
    };
    data.map_state.load(std::sync::atomic::Ordering::Relaxed) as b::WGPUBufferMapState
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferMapAsync(
    buffer: b::WGPUBuffer,
    mode: b::WGPUMapMode,
    offset: usize,
    size: usize,
    callback_info: b::WGPUBufferMapCallbackInfo,
) -> b::WGPUFuture {
    let Some(data) = (unsafe { as_buffer_data(buffer) }) else {
        call_map_callback(callback_info, b::WGPUMapAsyncStatus_Error, "invalid buffer");
        return b::WGPUFuture { id: 0 };
    };
    let state = std::sync::Arc::clone(&data.map_state);
    if state.load(std::sync::atomic::Ordering::Relaxed) != b::WGPUBufferMapState_Unmapped as u8 {
        call_map_callback(callback_info, b::WGPUMapAsyncStatus_Error, "buffer is already mapped or pending");
        return b::WGPUFuture { id: 0 };
    }
    let write = mode & b::WGPUMapMode_Write != 0;
    let read = mode & b::WGPUMapMode_Read != 0;
    let usage = data.buffer.usage();
    if (write && !usage.contains(w::BufferUsages::MAP_WRITE))
        || (!write && !read)
        || (!write && !usage.contains(w::BufferUsages::MAP_READ))
    {
        call_map_callback(callback_info, b::WGPUMapAsyncStatus_Error, "buffer mapping usage does not match mode");
        return b::WGPUFuture { id: 0 };
    }
    let size = if size == usize::MAX { data.buffer.size().saturating_sub(offset as u64) } else { size as u64 };
    let end = (offset as u64).saturating_add(size);
    if !offset.is_multiple_of(4) || size == 0 || size % 4 != 0 || end < offset as u64 || end > data.buffer.size() {
        call_map_callback(callback_info, b::WGPUMapAsyncStatus_Error, "buffer mapping range is invalid");
        return b::WGPUFuture { id: 0 };
    }
    let callback = callback_info.callback;
    let u1 = callback_info.userdata1 as usize;
    let u2 = callback_info.userdata2 as usize;
    state.store(b::WGPUBufferMapState_Pending as u8, std::sync::atomic::Ordering::Relaxed);
    data.buffer.map_async(conv::map_mode_from_c(mode), (offset as u64)..end, move |result| {
        let (status, message) = match &result {
            Ok(()) => {
                state.store(b::WGPUBufferMapState_Mapped as u8, std::sync::atomic::Ordering::Relaxed);
                (b::WGPUMapAsyncStatus_Success, String::new())
            }
            Err(error) => {
                state.store(b::WGPUBufferMapState_Unmapped as u8, std::sync::atomic::Ordering::Relaxed);
                (b::WGPUMapAsyncStatus_Error, error.to_string())
            }
        };
        if let Some(callback) = callback {
            let view = conv::c_view(&message);
            unsafe {
                callback(status, view, u1 as *mut c_void, u2 as *mut c_void);
            }
        }
    });
    b::WGPUFuture { id: 0 }
}

unsafe fn call_map_callback(info: b::WGPUBufferMapCallbackInfo, status: b::WGPUMapAsyncStatus, message: &str) {
    if let Some(callback) = info.callback {
        let view = conv::c_view(message);
        unsafe { callback(status, view, info.userdata1, info.userdata2) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferGetConstMappedRange(
    buffer: b::WGPUBuffer,
    offset: usize,
    size: usize,
) -> *const c_void {
    let Some(data) = (unsafe { as_buffer_data(buffer) }) else {
        return std::ptr::null();
    };
    let size = if size == usize::MAX { data.buffer.size().saturating_sub(offset as u64) } else { size as u64 };
    let end = (offset as u64).saturating_add(size);
    let mut view = lock(&data.view);
    let _ = view.take();
    match data.buffer.get_mapped_range((offset as u64)..end) {
        Ok(created) => {
            let ptr = created.as_ptr();
            *view = Some(crate::objects::MappedView::Read(created));
            ptr as *const c_void
        }
        Err(_) => std::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferGetMappedRange(buffer: b::WGPUBuffer, offset: usize, size: usize) -> *mut c_void {
    let Some(data) = (unsafe { as_buffer_data(buffer) }) else {
        return std::ptr::null_mut();
    };
    let size = if size == usize::MAX { data.buffer.size().saturating_sub(offset as u64) } else { size as u64 };
    let end = (offset as u64).saturating_add(size);
    let mut view = lock(&data.view);
    let _ = view.take();
    match data.buffer.get_mapped_range_mut((offset as u64)..end) {
        Ok(mut created) => {
            let mut slice = created.slice(..);
            let ptr = slice.as_raw_element_ptr().as_ptr() as *mut c_void;
            *view = Some(crate::objects::MappedView::Write(created));
            ptr
        }
        Err(_) => std::ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferUnmap(buffer: b::WGPUBuffer) {
    let Some(data) = (unsafe { as_buffer_data(buffer) }) else {
        return;
    };
    let _ = lock(&data.view).take();
    data.map_state.store(b::WGPUBufferMapState_Unmapped as u8, std::sync::atomic::Ordering::Relaxed);
    data.buffer.unmap();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferDestroy(buffer: b::WGPUBuffer) {
    let Some(data) = (unsafe { as_buffer_data(buffer) }) else {
        return;
    };
    let _ = lock(&data.view).take();
    data.map_state.store(b::WGPUBufferMapState_Unmapped as u8, std::sync::atomic::Ordering::Relaxed);
    data.buffer.destroy();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferReadMappedRange(
    buffer: b::WGPUBuffer,
    offset: usize,
    data: *mut c_void,
    size: usize,
) -> b::WGPUStatus {
    let Some(buffer_data) = (unsafe { as_buffer_data(buffer) }) else {
        return b::WGPUStatus_Error;
    };
    let mut view = lock(&buffer_data.view);
    let Some(view) = view.as_mut() else {
        return b::WGPUStatus_Error;
    };
    let base = view.pointer() as usize;
    let start = base.wrapping_add(offset);
    let total = buffer_data.buffer.size() as usize;
    if offset.saturating_add(size) > total || view.len() < offset.saturating_add(size) {
        return b::WGPUStatus_Error;
    }
    if !data.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(start as *const u8, data as *mut u8, size) };
    }
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferWriteMappedRange(
    buffer: b::WGPUBuffer,
    offset: usize,
    data: *const c_void,
    size: usize,
) -> b::WGPUStatus {
    let Some(buffer_data) = (unsafe { as_buffer_data(buffer) }) else {
        return b::WGPUStatus_Error;
    };
    let mut view = lock(&buffer_data.view);
    let Some(view) = view.as_mut() else {
        return b::WGPUStatus_Error;
    };
    if offset.saturating_add(size) > view.len() {
        return b::WGPUStatus_Error;
    }
    if !data.is_null() {
        let base = view.pointer() as usize;
        let start = base.wrapping_add(offset) as *mut u8;
        unsafe { std::ptr::copy_nonoverlapping(data as *const u8, start, size) };
    }
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBufferSetLabel(buffer: b::WGPUBuffer, label: b::WGPUStringView) {
    unsafe { set_label(buffer, label) };
}

// ---------------------------------------------------------------------------
// Texture getters
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetWidth(texture: b::WGPUTexture) -> u32 {
    unsafe { as_texture(texture) }.map(|t| t.width()).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetHeight(texture: b::WGPUTexture) -> u32 {
    unsafe { as_texture(texture) }.map(|t| t.height()).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetDepthOrArrayLayers(texture: b::WGPUTexture) -> u32 {
    unsafe { as_texture(texture) }.map(|t| t.depth_or_array_layers()).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetMipLevelCount(texture: b::WGPUTexture) -> u32 {
    unsafe { as_texture(texture) }.map(|t| t.mip_level_count()).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetSampleCount(texture: b::WGPUTexture) -> u32 {
    unsafe { as_texture(texture) }.map(|t| t.sample_count()).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetFormat(texture: b::WGPUTexture) -> b::WGPUTextureFormat {
    unsafe { as_texture(texture) }.map(|t| conv::texture_format_to_c(t.format())).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetUsage(texture: b::WGPUTexture) -> b::WGPUTextureUsage {
    unsafe { as_texture(texture) }.map(|t| conv::texture_usage_to_c(t.usage())).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetDimension(texture: b::WGPUTexture) -> b::WGPUTextureDimension {
    match unsafe { as_texture(texture) }.map(|t| t.dimension()) {
        Some(w::TextureDimension::D1) => b::WGPUTextureDimension_1D,
        Some(w::TextureDimension::D3) => b::WGPUTextureDimension_3D,
        _ => b::WGPUTextureDimension_2D,
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureDestroy(texture: b::WGPUTexture) {
    if let Some(t) = unsafe { as_texture(texture) } {
        t.destroy();
    }
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTextureGetTextureBindingViewDimension(
    texture: b::WGPUTexture,
) -> b::WGPUTextureViewDimension {
    let Some(data) = (unsafe { as_texture_data(texture) }) else {
        return b::WGPUTextureViewDimension_Undefined;
    };
    if let Some(dimension) = data.binding_view_dimension {
        return conv::texture_view_dimension_to_c(dimension);
    }
    let t = &data.texture;
    if let Some(dimension) = t.texture_binding_view_dimension() {
        return conv::texture_view_dimension_to_c(dimension);
    }
    let extent = t.size();
    match t.dimension() {
        w::TextureDimension::D1 => b::WGPUTextureViewDimension_1D,
        w::TextureDimension::D3 => b::WGPUTextureViewDimension_3D,
        w::TextureDimension::D2 => {
            if extent.depth_or_array_layers > 1 {
                b::WGPUTextureViewDimension_2DArray
            } else {
                b::WGPUTextureViewDimension_2D
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQuerySetGetCount(query_set: b::WGPUQuerySet) -> u32 {
    unsafe { as_query_set(query_set) }.map(|q| q.count).unwrap_or(0)
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuQuerySetGetType(query_set: b::WGPUQuerySet) -> b::WGPUQueryType {
    match unsafe { as_query_set(query_set) }.map(|q| q.query_type) {
        Some(w::QueryType::Timestamp) => b::WGPUQueryType_Timestamp,
        _ => b::WGPUQueryType_Occlusion,
    }
}
