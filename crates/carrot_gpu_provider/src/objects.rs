//! Provider-owned handle objects and shared state.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use wgpu as w;

use crate::bindings as b;

pub struct Object {
    pub label: Mutex<String>,
    pub inner: Inner,
}

#[allow(clippy::large_enum_variant)]
pub enum Inner {
    Instance(InstanceData),
    Adapter(w::Adapter),
    Device(DeviceData),
    Queue(w::Queue),
    Buffer(BufferData),
    Texture(TextureData),
    TextureView(w::TextureView),
    Sampler(w::Sampler),
    ShaderModule(w::ShaderModule),
    BindGroupLayout(w::BindGroupLayout),
    BindGroup(w::BindGroup),
    PipelineLayout(w::PipelineLayout),
    ComputePipeline(w::ComputePipeline),
    RenderPipeline(w::RenderPipeline),
    RayTracingPipeline(w::RayTracingPipeline),
    CommandEncoder(Mutex<Option<w::CommandEncoder>>),
    ComputePass(Mutex<Option<w::ComputePass<'static>>>),
    RenderPass(Mutex<Option<w::RenderPass<'static>>>),
    RayTracingPass(Mutex<Option<w::RayTracingPass<'static>>>),
    RenderBundleEncoder(Mutex<Option<w::RenderBundleEncoder<'static>>>),
    RenderBundle(w::RenderBundle),
    CommandBuffer(Mutex<Option<w::CommandBuffer>>),
    QuerySet(QuerySetData),
    Surface(SurfaceData),
    Blas(BlasData),
    Tlas(TlasData),
    #[allow(dead_code)]
    ExternalTexture,
}

#[derive(Clone)]
pub enum BlasGeometrySizes {
    Triangles(Vec<w::BlasTriangleGeometrySizeDescriptor>),
    Aabbs(Vec<w::BlasAABBGeometrySizeDescriptor>),
}

pub struct BlasData {
    pub blas: w::Blas,
    pub sizes: BlasGeometrySizes,
    pub flags: w::AccelerationStructureFlags,
    pub ready_for_compaction: AtomicBool,
}

pub struct TlasData {
    pub tlas: RwLock<w::Tlas>,
}

pub enum MappedView {
    Read(w::BufferView),
    Write(w::BufferViewMut),
}

impl MappedView {
    pub fn len(&self) -> usize {
        match self {
            MappedView::Read(view) => view.len(),
            MappedView::Write(view) => view.len(),
        }
    }

    pub fn pointer(&mut self) -> *mut u8 {
        match self {
            MappedView::Read(view) => view.as_ptr() as *mut u8,
            MappedView::Write(view) => {
                let mut slice = view.slice(..);
                slice.as_raw_element_ptr().as_ptr()
            }
        }
    }
}

pub struct TextureData {
    pub texture: w::Texture,
    /// The explicit textureBindingViewDimension passed at creation, if any.
    pub binding_view_dimension: Option<w::TextureViewDimension>,
}

pub struct BufferData {
    pub buffer: w::Buffer,
    pub view: Mutex<Option<MappedView>>,
    /// `WGPUBufferMapState` value shared with the map callback.
    pub map_state: Arc<AtomicU8>,
}

impl BufferData {
    pub fn new(buffer: w::Buffer, mapped_at_creation: bool) -> Self {
        let state =
            if mapped_at_creation { b::WGPUBufferMapState_Mapped as u8 } else { b::WGPUBufferMapState_Unmapped as u8 };
        BufferData { buffer, view: Mutex::new(None), map_state: Arc::new(AtomicU8::new(state)) }
    }
}

pub struct QuerySetData {
    pub query_set: w::QuerySet,
    pub query_type: w::QueryType,
    pub count: u32,
}

pub struct SurfaceData {
    pub surface: w::Surface<'static>,
    pub frame: Mutex<Option<w::SurfaceTexture>>,
    pub queue: Mutex<Option<w::Queue>>,
}

/// Callback data copied out of a `WGPUDeviceDescriptor`.
#[derive(Clone, Copy)]
pub struct DeviceCallbacks {
    pub lost_callback: b::WGPUDeviceLostCallback,
    pub lost_userdata1: usize,
    pub lost_userdata2: usize,
    pub error_callback: b::WGPUUncapturedErrorCallback,
    pub error_userdata1: usize,
    pub error_userdata2: usize,
}

pub struct DeviceData {
    pub cache_identity: Option<[u8; 32]>,
    pub device: w::Device,
    pub queue: w::Queue,
    pub handle: AtomicPtr<b::WGPUDeviceImpl>,
    pub callbacks: DeviceCallbacks,
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

// ---------------------------------------------------------------------------
// Raw handle helpers
// ---------------------------------------------------------------------------

pub unsafe fn object<'a, T>(ptr: *mut T) -> Option<&'a Object> {
    if ptr.is_null() { None } else { Some(unsafe { &*(ptr as *const Object) }) }
}

#[allow(clippy::arc_with_non_send_sync)]
pub fn new_handle<T>(object: Object) -> *mut T {
    Arc::into_raw(Arc::new(object)) as *mut T
}

pub unsafe fn add_ref<T>(ptr: *mut T) {
    if !ptr.is_null() {
        unsafe {
            Arc::increment_strong_count(ptr as *const Object);
        }
    }
}

pub unsafe fn release<T>(ptr: *mut T) {
    if !ptr.is_null() {
        unsafe {
            Arc::decrement_strong_count(ptr as *const Object);
        }
    }
}

unsafe fn inner<'a, T>(ptr: *mut T) -> Option<&'a Inner> {
    unsafe { object(ptr).map(|o| &o.inner) }
}

pub unsafe fn as_adapter<'a>(ptr: b::WGPUAdapter) -> Option<&'a w::Adapter> {
    match unsafe { inner(ptr) } {
        Some(Inner::Adapter(a)) => Some(a),
        _ => None,
    }
}

pub unsafe fn as_instance<'a>(ptr: b::WGPUInstance) -> Option<&'a InstanceData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Instance(i)) => Some(i),
        _ => None,
    }
}

pub unsafe fn as_device<'a>(ptr: b::WGPUDevice) -> Option<&'a DeviceData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Device(d)) => Some(d),
        _ => None,
    }
}

pub unsafe fn as_queue<'a>(ptr: b::WGPUQueue) -> Option<&'a w::Queue> {
    match unsafe { inner(ptr) } {
        Some(Inner::Queue(q)) => Some(q),
        _ => None,
    }
}

pub unsafe fn as_buffer_data<'a>(ptr: b::WGPUBuffer) -> Option<&'a BufferData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Buffer(buf)) => Some(buf),
        _ => None,
    }
}

pub unsafe fn as_buffer<'a>(ptr: b::WGPUBuffer) -> Option<&'a w::Buffer> {
    unsafe { as_buffer_data(ptr) }.map(|data| &data.buffer)
}

pub unsafe fn as_texture_data<'a>(ptr: b::WGPUTexture) -> Option<&'a TextureData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Texture(t)) => Some(t),
        _ => None,
    }
}

pub unsafe fn as_texture<'a>(ptr: b::WGPUTexture) -> Option<&'a w::Texture> {
    unsafe { as_texture_data(ptr) }.map(|data| &data.texture)
}

pub unsafe fn as_texture_view<'a>(ptr: b::WGPUTextureView) -> Option<&'a w::TextureView> {
    match unsafe { inner(ptr) } {
        Some(Inner::TextureView(v)) => Some(v),
        _ => None,
    }
}

pub unsafe fn as_sampler<'a>(ptr: b::WGPUSampler) -> Option<&'a w::Sampler> {
    match unsafe { inner(ptr) } {
        Some(Inner::Sampler(s)) => Some(s),
        _ => None,
    }
}

pub unsafe fn as_shader_module<'a>(ptr: b::WGPUShaderModule) -> Option<&'a w::ShaderModule> {
    match unsafe { inner(ptr) } {
        Some(Inner::ShaderModule(m)) => Some(m),
        _ => None,
    }
}

pub unsafe fn as_bind_group_layout<'a>(ptr: b::WGPUBindGroupLayout) -> Option<&'a w::BindGroupLayout> {
    match unsafe { inner(ptr) } {
        Some(Inner::BindGroupLayout(l)) => Some(l),
        _ => None,
    }
}

pub unsafe fn as_bind_group<'a>(ptr: b::WGPUBindGroup) -> Option<&'a w::BindGroup> {
    match unsafe { inner(ptr) } {
        Some(Inner::BindGroup(g)) => Some(g),
        _ => None,
    }
}

pub unsafe fn as_pipeline_layout<'a>(ptr: b::WGPUPipelineLayout) -> Option<&'a w::PipelineLayout> {
    match unsafe { inner(ptr) } {
        Some(Inner::PipelineLayout(l)) => Some(l),
        _ => None,
    }
}

pub unsafe fn as_compute_pipeline<'a>(ptr: b::WGPUComputePipeline) -> Option<&'a w::ComputePipeline> {
    match unsafe { inner(ptr) } {
        Some(Inner::ComputePipeline(p)) => Some(p),
        _ => None,
    }
}

pub unsafe fn as_render_pipeline<'a>(ptr: b::WGPURenderPipeline) -> Option<&'a w::RenderPipeline> {
    match unsafe { inner(ptr) } {
        Some(Inner::RenderPipeline(p)) => Some(p),
        _ => None,
    }
}

pub unsafe fn as_ray_tracing_pipeline<'a>(ptr: b::WGPURayTracingPipeline) -> Option<&'a w::RayTracingPipeline> {
    match unsafe { inner(ptr) } {
        Some(Inner::RayTracingPipeline(p)) => Some(p),
        _ => None,
    }
}

pub unsafe fn as_ray_tracing_pass<'a>(
    ptr: b::WGPURayTracingPassEncoder,
) -> Option<&'a Mutex<Option<w::RayTracingPass<'static>>>> {
    match unsafe { inner(ptr) } {
        Some(Inner::RayTracingPass(p)) => Some(p),
        _ => None,
    }
}

pub unsafe fn as_render_bundle_encoder<'a>(
    ptr: b::WGPURenderBundleEncoder,
) -> Option<&'a Mutex<Option<w::RenderBundleEncoder<'static>>>> {
    match unsafe { inner(ptr) } {
        Some(Inner::RenderBundleEncoder(e)) => Some(e),
        _ => None,
    }
}

pub unsafe fn as_render_bundle<'a>(ptr: b::WGPURenderBundle) -> Option<&'a w::RenderBundle> {
    match unsafe { inner(ptr) } {
        Some(Inner::RenderBundle(b)) => Some(b),
        _ => None,
    }
}

pub unsafe fn set_label<T>(ptr: *mut T, label: b::WGPUStringView) {
    if let Some(object) = unsafe { object(ptr) } {
        *lock(&object.label) = unsafe { crate::conv::str_view(label) };
    }
}

#[cfg(test)]
pub fn stored_label<T>(ptr: *mut T) -> Option<String> {
    unsafe { object(ptr) }.map(|object| lock(&object.label).clone())
}

pub unsafe fn as_encoder<'a>(ptr: b::WGPUCommandEncoder) -> Option<&'a Mutex<Option<w::CommandEncoder>>> {
    match unsafe { inner(ptr) } {
        Some(Inner::CommandEncoder(e)) => Some(e),
        _ => None,
    }
}

pub unsafe fn as_compute_pass<'a>(
    ptr: b::WGPUComputePassEncoder,
) -> Option<&'a Mutex<Option<w::ComputePass<'static>>>> {
    match unsafe { inner(ptr) } {
        Some(Inner::ComputePass(p)) => Some(p),
        _ => None,
    }
}

pub unsafe fn as_render_pass<'a>(ptr: b::WGPURenderPassEncoder) -> Option<&'a Mutex<Option<w::RenderPass<'static>>>> {
    match unsafe { inner(ptr) } {
        Some(Inner::RenderPass(p)) => Some(p),
        _ => None,
    }
}

pub unsafe fn as_command_buffer<'a>(ptr: b::WGPUCommandBuffer) -> Option<&'a Mutex<Option<w::CommandBuffer>>> {
    match unsafe { inner(ptr) } {
        Some(Inner::CommandBuffer(c)) => Some(c),
        _ => None,
    }
}

pub unsafe fn take_command_buffer(ptr: b::WGPUCommandBuffer) -> Option<w::CommandBuffer> {
    let holder = unsafe { as_command_buffer(ptr) }?;
    lock(holder).take()
}

pub unsafe fn as_query_set<'a>(ptr: b::WGPUQuerySet) -> Option<&'a QuerySetData> {
    match unsafe { inner(ptr) } {
        Some(Inner::QuerySet(q)) => Some(q),
        _ => None,
    }
}

pub unsafe fn as_surface<'a>(ptr: b::WGPUSurface) -> Option<&'a SurfaceData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Surface(s)) => Some(s),
        _ => None,
    }
}

pub unsafe fn as_blas_data<'a>(ptr: b::WGPUBlas) -> Option<&'a BlasData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Blas(b)) => Some(b),
        _ => None,
    }
}

pub unsafe fn as_tlas_data<'a>(ptr: b::WGPUTlas) -> Option<&'a TlasData> {
    match unsafe { inner(ptr) } {
        Some(Inner::Tlas(t)) => Some(t),
        _ => None,
    }
}

pub fn read_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    match lock.read() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

pub fn write_lock<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    match lock.write() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

// ---------------------------------------------------------------------------
// Error scopes (thread-local because wgpu's guards are !Send)
// ---------------------------------------------------------------------------

pub struct ErrorScopeEntry {
    pub guard: w::ErrorScopeGuard,
    pub filter: w::ErrorFilter,
    pub shader_detail: Option<String>,
}

thread_local! {
    static ERROR_SCOPES: RefCell<HashMap<usize, Vec<ErrorScopeEntry>>> = RefCell::new(HashMap::new());
}

pub fn push_error_scope(device: &w::Device, filter: w::ErrorFilter, id: usize) {
    let guard = device.push_error_scope(filter);
    ERROR_SCOPES.with(|scopes| {
        scopes.borrow_mut().entry(id).or_default().push(ErrorScopeEntry { guard, filter, shader_detail: None });
    });
}

pub fn pop_error_scope(id: usize) -> Option<ErrorScopeEntry> {
    ERROR_SCOPES.with(|scopes| {
        let mut borrow = scopes.borrow_mut();
        let result = borrow.get_mut(&id).and_then(|v| v.pop());
        if borrow.get(&id).is_some_and(|v| v.is_empty()) {
            borrow.remove(&id);
        }
        result
    })
}

pub fn has_validation_scope(id: usize) -> bool {
    ERROR_SCOPES.with(|scopes| {
        scopes
            .borrow()
            .get(&id)
            .is_some_and(|entries| entries.iter().any(|entry| entry.filter == w::ErrorFilter::Validation))
    })
}

pub fn set_shader_detail(id: usize, detail: String) -> bool {
    ERROR_SCOPES.with(|scopes| {
        let mut borrow = scopes.borrow_mut();
        let Some(entries) = borrow.get_mut(&id) else {
            return false;
        };
        let Some(entry) = entries.iter_mut().rev().find(|entry| entry.filter == w::ErrorFilter::Validation) else {
            return false;
        };
        if entry.shader_detail.is_none() {
            entry.shader_detail = Some(detail);
        }
        true
    })
}

pub fn error_type_to_c(error: &w::Error) -> b::WGPUErrorType {
    match error {
        w::Error::OutOfMemory { .. } => b::WGPUErrorType_OutOfMemory,
        w::Error::Validation { .. } => b::WGPUErrorType_Validation,
        w::Error::Internal { .. } => b::WGPUErrorType_Internal,
    }
}

pub fn error_message(error: &w::Error) -> String {
    error.to_string()
}

pub unsafe fn call_lost(
    callbacks: DeviceCallbacks,
    device_ptr: *mut b::WGPUDeviceImpl,
    reason: w::DeviceLostReason,
    message: String,
) {
    let Some(callback) = callbacks.lost_callback else {
        return;
    };
    unsafe {
        let c_reason = match reason {
            w::DeviceLostReason::Destroyed => b::WGPUDeviceLostReason_Destroyed,
            w::DeviceLostReason::Unknown => b::WGPUDeviceLostReason_Unknown,
        };
        let view = crate::conv::c_view(&message);
        let mut handle = device_ptr;
        callback(
            &mut handle as *mut b::WGPUDevice as *const b::WGPUDevice,
            c_reason,
            view,
            callbacks.lost_userdata1 as *mut c_void,
            callbacks.lost_userdata2 as *mut c_void,
        );
    }
}

pub unsafe fn call_uncaptured(callbacks: DeviceCallbacks, device_ptr: *mut b::WGPUDeviceImpl, error: w::Error) {
    let kind = error_type_to_c(&error);
    let message = error_message(&error);
    unsafe { call_uncaptured_message(callbacks, device_ptr, kind, &message) };
}

pub unsafe fn call_uncaptured_message(
    callbacks: DeviceCallbacks,
    device_ptr: *mut b::WGPUDeviceImpl,
    kind: b::WGPUErrorType,
    message: &str,
) {
    let Some(callback) = callbacks.error_callback else {
        return;
    };
    unsafe {
        let view = crate::conv::c_view(message);
        let mut handle = device_ptr;
        callback(
            &mut handle as *mut b::WGPUDevice as *const b::WGPUDevice,
            kind,
            view,
            callbacks.error_userdata1 as *mut c_void,
            callbacks.error_userdata2 as *mut c_void,
        );
    }
}

// ---------------------------------------------------------------------------
// Instance data
// ---------------------------------------------------------------------------

pub struct InstanceData {
    pub instance: w::Instance,
    pub backends: w::Backends,
}

impl Drop for DeviceData {
    fn drop(&mut self) {
        let ptr = self.handle.load(Ordering::Relaxed);
        let _ = ptr;
    }
}

pub fn set_device_handle(device: &DeviceData, ptr: *mut b::WGPUDeviceImpl) {
    device.handle.store(ptr, Ordering::Relaxed);
}
