//! C ABI exports for the wgpu-native compatible provider.

#![allow(clippy::missing_safety_doc)]

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_void};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex};

use wgpu as w;

use crate::api_device::*;
use crate::api_encoder::*;
use crate::api_lifecycle::*;
use crate::api_queue_surface::*;
use crate::api_ray_tracing::*;
use crate::bindings as b;
use crate::conv;
use crate::helpers::*;
use crate::objects::*;
use crate::stubs::*;

// ---------------------------------------------------------------------------
// Global / instance
// ---------------------------------------------------------------------------

thread_local! {
    /// Message of the last extension call that returned a null handle.
    static LAST_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) };
}

fn set_last_error(message: impl AsRef<str>) {
    let cleaned: Vec<u8> = message.as_ref().bytes().map(|b| if b == 0 { b' ' } else { b }).collect();
    let text = CString::new(cleaned).unwrap_or_default();
    LAST_ERROR.with(|slot| *slot.borrow_mut() = Some(text));
}

#[unsafe(no_mangle)]
pub extern "C" fn wgpuInstanceGetLastError() -> *const c_char {
    LAST_ERROR.with(|slot| slot.borrow().as_ref().map_or(std::ptr::null(), |message| message.as_ptr()))
}

#[unsafe(no_mangle)]
pub extern "C" fn wgpuGetVersion() -> u32 {
    0x1d00_0101
}

fn native_instance(backends: w::Backends, flags: w::InstanceFlags, backend_options: w::BackendOptions) -> w::Instance {
    w::Instance::new(w::InstanceDescriptor {
        backends,
        flags,
        memory_budget_thresholds: Default::default(),
        backend_options,
        display: None,
    })
}

#[cfg(target_os = "windows")]
fn windows_instance(
    backends: w::Backends,
    flags: w::InstanceFlags,
    mut options: w::BackendOptions,
    requested: Option<b::WGPUDx12Compiler>,
    requested_path: &str,
) -> w::Instance {
    let explicit_fxc = requested.is_some_and(|x| x == b::WGPUDx12Compiler_Fxc);
    let explicit_dxc = requested.is_some_and(|x| x == b::WGPUDx12Compiler_Dxc);
    let verbose = std::env::var_os("CARROT_GPU_LOG_DXC").is_some();
    if !backends.contains(w::Backends::DX12) || explicit_fxc {
        options.dx12.shader_compiler = w::Dx12Compiler::Fxc;
        if verbose && explicit_fxc {
            eprintln!("carrot gpu: DX12 using explicitly requested FXC");
        }
        return native_instance(backends, flags, options);
    }
    let discovery = crate::dxc::process_candidates(explicit_dxc.then_some(requested_path));
    if verbose {
        for reason in &discovery.rejected {
            eprintln!("carrot gpu: skipped DXC {reason}");
        }
    }
    // Merely finding files or checking PE headers is not compiler
    // initialization. A validated pair can still fail to load or expose
    // an older COM API. Try the next candidate instead of losing DX12.
    for candidate in discovery.candidates {
        let Ok(_loaded) = crate::dxc::windows_loader::probe(&candidate).inspect_err(|error| {
            if verbose {
                eprintln!("carrot gpu: skipped DXC {}: {error}", candidate.compiler.display());
            }
        }) else {
            continue;
        };
        let Some(path) = candidate.compiler.to_str() else {
            if verbose {
                eprintln!("carrot gpu: skipped DXC non-Unicode path");
            }
            continue;
        };
        options.dx12.shader_compiler = w::Dx12Compiler::DynamicDxc { dxc_path: path.to_owned() };
        let instance = native_instance(backends, flags, options.clone());
        // This is a read of wgpu's backend presence, not a transfer or
        // destruction of the native instance. DynamicDxc doesn't itself
        // silently fall back in wgpu 31; a live DX12 instance proves its
        // chosen compiler initialized successfully.
        if unsafe { instance.as_hal::<w::hal::api::Dx12>() }.is_some() {
            if verbose {
                eprintln!("carrot gpu: DX12 using DXC {} ({})", path, candidate.origin);
            }
            return instance;
        }
        if verbose {
            eprintln!("carrot gpu: DXC {} did not initialize DX12; trying the next pair", path);
        }
    }
    options.dx12.shader_compiler = w::Dx12Compiler::Fxc;
    let instance = native_instance(backends, flags, options);
    if verbose || explicit_dxc {
        if unsafe { instance.as_hal::<w::hal::api::Dx12>() }.is_some() {
            eprintln!("carrot gpu: DX12 using FXC; no matching DXC pair initialized successfully");
        } else {
            eprintln!("carrot gpu: DX12 unavailable after DXC and FXC initialization attempts");
        }
    }
    instance
}

fn enumerate_adapters(instance: &w::Instance, mask: w::Backends) -> Vec<w::Adapter> {
    // The iOS Simulator instance uses STRICT_WEBGPU_COMPLIANCE to skip the
    // Metal ICB probe, but wgpu-core's strict adapter filter rejects Metal
    // adapters that do not advertise CORE_FEATURES_AND_LIMITS (including the
    // simulator). Enumerate the already-strict HAL adapters directly and wrap
    // them, preserving the probe opt-out without dropping Metal.
    #[cfg(all(target_os = "ios", target_abi = "sim"))]
    {
        use w::hal::Instance as _;

        if mask.contains(w::Backends::METAL)
            && let Some(hal) = unsafe { instance.as_hal::<w::hal::api::Metal>() }
        {
            return unsafe { hal.enumerate_adapters(None) }
                .into_iter()
                .map(|adapter| unsafe { instance.create_adapter_from_hal(adapter) })
                .collect();
        }
        Vec::new()
    }
    #[cfg(not(all(target_os = "ios", target_abi = "sim")))]
    {
        pollster::block_on(instance.enumerate_adapters(mask))
    }
}

fn dxc_max_shader_model(value: b::WGPUDxcMaxShaderModel) -> w::DxcShaderModel {
    use w::DxcShaderModel as S;
    match value as u32 {
        0 => S::V6_0,
        1 => S::V6_1,
        2 => S::V6_2,
        3 => S::V6_3,
        4 => S::V6_4,
        5 => S::V6_5,
        6 => S::V6_6,
        7 => S::V6_7,
        _ => S::V6_9,
    }
}

// wgpu 31's Metal ICB probe calls newIndirectCommandBuffer on the iOS Simulator, where MTLSimDevice
// aborts instead of returning nil. Making that optional probe return nil keeps the simulator's only
// adapter visible; strict WebGPU compliance would hide it as well. The upstream fix adds a
// target_abi = "sim" guard in wgpu-hal 31.0.1;
// see https://github.com/gfx-rs/wgpu/pull/11209.
#[cfg(all(target_os = "ios", target_abi = "sim"))]
fn install_simulator_icb_guard() {
    type ObjcId = *mut c_void;
    type Sel = *const c_void;
    type Imp = *const c_void;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> ObjcId;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn class_getInstanceMethod(class: ObjcId, selector: Sel) -> *mut c_void;
        fn method_setImplementation(method: *mut c_void, implementation: Imp) -> Imp;
    }

    extern "C" fn unsupported_icb(
        _this: ObjcId,
        _selector: Sel,
        _descriptor: ObjcId,
        _max_count: usize,
        _options: usize,
    ) -> ObjcId {
        std::ptr::null_mut()
    }

    let class_name = c"MTLSimDevice";
    let selector_name = c"newIndirectCommandBufferWithDescriptor:maxCommandCount:options:";
    unsafe {
        let class = objc_getClass(class_name.as_ptr());
        if class.is_null() {
            return;
        }
        let selector = sel_registerName(selector_name.as_ptr());
        let method = class_getInstanceMethod(class, selector);
        if !method.is_null() {
            method_setImplementation(method, unsupported_icb as Imp);
        }
    }
}

#[cfg(not(all(target_os = "ios", target_abi = "sim")))]
fn install_simulator_icb_guard() {}

#[unsafe(no_mangle)]
pub extern "C" fn wgpuCreateInstance(descriptor: *const b::WGPUInstanceDescriptor) -> b::WGPUInstance {
    let mut backends = w::Backends::VULKAN | w::Backends::METAL | w::Backends::DX12 | w::Backends::GL;
    let mut flags = w::InstanceFlags::empty();
    let mut requested_compiler: Option<b::WGPUDx12Compiler> = None;
    let mut requested_dxc_path = String::new();
    let mut requested_max_model: Option<b::WGPUDxcMaxShaderModel> = None;
    if !descriptor.is_null() {
        let d = unsafe { &*descriptor };
        let mut chain = d.nextInChain;
        while !chain.is_null() {
            let ch = unsafe { &*chain };
            if ch.sType as u32 == b::WGPUSType_InstanceExtras as u32 {
                let extras = chain as *const b::WGPUInstanceExtras;
                let extras = unsafe { &*extras };
                backends = conv::backend_mask_from_c(extras.backends);
                requested_compiler = Some(extras.dx12ShaderCompiler);
                requested_dxc_path = unsafe { conv::str_view(extras.dxcPath) };
                if extras.dxcMaxShaderModel != 0 {
                    requested_max_model = Some(extras.dxcMaxShaderModel);
                }
            }
            chain = ch.next;
        }
    }
    // wgpu validation is always active; backend validation layers are opt-in
    // through the environment, so keep the provider's defaults.
    flags |= w::InstanceFlags::from_build_config();
    install_simulator_icb_guard();
    let mut backend_options = w::BackendOptions::default();
    if let Some(model) = requested_max_model {
        backend_options.dx12.force_shader_model =
            unsafe { w::ForceShaderModelToken::with_shader_model(dxc_max_shader_model(model)) };
    }
    #[cfg(target_os = "windows")]
    let instance = windows_instance(backends, flags, backend_options, requested_compiler, &requested_dxc_path);
    #[cfg(not(target_os = "windows"))]
    let instance = {
        // DX12 cannot be selected here, but the descriptor remains portable.
        let _ = (requested_compiler, requested_dxc_path);
        native_instance(backends, flags, backend_options)
    };
    new_handle::<b::WGPUInstanceImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::Instance(InstanceData { instance, backends }),
    })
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
    let list = enumerate_adapters(&data.instance, mask);
    let count = list.len();
    if !adapters.is_null() {
        for (i, adapter) in list.into_iter().enumerate() {
            let handle = new_handle::<b::WGPUAdapterImpl>(Object {
                label: Mutex::new(String::new()),
                inner: Inner::Adapter(adapter),
            });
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
    let list = enumerate_adapters(&data.instance, mask);
    if let Some(adapter) = choose_adapter(list, power, fallback) {
        let handle = new_handle::<b::WGPUAdapterImpl>(Object {
            label: Mutex::new(String::new()),
            inner: Inner::Adapter(adapter),
        });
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
        set_last_error("invalid instance");
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        set_last_error("missing surface descriptor");
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let mut chain = desc.nextInChain;
    let target = loop {
        if chain.is_null() {
            set_last_error("surface descriptor has no supported source");
            return std::ptr::null_mut();
        }
        let ch = unsafe { &*chain };
        let s_type = ch.sType as u32;
        let target = if s_type == b::WGPUSType_SurfaceSourceWindowsHWND as u32 {
            let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceWindowsHWND) };
            if src.hwnd.is_null() {
                set_last_error("Win32 surface source has a null HWND");
                return std::ptr::null_mut();
            }
            let mut w =
                raw_window_handle::Win32WindowHandle::new(std::num::NonZeroIsize::new(src.hwnd as isize).unwrap());
            w.hinstance = std::num::NonZeroIsize::new(src.hinstance as isize);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_window_handle::RawDisplayHandle::Windows(
                    raw_window_handle::WindowsDisplayHandle::new(),
                )),
                raw_window_handle: raw_window_handle::RawWindowHandle::Win32(w),
            })
        } else if s_type == b::WGPUSType_SurfaceSourceMetalLayer as u32 {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            {
                let src = unsafe { &*(chain as *const b::WGPUSurfaceSourceMetalLayer) };
                if src.layer.is_null() {
                    set_last_error("Metal surface source has a null CAMetalLayer");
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
                set_last_error("XCB surface source has a null window");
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
                set_last_error("Wayland surface source has a null display");
                return std::ptr::null_mut();
            };
            let Some(surface_ptr) = std::ptr::NonNull::new(src.surface) else {
                set_last_error("Wayland surface source has a null surface");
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
                set_last_error("Android surface source has a null ANativeWindow");
                return std::ptr::null_mut();
            };
            let window = raw_window_handle::AndroidNdkWindowHandle::new(window_ptr);
            Some(w::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(raw_window_handle::RawDisplayHandle::Android(
                    raw_window_handle::AndroidDisplayHandle::new(),
                )),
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
            label: Mutex::new(String::new()),
            inner: Inner::Surface(SurfaceData { surface, frame: Mutex::new(None), queue: Mutex::new(None) }),
        }),
        Err(error) => {
            set_last_error(error.to_string());
            std::ptr::null_mut()
        }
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
    let experimental_features = if required_features.intersects(conv::experimental_feature_mask()) {
        // The caller explicitly requested an opt-in experimental feature
        // through one of the native C feature names.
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
            let cache_identity = crate::pipeline_cache::identity(&adapter.get_info(), device.features());
            let data =
                DeviceData { device, queue, handle: AtomicPtr::new(std::ptr::null_mut()), callbacks, cache_identity };
            let raw = new_handle::<b::WGPUDeviceImpl>(Object {
                label: Mutex::new(String::new()),
                inner: Inner::Device(data),
            });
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

// ---------------------------------------------------------------------------
// Instance events, limits, features and the proc table
// ---------------------------------------------------------------------------

const INSTANCE_FEATURES: [b::WGPUInstanceFeatureName; 2] =
    [b::WGPUInstanceFeatureName_TimedWaitAny, b::WGPUInstanceFeatureName_MultipleDevicesPerAdapter];

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuGetInstanceFeatures(features: *mut b::WGPUSupportedInstanceFeatures) {
    if features.is_null() {
        return;
    }
    let ptr = unsafe { alloc_slice(&INSTANCE_FEATURES) };
    unsafe {
        (*features).featureCount = INSTANCE_FEATURES.len();
        (*features).features = ptr;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSupportedInstanceFeaturesFreeMembers(features: b::WGPUSupportedInstanceFeatures) {
    unsafe {
        if !features.features.is_null() {
            free_ptr(features.features as *mut c_void);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuHasInstanceFeature(feature: b::WGPUInstanceFeatureName) -> b::WGPUBool {
    INSTANCE_FEATURES.contains(&feature) as b::WGPUBool
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuGetInstanceLimits(limits: *mut b::WGPUInstanceLimits) -> b::WGPUStatus {
    if limits.is_null() {
        return b::WGPUStatus_Error;
    }
    let out = unsafe { &mut *limits };
    out.nextInChain = std::ptr::null_mut();
    out.timedWaitAnyMaxCount = 64;
    b::WGPUStatus_Success
}

fn wgsl_feature_bit(feature: b::WGPUWGSLLanguageFeatureName) -> Option<w::WgslLanguageFeatures> {
    match feature as u32 {
        x if x == b::WGPUWGSLLanguageFeatureName_ReadonlyAndReadwriteStorageTextures as u32 => {
            Some(w::WgslLanguageFeatures::ReadOnlyAndReadWriteStorageTextures)
        }
        x if x == b::WGPUWGSLLanguageFeatureName_Packed4x8IntegerDotProduct as u32 => {
            Some(w::WgslLanguageFeatures::Packed4x8IntegerDotProduct)
        }
        x if x == b::WGPUWGSLLanguageFeatureName_UnrestrictedPointerParameters as u32 => {
            Some(w::WgslLanguageFeatures::UnrestrictedPointerParameters)
        }
        x if x == b::WGPUWGSLLanguageFeatureName_PointerCompositeAccess as u32 => {
            Some(w::WgslLanguageFeatures::PointerCompositeAccess)
        }
        x if x == b::WGPUWGSLLanguageFeatureName_ImmediateAddressSpace as u32 => {
            Some(w::WgslLanguageFeatures::ImmediateAddressSpace)
        }
        x if x == b::WGPUWGSLLanguageFeatureName_TextureAndSamplerLet as u32 => {
            Some(w::WgslLanguageFeatures::TextureAndSamplerLet)
        }
        _ => None,
    }
}

fn wgsl_feature_name(bit: w::WgslLanguageFeatures) -> Option<b::WGPUWGSLLanguageFeatureName> {
    match bit {
        w::WgslLanguageFeatures::ReadOnlyAndReadWriteStorageTextures => {
            Some(b::WGPUWGSLLanguageFeatureName_ReadonlyAndReadwriteStorageTextures)
        }
        w::WgslLanguageFeatures::Packed4x8IntegerDotProduct => {
            Some(b::WGPUWGSLLanguageFeatureName_Packed4x8IntegerDotProduct)
        }
        w::WgslLanguageFeatures::UnrestrictedPointerParameters => {
            Some(b::WGPUWGSLLanguageFeatureName_UnrestrictedPointerParameters)
        }
        w::WgslLanguageFeatures::PointerCompositeAccess => Some(b::WGPUWGSLLanguageFeatureName_PointerCompositeAccess),
        w::WgslLanguageFeatures::ImmediateAddressSpace => Some(b::WGPUWGSLLanguageFeatureName_ImmediateAddressSpace),
        w::WgslLanguageFeatures::TextureAndSamplerLet => Some(b::WGPUWGSLLanguageFeatureName_TextureAndSamplerLet),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceGetWGSLLanguageFeatures(
    instance: b::WGPUInstance,
    features: *mut b::WGPUSupportedWGSLLanguageFeatures,
) {
    if features.is_null() {
        return;
    }
    let Some(data) = (unsafe { as_instance(instance) }) else {
        unsafe {
            (*features).featureCount = 0;
            (*features).features = std::ptr::null();
        }
        return;
    };
    let supported = data.instance.wgsl_language_features();
    let names: Vec<b::WGPUWGSLLanguageFeatureName> = [
        w::WgslLanguageFeatures::ReadOnlyAndReadWriteStorageTextures,
        w::WgslLanguageFeatures::Packed4x8IntegerDotProduct,
        w::WgslLanguageFeatures::UnrestrictedPointerParameters,
        w::WgslLanguageFeatures::PointerCompositeAccess,
        w::WgslLanguageFeatures::ImmediateAddressSpace,
        w::WgslLanguageFeatures::TextureAndSamplerLet,
    ]
    .into_iter()
    .filter(|bit| supported.contains(bit.clone()))
    .filter_map(wgsl_feature_name)
    .collect();
    let ptr = unsafe { alloc_slice(&names) };
    unsafe {
        (*features).featureCount = names.len();
        (*features).features = ptr;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuSupportedWGSLLanguageFeaturesFreeMembers(features: b::WGPUSupportedWGSLLanguageFeatures) {
    unsafe {
        if !features.features.is_null() {
            free_ptr(features.features as *mut c_void);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceHasWGSLLanguageFeature(
    instance: b::WGPUInstance,
    feature: b::WGPUWGSLLanguageFeatureName,
) -> b::WGPUBool {
    let Some(data) = (unsafe { as_instance(instance) }) else {
        return 0;
    };
    let Some(bit) = wgsl_feature_bit(feature) else {
        return 0;
    };
    data.instance.wgsl_language_features().contains(bit) as b::WGPUBool
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceProcessEvents(instance: b::WGPUInstance) {
    if let Some(data) = unsafe { as_instance(instance) } {
        let _ = data.instance.poll_all(false);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuInstanceWaitAny(
    instance: b::WGPUInstance,
    future_count: usize,
    futures: *mut b::WGPUFutureWaitInfo,
    timeout_ns: u64,
) -> b::WGPUWaitStatus {
    let Some(data) = (unsafe { as_instance(instance) }) else {
        return b::WGPUWaitStatus_Error;
    };
    if future_count == 0 {
        return b::WGPUWaitStatus_TimedOut;
    }
    if futures.is_null() {
        return b::WGPUWaitStatus_Error;
    }
    // Provider operations that expose a future complete synchronously (id 0),
    // so a poll is enough to deliver callbacks and mark the entries completed.
    let _ = data.instance.poll_all(timeout_ns > 0);
    let list = unsafe { std::slice::from_raw_parts_mut(futures, future_count) };
    for info in list.iter_mut() {
        info.completed = 1;
    }
    b::WGPUWaitStatus_Success
}

macro_rules! proc_entry {
    ($function:ident) => {
        Some(unsafe { std::mem::transmute::<*const (), unsafe extern "C" fn()>($function as *const ()) })
    };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuGetProcAddress(proc_name: b::WGPUStringView) -> b::WGPUProc {
    let name = unsafe { conv::str_view(proc_name) };
    match name.as_str() {
        "wgpuGetVersion" => proc_entry!(wgpuGetVersion),
        "wgpuCreateInstance" => proc_entry!(wgpuCreateInstance),
        "wgpuGetInstanceFeatures" => proc_entry!(wgpuGetInstanceFeatures),
        "wgpuGetInstanceLimits" => proc_entry!(wgpuGetInstanceLimits),
        "wgpuHasInstanceFeature" => proc_entry!(wgpuHasInstanceFeature),
        "wgpuGetProcAddress" => proc_entry!(wgpuGetProcAddress),
        "wgpuInstanceEnumerateAdapters" => proc_entry!(wgpuInstanceEnumerateAdapters),
        "wgpuInstanceRequestAdapter" => proc_entry!(wgpuInstanceRequestAdapter),
        "wgpuInstanceCreateSurface" => proc_entry!(wgpuInstanceCreateSurface),
        "wgpuInstanceGetLastError" => proc_entry!(wgpuInstanceGetLastError),
        "wgpuInstanceGetWGSLLanguageFeatures" => proc_entry!(wgpuInstanceGetWGSLLanguageFeatures),
        "wgpuInstanceHasWGSLLanguageFeature" => proc_entry!(wgpuInstanceHasWGSLLanguageFeature),
        "wgpuInstanceProcessEvents" => proc_entry!(wgpuInstanceProcessEvents),
        "wgpuInstanceWaitAny" => proc_entry!(wgpuInstanceWaitAny),
        "wgpuInstanceAddRef" => proc_entry!(wgpuInstanceAddRef),
        "wgpuInstanceRelease" => proc_entry!(wgpuInstanceRelease),
        "wgpuSupportedInstanceFeaturesFreeMembers" => proc_entry!(wgpuSupportedInstanceFeaturesFreeMembers),
        "wgpuSupportedWGSLLanguageFeaturesFreeMembers" => proc_entry!(wgpuSupportedWGSLLanguageFeaturesFreeMembers),
        "wgpuAdapterGetInfo" => proc_entry!(wgpuAdapterGetInfo),
        "wgpuAdapterGetFeatures" => proc_entry!(wgpuAdapterGetFeatures),
        "wgpuAdapterGetLimits" => proc_entry!(wgpuAdapterGetLimits),
        "wgpuAdapterHasFeature" => proc_entry!(wgpuAdapterHasFeature),
        "wgpuAdapterRequestDevice" => proc_entry!(wgpuAdapterRequestDevice),
        "wgpuAdapterAddRef" => proc_entry!(wgpuAdapterAddRef),
        "wgpuAdapterRelease" => proc_entry!(wgpuAdapterRelease),
        "wgpuDevicePoll" => proc_entry!(wgpuDevicePoll),
        "wgpuDeviceCreateBuffer" => proc_entry!(wgpuDeviceCreateBuffer),
        "wgpuDeviceCreateTexture" => proc_entry!(wgpuDeviceCreateTexture),
        "wgpuDeviceCreateSampler" => proc_entry!(wgpuDeviceCreateSampler),
        "wgpuDeviceCreateShaderModule" => proc_entry!(wgpuDeviceCreateShaderModule),
        "wgpuDeviceCreateBindGroupLayout" => proc_entry!(wgpuDeviceCreateBindGroupLayout),
        "wgpuDeviceCreateBindGroup" => proc_entry!(wgpuDeviceCreateBindGroup),
        "wgpuDeviceCreatePipelineLayout" => proc_entry!(wgpuDeviceCreatePipelineLayout),
        "wgpuDeviceCreateComputePipeline" => proc_entry!(wgpuDeviceCreateComputePipeline),
        "wgpuDeviceCreateComputePipelineAsync" => proc_entry!(wgpuDeviceCreateComputePipelineAsync),
        "wgpuDeviceCreateRenderPipeline" => proc_entry!(wgpuDeviceCreateRenderPipeline),
        "wgpuDeviceCreateRenderPipelineAsync" => proc_entry!(wgpuDeviceCreateRenderPipelineAsync),
        "wgpuDeviceCreateCommandEncoder" => proc_entry!(wgpuDeviceCreateCommandEncoder),
        "wgpuDeviceCreateQuerySet" => proc_entry!(wgpuDeviceCreateQuerySet),
        "wgpuDeviceCreateRenderBundleEncoder" => proc_entry!(wgpuDeviceCreateRenderBundleEncoder),
        "wgpuDeviceGetQueue" => proc_entry!(wgpuDeviceGetQueue),
        "wgpuDeviceGetFeatures" => proc_entry!(wgpuDeviceGetFeatures),
        "wgpuDeviceGetLimits" => proc_entry!(wgpuDeviceGetLimits),
        "wgpuDeviceGetLostFuture" => proc_entry!(wgpuDeviceGetLostFuture),
        "wgpuDeviceDestroy" => proc_entry!(wgpuDeviceDestroy),
        "wgpuDeviceAddRef" => proc_entry!(wgpuDeviceAddRef),
        "wgpuDeviceRelease" => proc_entry!(wgpuDeviceRelease),
        "wgpuQueueSubmit" => proc_entry!(wgpuQueueSubmit),
        "wgpuQueueWriteBuffer" => proc_entry!(wgpuQueueWriteBuffer),
        "wgpuQueueWriteTexture" => proc_entry!(wgpuQueueWriteTexture),
        "wgpuQueueOnSubmittedWorkDone" => proc_entry!(wgpuQueueOnSubmittedWorkDone),
        "wgpuQueueGetTimestampPeriod" => proc_entry!(wgpuQueueGetTimestampPeriod),
        "wgpuQueueAddRef" => proc_entry!(wgpuQueueAddRef),
        "wgpuQueueRelease" => proc_entry!(wgpuQueueRelease),
        "wgpuBufferGetSize" => proc_entry!(wgpuBufferGetSize),
        "wgpuBufferGetUsage" => proc_entry!(wgpuBufferGetUsage),
        "wgpuBufferGetMapState" => proc_entry!(wgpuBufferGetMapState),
        "wgpuBufferMapAsync" => proc_entry!(wgpuBufferMapAsync),
        "wgpuBufferUnmap" => proc_entry!(wgpuBufferUnmap),
        "wgpuBufferDestroy" => proc_entry!(wgpuBufferDestroy),
        "wgpuBufferGetMappedRange" => proc_entry!(wgpuBufferGetMappedRange),
        "wgpuBufferGetConstMappedRange" => proc_entry!(wgpuBufferGetConstMappedRange),
        "wgpuTextureCreateView" => proc_entry!(wgpuTextureCreateView),
        "wgpuTextureGetWidth" => proc_entry!(wgpuTextureGetWidth),
        "wgpuTextureGetHeight" => proc_entry!(wgpuTextureGetHeight),
        "wgpuTextureGetFormat" => proc_entry!(wgpuTextureGetFormat),
        "wgpuTextureDestroy" => proc_entry!(wgpuTextureDestroy),
        "wgpuCommandEncoderBeginComputePass" => proc_entry!(wgpuCommandEncoderBeginComputePass),
        "wgpuCommandEncoderBeginRenderPass" => proc_entry!(wgpuCommandEncoderBeginRenderPass),
        "wgpuCommandEncoderBeginRayTracingPass" => proc_entry!(wgpuCommandEncoderBeginRayTracingPass),
        "wgpuCommandEncoderCopyBufferToBuffer" => proc_entry!(wgpuCommandEncoderCopyBufferToBuffer),
        "wgpuCommandEncoderCopyBufferToTexture" => proc_entry!(wgpuCommandEncoderCopyBufferToTexture),
        "wgpuCommandEncoderCopyTextureToBuffer" => proc_entry!(wgpuCommandEncoderCopyTextureToBuffer),
        "wgpuCommandEncoderCopyTextureToTexture" => proc_entry!(wgpuCommandEncoderCopyTextureToTexture),
        "wgpuCommandEncoderFinish" => proc_entry!(wgpuCommandEncoderFinish),
        "wgpuCommandEncoderClearBuffer" => proc_entry!(wgpuCommandEncoderClearBuffer),
        "wgpuCommandEncoderBuildAccelerationStructures" => proc_entry!(wgpuCommandEncoderBuildAccelerationStructures),
        "wgpuRenderPassEncoderExecuteBundles" => proc_entry!(wgpuRenderPassEncoderExecuteBundles),
        "wgpuRenderBundleEncoderFinish" => proc_entry!(wgpuRenderBundleEncoderFinish),
        "wgpuRenderBundleEncoderDraw" => proc_entry!(wgpuRenderBundleEncoderDraw),
        "wgpuRenderBundleEncoderDrawIndexed" => proc_entry!(wgpuRenderBundleEncoderDrawIndexed),
        "wgpuQuerySetDestroy" => proc_entry!(wgpuQuerySetDestroy),
        "wgpuDeviceCreateBlas" => proc_entry!(wgpuDeviceCreateBlas),
        "wgpuDeviceCreateTlas" => proc_entry!(wgpuDeviceCreateTlas),
        "wgpuTlasSetInstance" => proc_entry!(wgpuTlasSetInstance),
        "wgpuTlasSetInstanceEx" => proc_entry!(wgpuTlasSetInstanceEx),
        "wgpuTlasClearInstance" => proc_entry!(wgpuTlasClearInstance),
        "wgpuBlasPrepareCompaction" => proc_entry!(wgpuBlasPrepareCompaction),
        "wgpuBlasIsReadyForCompaction" => proc_entry!(wgpuBlasIsReadyForCompaction),
        "wgpuQueueCompactBlas" => proc_entry!(wgpuQueueCompactBlas),
        "wgpuDeviceCreateRayTracingPipeline" => proc_entry!(wgpuDeviceCreateRayTracingPipeline),
        "wgpuRayTracingPipelineGetBindGroupLayout" => proc_entry!(wgpuRayTracingPipelineGetBindGroupLayout),
        "wgpuRayTracingPassEncoderSetPipeline" => proc_entry!(wgpuRayTracingPassEncoderSetPipeline),
        "wgpuRayTracingPassEncoderTraceRays" => proc_entry!(wgpuRayTracingPassEncoderTraceRays),
        "wgpuRayTracingPassEncoderTraceRaysIndirect" => proc_entry!(wgpuRayTracingPassEncoderTraceRaysIndirect),
        "wgpuSurfaceGetCapabilities" => proc_entry!(wgpuSurfaceGetCapabilities),
        "wgpuSurfaceConfigure" => proc_entry!(wgpuSurfaceConfigure),
        "wgpuSurfaceGetCurrentTexture" => proc_entry!(wgpuSurfaceGetCurrentTexture),
        "wgpuBindGroupLayoutSetLabel" => proc_entry!(wgpuBindGroupLayoutSetLabel),
        "wgpuBindGroupSetLabel" => proc_entry!(wgpuBindGroupSetLabel),
        "wgpuCommandBufferSetLabel" => proc_entry!(wgpuCommandBufferSetLabel),
        "wgpuCommandEncoderSetLabel" => proc_entry!(wgpuCommandEncoderSetLabel),
        "wgpuComputePassEncoderSetLabel" => proc_entry!(wgpuComputePassEncoderSetLabel),
        "wgpuComputePipelineSetLabel" => proc_entry!(wgpuComputePipelineSetLabel),
        "wgpuDeviceSetLabel" => proc_entry!(wgpuDeviceSetLabel),
        "wgpuExternalTextureSetLabel" => proc_entry!(wgpuExternalTextureSetLabel),
        "wgpuExternalTextureAddRef" => proc_entry!(wgpuExternalTextureAddRef),
        "wgpuExternalTextureRelease" => proc_entry!(wgpuExternalTextureRelease),
        "wgpuPipelineLayoutSetLabel" => proc_entry!(wgpuPipelineLayoutSetLabel),
        "wgpuQuerySetSetLabel" => proc_entry!(wgpuQuerySetSetLabel),
        "wgpuRenderBundleEncoderSetLabel" => proc_entry!(wgpuRenderBundleEncoderSetLabel),
        "wgpuRenderBundleSetLabel" => proc_entry!(wgpuRenderBundleSetLabel),
        "wgpuRenderPassEncoderSetLabel" => proc_entry!(wgpuRenderPassEncoderSetLabel),
        "wgpuRenderPipelineSetLabel" => proc_entry!(wgpuRenderPipelineSetLabel),
        "wgpuSamplerSetLabel" => proc_entry!(wgpuSamplerSetLabel),
        "wgpuShaderModuleSetLabel" => proc_entry!(wgpuShaderModuleSetLabel),
        "wgpuTextureSetLabel" => proc_entry!(wgpuTextureSetLabel),
        "wgpuTextureViewSetLabel" => proc_entry!(wgpuTextureViewSetLabel),
        "wgpuRenderBundleEncoderSetPipeline" => proc_entry!(wgpuRenderBundleEncoderSetPipeline),
        "wgpuRenderBundleEncoderSetBindGroup" => proc_entry!(wgpuRenderBundleEncoderSetBindGroup),
        "wgpuRenderBundleEncoderSetVertexBuffer" => proc_entry!(wgpuRenderBundleEncoderSetVertexBuffer),
        "wgpuRenderBundleEncoderSetIndexBuffer" => proc_entry!(wgpuRenderBundleEncoderSetIndexBuffer),
        "wgpuRenderBundleEncoderDrawIndirect" => proc_entry!(wgpuRenderBundleEncoderDrawIndirect),
        "wgpuRenderBundleEncoderDrawIndexedIndirect" => proc_entry!(wgpuRenderBundleEncoderDrawIndexedIndirect),
        "wgpuRenderBundleEncoderSetImmediates" => proc_entry!(wgpuRenderBundleEncoderSetImmediates),
        "wgpuRenderBundleEncoderInsertDebugMarker" => proc_entry!(wgpuRenderBundleEncoderInsertDebugMarker),
        "wgpuRenderBundleEncoderPushDebugGroup" => proc_entry!(wgpuRenderBundleEncoderPushDebugGroup),
        "wgpuRenderBundleEncoderPopDebugGroup" => proc_entry!(wgpuRenderBundleEncoderPopDebugGroup),
        "wgpuRenderBundleEncoderAddRef" => proc_entry!(wgpuRenderBundleEncoderAddRef),
        "wgpuRenderBundleEncoderRelease" => proc_entry!(wgpuRenderBundleEncoderRelease),
        "wgpuRenderBundleAddRef" => proc_entry!(wgpuRenderBundleAddRef),
        "wgpuRenderBundleRelease" => proc_entry!(wgpuRenderBundleRelease),
        "wgpuSetLogCallback" => proc_entry!(wgpuSetLogCallback),
        "wgpuSetLogLevel" => proc_entry!(wgpuSetLogLevel),
        "wgpuRayTracingPipelineSetLabel" => proc_entry!(wgpuRayTracingPipelineSetLabel),
        "wgpuRayTracingPipelineAddRef" => proc_entry!(wgpuRayTracingPipelineAddRef),
        "wgpuRayTracingPipelineRelease" => proc_entry!(wgpuRayTracingPipelineRelease),
        "wgpuRayTracingPassEncoderSetBindGroup" => proc_entry!(wgpuRayTracingPassEncoderSetBindGroup),
        "wgpuRayTracingPassEncoderSetImmediates" => proc_entry!(wgpuRayTracingPassEncoderSetImmediates),
        "wgpuRayTracingPassEncoderInsertDebugMarker" => proc_entry!(wgpuRayTracingPassEncoderInsertDebugMarker),
        "wgpuRayTracingPassEncoderPushDebugGroup" => proc_entry!(wgpuRayTracingPassEncoderPushDebugGroup),
        "wgpuRayTracingPassEncoderPopDebugGroup" => proc_entry!(wgpuRayTracingPassEncoderPopDebugGroup),
        "wgpuRayTracingPassEncoderEnd" => proc_entry!(wgpuRayTracingPassEncoderEnd),
        "wgpuRayTracingPassEncoderSetLabel" => proc_entry!(wgpuRayTracingPassEncoderSetLabel),
        "wgpuRayTracingPassEncoderAddRef" => proc_entry!(wgpuRayTracingPassEncoderAddRef),
        "wgpuRayTracingPassEncoderRelease" => proc_entry!(wgpuRayTracingPassEncoderRelease),
        "wgpuBlasAddRef" => proc_entry!(wgpuBlasAddRef),
        "wgpuBlasRelease" => proc_entry!(wgpuBlasRelease),
        "wgpuTlasAddRef" => proc_entry!(wgpuTlasAddRef),
        "wgpuTlasRelease" => proc_entry!(wgpuTlasRelease),
        "wgpuSurfacePresent" => proc_entry!(wgpuSurfacePresent),
        _ => None,
    }
}
