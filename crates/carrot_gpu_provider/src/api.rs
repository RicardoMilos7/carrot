//! C ABI exports for the wgpu-native compatible provider.

#![allow(clippy::missing_safety_doc)]

use std::ffi::c_void;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};

use wgpu as w;

use crate::bindings as b;
use crate::conv;
use crate::helpers::*;
use crate::objects::*;

// ---------------------------------------------------------------------------
// Global / instance
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn wgpuGetVersion() -> u32 {
    0x1d00_0101
}

#[unsafe(no_mangle)]
pub extern "C" fn wgpuCreateInstance(descriptor: *const b::WGPUInstanceDescriptor) -> b::WGPUInstance {
    let mut backends = w::Backends::VULKAN | w::Backends::METAL | w::Backends::DX12 | w::Backends::GL;
    let mut flags = w::InstanceFlags::empty();
    if !descriptor.is_null() {
        let d = unsafe { &*descriptor };
        let mut chain = d.nextInChain;
        while !chain.is_null() {
            let ch = unsafe { &*chain };
            if ch.sType as u32 == b::WGPUSType_InstanceExtras as u32 {
                let extras = chain as *const b::WGPUInstanceExtras;
                let extras = unsafe { &*extras };
                backends = conv::backend_mask_from_c(extras.backends);
            }
            chain = ch.next;
        }
    }
    // wgpu validation is always active; backend validation layers are opt-in
    // through the environment, so keep the provider's defaults.
    flags |= w::InstanceFlags::from_build_config();
    let instance = w::Instance::new(w::InstanceDescriptor {
        backends,
        flags,
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
        display: None,
    });
    new_handle::<b::WGPUInstanceImpl>(Object { inner: Inner::Instance(InstanceData { instance, backends }) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceEnumerateAdapters(
    instance: b::WGPUInstance,
    options: *const b::WGPUInstanceEnumerateAdapterOptions,
    adapters: *mut b::WGPUAdapter,
) -> usize {
    let Some(data) = (unsafe { as_instance(instance) }) else {
        return 0;
    };
    let mask = if options.is_null() {
        data.backends
    } else {
        let opts = unsafe { &*options };
        conv::backend_mask_from_c(opts.backends)
    };
    let list = pollster::block_on(data.instance.enumerate_adapters(mask));
    let count = list.len();
    if !adapters.is_null() {
        for (i, adapter) in list.into_iter().enumerate() {
            let handle = new_handle::<b::WGPUAdapterImpl>(Object { inner: Inner::Adapter(adapter) });
            unsafe { *adapters.add(i) = handle };
        }
    }
    count
}

fn choose_adapter(list: Vec<w::Adapter>, power: w::PowerPreference, fallback: bool) -> Option<w::Adapter> {
    let mut scored: Vec<(u32, w::Adapter)> = list
        .into_iter()
        .map(|adapter| {
            let info = adapter.get_info();
            let score = match info.device_type {
                w::DeviceType::DiscreteGpu => match power {
                    w::PowerPreference::LowPower => 20,
                    _ => 100,
                },
                w::DeviceType::IntegratedGpu => match power {
                    w::PowerPreference::HighPerformance => 30,
                    _ => 80,
                },
                w::DeviceType::VirtualGpu => 50,
                w::DeviceType::Cpu => 10,
                w::DeviceType::Other => 25,
            };
            (score, adapter)
        })
        .collect();
    if fallback {
        scored.retain(|(_, a)| a.get_info().device_type == w::DeviceType::Cpu);
    } else {
        let hardware = scored.iter().any(|(_, a)| a.get_info().device_type != w::DeviceType::Cpu);
        if hardware {
            scored.retain(|(_, a)| a.get_info().device_type != w::DeviceType::Cpu);
        }
    }
    scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    scored.into_iter().next().map(|(_, a)| a)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceRequestAdapter(
    instance: b::WGPUInstance,
    options: *const b::WGPURequestAdapterOptions,
    callback_info: b::WGPURequestAdapterCallbackInfo,
) -> b::WGPUFuture {
    let Some(data) = (unsafe { as_instance(instance) }) else {
        call_adapter_callback(callback_info, b::WGPURequestAdapterStatus_Error, None, "invalid instance");
        return b::WGPUFuture { id: 0 };
    };
    let (power, fallback, backend_mask) = if options.is_null() {
        (w::PowerPreference::None, false, data.backends)
    } else {
        let o = unsafe { &*options };
        let backend = conv::backend_from_c(o.backendType);
        (
            conv::power_preference_from_c(o.powerPreference),
            o.forceFallbackAdapter != 0,
            backend.map(w::Backends::from).unwrap_or(data.backends),
        )
    };
    let mask = backend_mask & data.backends;
    let list = pollster::block_on(data.instance.enumerate_adapters(mask));
    if let Some(adapter) = choose_adapter(list, power, fallback) {
        let handle = new_handle::<b::WGPUAdapterImpl>(Object { inner: Inner::Adapter(adapter) });
        call_adapter_callback(callback_info, b::WGPURequestAdapterStatus_Success, Some(handle), "");
    } else {
        call_adapter_callback(
            callback_info,
            b::WGPURequestAdapterStatus_Unavailable,
            None,
            "no adapter for the requested backend",
        );
    }
    b::WGPUFuture { id: 0 }
}

unsafe fn call_adapter_callback(
    info: b::WGPURequestAdapterCallbackInfo,
    status: b::WGPURequestAdapterStatus,
    adapter: Option<b::WGPUAdapter>,
    message: &str,
) {
    let Some(callback) = info.callback else {
        if let Some(handle) = adapter {
            unsafe { release(handle) };
        }
        return;
    };
    let view = conv::c_view(message);
    unsafe {
        callback(status, adapter.unwrap_or(std::ptr::null_mut()), view, info.userdata1, info.userdata2);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceCreateSurface(
    instance: b::WGPUInstance,
    descriptor: *const b::WGPUSurfaceDescriptor,
) -> b::WGPUSurface {
    let Some(data) = (unsafe { as_instance(instance) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let mut chain = desc.nextInChain;
    let target = loop {
        if chain.is_null() {
            return std::ptr::null_mut();
        }
        let ch = unsafe { &*chain };
        let s_type = ch.sType as u32;
        let target = if s_type == b::WGPUSType_SurfaceSourceWindowsHWND as u32 {
            let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceWindowsHWND) };
            if src.hwnd.is_null() {
                return std::ptr::null_mut();
            }
            let mut w =
                raw_window_handle::Win32WindowHandle::new(std::num::NonZeroIsize::new(src.hwnd as isize).unwrap());
            w.hinstance = std::num::NonZeroIsize::new(src.hinstance as isize);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: None,
                raw_window_handle: raw_window_handle::RawWindowHandle::Win32(w),
            })
        } else if s_type == b::WGPUSType_SurfaceSourceMetalLayer as u32 {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            {
                let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceMetalLayer) };
                if src.layer.is_null() {
                    return std::ptr::null_mut();
                }
                Some(w::SurfaceTargetUnsafe::CoreAnimationLayer(src.layer))
            }
            #[cfg(not(any(target_os = "macos", target_os = "ios")))]
            {
                None
            }
        } else if s_type == b::WGPUSType_SurfaceSourceXlibWindow as u32 {
            let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceXlibWindow) };
            let window = raw_window_handle::XlibWindowHandle::new(src.window as std::ffi::c_ulong);
            let display = raw_window_handle::XlibDisplayHandle::new(std::ptr::NonNull::new(src.display), 0);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_window_handle::RawDisplayHandle::Xlib(display)),
                raw_window_handle: raw_window_handle::RawWindowHandle::Xlib(window),
            })
        } else if s_type == b::WGPUSType_SurfaceSourceXCBWindow as u32 {
            let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceXCBWindow) };
            let Some(window) = NonZeroU32::new(src.window) else {
                return std::ptr::null_mut();
            };
            let window = raw_window_handle::XcbWindowHandle::new(window);
            let display = raw_window_handle::XcbDisplayHandle::new(std::ptr::NonNull::new(src.connection), 0);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_window_handle::RawDisplayHandle::Xcb(display)),
                raw_window_handle: raw_window_handle::RawWindowHandle::Xcb(window),
            })
        } else if s_type == b::WGPUSType_SurfaceSourceWaylandSurface as u32 {
            let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceWaylandSurface) };
            let Some(display_ptr) = std::ptr::NonNull::new(src.display) else {
                return std::ptr::null_mut();
            };
            let Some(surface_ptr) = std::ptr::NonNull::new(src.surface) else {
                return std::ptr::null_mut();
            };
            let window = raw_window_handle::WaylandWindowHandle::new(surface_ptr);
            let display = raw_window_handle::WaylandDisplayHandle::new(display_ptr);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_window_handle::RawDisplayHandle::Wayland(display)),
                raw_window_handle: raw_window_handle::RawWindowHandle::Wayland(window),
            })
        } else if s_type == b::WGPUSType_SurfaceSourceAndroidNativeWindow as u32 {
            let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceAndroidNativeWindow) };
            let Some(window_ptr) = std::ptr::NonNull::new(src.window) else {
                return std::ptr::null_mut();
            };
            let window = raw_window_handle::AndroidNdkWindowHandle::new(window_ptr);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: None,
                raw_window_handle: raw_window_handle::RawWindowHandle::AndroidNdk(window),
            })
        } else {
            None
        };
        if let Some(target) = target {
            break target;
        }
        chain = ch.next;
    };
    let surface: Result<w::Surface<'static>, _> = unsafe { data.instance.create_surface_unsafe(target) };
    match surface {
        Ok(surface) => new_handle::<b::WGPUSurfaceImpl>(Object {
            inner: Inner::Surface(SurfaceData { surface, frame: Mutex::new(None), queue: Mutex::new(None) }),
        }),
        Err(_) => std::ptr::null_mut(),
    }
}

// ---------------------------------------------------------------------------
// Adapter
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuAdapterGetInfo(adapter: b::WGPUAdapter, info: *mut b::WGPUAdapterInfo) -> b::WGPUStatus {
    if info.is_null() {
        return b::WGPUStatus_Error;
    }
    let Some(adapter) = (unsafe { as_adapter(adapter) }) else {
        return b::WGPUStatus_Error;
    };
    let ai = adapter.get_info();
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
pub unsafe extern "C" fn wgpuAdapterInfoFreeMembers(mut info: b::WGPUAdapterInfo) {
    unsafe {
        free_string(&mut info.vendor);
        free_string(&mut info.architecture);
        free_string(&mut info.device);
        free_string(&mut info.description);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuAdapterGetLimits(adapter: b::WGPUAdapter, limits: *mut b::WGPULimits) -> b::WGPUStatus {
    let Some(adapter) = (unsafe { as_adapter(adapter) }) else {
        return b::WGPUStatus_Error;
    };
    let l = adapter.limits();
    unsafe { limits_to_c(&l, limits) };
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuAdapterHasFeature(adapter: b::WGPUAdapter, feature: b::WGPUFeatureName) -> b::WGPUBool {
    let Some(adapter) = (unsafe { as_adapter(adapter) }) else {
        return 0;
    };
    let Some(feature) = conv::feature_from_c(feature) else {
        return 0;
    };
    adapter.features().contains(feature) as b::WGPUBool
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuAdapterGetFeatures(adapter: b::WGPUAdapter, features: *mut b::WGPUSupportedFeatures) {
    if features.is_null() {
        return;
    }
    let Some(adapter) = (unsafe { as_adapter(adapter) }) else {
        unsafe {
            (*features).featureCount = 0;
            (*features).features = std::ptr::null();
        }
        return;
    };
    let supported = adapter.features();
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
pub unsafe extern "C" fn wgpuSupportedFeaturesFreeMembers(features: b::WGPUSupportedFeatures) {
    unsafe {
        if !features.features.is_null() {
            free_ptr(features.features as *mut c_void);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuAdapterRequestDevice(
    adapter: b::WGPUAdapter,
    descriptor: *const b::WGPUDeviceDescriptor,
    callback_info: b::WGPURequestDeviceCallbackInfo,
) -> b::WGPUFuture {
    let Some(adapter) = (unsafe { as_adapter(adapter) }) else {
        call_device_callback(callback_info, b::WGPURequestDeviceStatus_Error, None, "invalid adapter");
        return b::WGPUFuture { id: 0 };
    };
    if descriptor.is_null() {
        call_device_callback(callback_info, b::WGPURequestDeviceStatus_Error, None, "missing device descriptor");
        return b::WGPUFuture { id: 0 };
    }
    let d = unsafe { &*descriptor };
    let mut required_features = w::Features::empty();
    if d.requiredFeatureCount > 0 && !d.requiredFeatures.is_null() {
        let names = unsafe { std::slice::from_raw_parts(d.requiredFeatures, d.requiredFeatureCount) };
        for name in names {
            let Some(feature) = conv::feature_from_c(*name) else {
                call_device_callback(
                    callback_info,
                    b::WGPURequestDeviceStatus_Error,
                    None,
                    "requested feature is not supported",
                );
                return b::WGPUFuture { id: 0 };
            };
            required_features |= feature;
        }
    }
    let supported = adapter.features();
    if !supported.contains(required_features) {
        call_device_callback(
            callback_info,
            b::WGPURequestDeviceStatus_Error,
            None,
            "requested feature not available on this adapter",
        );
        return b::WGPUFuture { id: 0 };
    }
    let adapter_limits = adapter.limits();
    let required_limits = unsafe { limits_from_c(&adapter_limits, d.requiredLimits) };
    if !required_limits.check_limits(&adapter_limits) {
        call_device_callback(
            callback_info,
            b::WGPURequestDeviceStatus_Error,
            None,
            "requested limits exceed adapter limits",
        );
        return b::WGPUFuture { id: 0 };
    }
    let label = unsafe { conv::opt_str_view(d.label) };
    let default_queue_label = unsafe { conv::opt_str_view(d.defaultQueue.label) };
    let mut memory_hints = w::MemoryHints::Performance;
    let mut chain = d.nextInChain;
    while !chain.is_null() {
        let ch = unsafe { &*chain };
        if ch.sType as u32 == b::WGPUSType_DeviceMemoryHints as u32 {
            let hints = unsafe { &*(chain as *const b::WGPUDeviceMemoryHints) };
            memory_hints = match hints.mode as u32 {
                x if x == b::WGPUMemoryHintMode_Performance as u32 => w::MemoryHints::Performance,
                x if x == b::WGPUMemoryHintMode_MemoryUsage as u32 => w::MemoryHints::MemoryUsage,
                x if x == b::WGPUMemoryHintMode_Manual as u32 => {
                    let start = hints.suballocatedBlockSizeStart;
                    let end = hints.suballocatedBlockSizeEnd;
                    if start == 0 || end < start {
                        call_device_callback(
                            callback_info,
                            b::WGPURequestDeviceStatus_Error,
                            None,
                            "invalid memory hints block size range",
                        );
                        return b::WGPUFuture { id: 0 };
                    }
                    w::MemoryHints::Manual { suballocated_device_memory_block_size: start..end }
                }
                _ => {
                    call_device_callback(
                        callback_info,
                        b::WGPURequestDeviceStatus_Error,
                        None,
                        "unknown memory hints mode",
                    );
                    return b::WGPUFuture { id: 0 };
                }
            };
        }
        chain = ch.next;
    }
    let experimental_features = if required_features.intersects(w::Features::EXPERIMENTAL_RAY_QUERY) {
        // The caller explicitly requested the opt-in ray-query feature; the
        // C ABI exposes it only through WGPUNativeFeature_RayQuery.
        unsafe { w::ExperimentalFeatures::enabled() }
    } else {
        w::ExperimentalFeatures::disabled()
    };
    let desc = w::DeviceDescriptor {
        label: label.as_deref(),
        required_features,
        required_limits,
        default_queue: w::QueueDescriptor { label: default_queue_label.as_deref() },
        experimental_features,
        memory_hints,
        trace: w::Trace::Off,
    };
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pollster::block_on(adapter.request_device(&desc))));
    match result {
        Ok(Ok((device, queue))) => {
            let callbacks = DeviceCallbacks {
                lost_callback: d.deviceLostCallbackInfo.callback,
                lost_userdata1: d.deviceLostCallbackInfo.userdata1 as usize,
                lost_userdata2: d.deviceLostCallbackInfo.userdata2 as usize,
                error_callback: d.uncapturedErrorCallbackInfo.callback,
                error_userdata1: d.uncapturedErrorCallbackInfo.userdata1 as usize,
                error_userdata2: d.uncapturedErrorCallbackInfo.userdata2 as usize,
            };
            let handle_slot = Arc::new(AtomicPtr::<b::WGPUDeviceImpl>::new(std::ptr::null_mut()));
            install_device_callbacks(&device, callbacks, Arc::clone(&handle_slot));
            let data = DeviceData { device, queue, handle: AtomicPtr::new(std::ptr::null_mut()), callbacks };
            let raw = new_handle::<b::WGPUDeviceImpl>(Object { inner: Inner::Device(data) });
            handle_slot.store(raw, Ordering::Relaxed);
            if let Some(d) = unsafe { as_device(raw) } {
                set_device_handle(d, raw);
            }
            call_device_callback(callback_info, b::WGPURequestDeviceStatus_Success, Some(raw), "");
        }
        Ok(Err(error)) => {
            call_device_callback(callback_info, b::WGPURequestDeviceStatus_Error, None, &error.to_string());
        }
        Err(_) => {
            call_device_callback(callback_info, b::WGPURequestDeviceStatus_Error, None, "device request failed");
        }
    }
    b::WGPUFuture { id: 0 }
}

unsafe fn call_device_callback(
    info: b::WGPURequestDeviceCallbackInfo,
    status: b::WGPURequestDeviceStatus,
    device: Option<b::WGPUDevice>,
    message: &str,
) {
    let Some(callback) = info.callback else {
        if let Some(handle) = device {
            unsafe { release(handle) };
        }
        return;
    };
    let view = conv::c_view(message);
    unsafe {
        callback(status, device.unwrap_or(std::ptr::null_mut()), view, info.userdata1, info.userdata2);
    }
}

fn install_device_callbacks(
    device: &w::Device,
    callbacks: DeviceCallbacks,
    handle_slot: Arc<AtomicPtr<b::WGPUDeviceImpl>>,
) {
    if callbacks.error_callback.is_some() {
        let slot = Arc::clone(&handle_slot);
        device.on_uncaptured_error(Arc::new(move |error: w::Error| {
            let ptr = slot.load(Ordering::Relaxed);
            unsafe { call_uncaptured(callbacks, ptr, error) };
        }));
    }
    if callbacks.lost_callback.is_some() {
        let slot = Arc::clone(&handle_slot);
        device.set_device_lost_callback(move |reason, message| {
            let ptr = slot.load(Ordering::Relaxed);
            unsafe { call_lost(callbacks, ptr, reason, message) };
        });
    }
}
