//! Acceleration-structure and ray-query C ABI exports (additive extensions).

#![allow(clippy::missing_safety_doc)]

use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, RwLock};

use wgpu as w;

use crate::bindings as b;
use crate::conv;
use crate::objects::*;

const MAX_GEOMETRIES: usize = 1_000_000;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateBlas(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUBlasDescriptor,
    triangles: *const b::WGPUBlasTriangleGeometrySize,
    triangle_count: u32,
    aabbs: *const b::WGPUBlasAABBGeometrySize,
    aabb_count: u32,
) -> b::WGPUBlas {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let triangles_empty = triangle_count == 0;
    let aabbs_empty = aabb_count == 0;
    if triangles_empty == aabbs_empty {
        return std::ptr::null_mut();
    }
    let count = if triangles_empty { aabb_count as usize } else { triangle_count as usize };
    if count > MAX_GEOMETRIES {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let flags = conv::acceleration_structure_flags_from_c(desc.flags);
    let Some(update_mode) = conv::acceleration_structure_update_mode_from_c(desc.updateMode) else {
        return std::ptr::null_mut();
    };
    let create_desc = w::CreateBlasDescriptor { label: label.as_deref(), flags, update_mode };
    let (stored, create_sizes) = if triangles_empty {
        if aabbs.is_null() {
            return std::ptr::null_mut();
        }
        let list = unsafe { std::slice::from_raw_parts(aabbs, count) };
        let mut descriptors = Vec::with_capacity(count);
        for item in list {
            descriptors.push(w::BlasAABBGeometrySizeDescriptor {
                primitive_count: item.primitiveCount,
                flags: conv::acceleration_structure_geometry_flags_from_c(item.flags),
            });
        }
        let stored = BlasGeometrySizes::Aabbs(descriptors.clone());
        let create = w::BlasGeometrySizeDescriptors::AABBs { descriptors };
        (stored, create)
    } else {
        if triangles.is_null() {
            return std::ptr::null_mut();
        }
        let list = unsafe { std::slice::from_raw_parts(triangles, count) };
        let mut descriptors = Vec::with_capacity(count);
        for item in list {
            let Some(vertex_format) = conv::vertex_format_from_c(item.vertexFormat) else {
                return std::ptr::null_mut();
            };
            let index_format = if item.indexFormat as u32 == b::WGPUIndexFormat_Undefined as u32 {
                None
            } else {
                match conv::index_format_from_c(item.indexFormat) {
                    Some(format) => Some(format),
                    None => return std::ptr::null_mut(),
                }
            };
            let index_count = if index_format.is_some() {
                if item.indexCount == 0 {
                    return std::ptr::null_mut();
                }
                Some(item.indexCount)
            } else {
                None
            };
            descriptors.push(w::BlasTriangleGeometrySizeDescriptor {
                vertex_format,
                vertex_count: item.vertexCount,
                index_format,
                index_count,
                flags: conv::acceleration_structure_geometry_flags_from_c(item.flags),
            });
        }
        let stored = BlasGeometrySizes::Triangles(descriptors.clone());
        let create = w::BlasGeometrySizeDescriptors::Triangles { descriptors };
        (stored, create)
    };
    let blas = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        d.device.create_blas(&create_desc, create_sizes)
    })) {
        Ok(blas) => blas,
        Err(_) => return std::ptr::null_mut(),
    };
    new_handle::<b::WGPUBlasImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::Blas(BlasData { blas, sizes: stored, flags, ready_for_compaction: AtomicBool::new(false) }),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateTlas(
    device: b::WGPUDevice,
    descriptor: *const b::WGPUTlasDescriptor,
) -> b::WGPUTlas {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    if desc.maxInstances == 0 {
        return std::ptr::null_mut();
    }
    let label = unsafe { conv::opt_str_view(desc.label) };
    let flags = conv::acceleration_structure_flags_from_c(desc.flags);
    let Some(update_mode) = conv::acceleration_structure_update_mode_from_c(desc.updateMode) else {
        return std::ptr::null_mut();
    };
    let tlas = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        d.device.create_tlas(&w::CreateTlasDescriptor {
            label: label.as_deref(),
            max_instances: desc.maxInstances,
            flags,
            update_mode,
        })
    })) {
        Ok(tlas) => tlas,
        Err(_) => return std::ptr::null_mut(),
    };
    new_handle::<b::WGPUTlasImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::Tlas(TlasData { tlas: RwLock::new(tlas) }),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTlasSetInstance(
    tlas: b::WGPUTlas,
    index: u32,
    blas: b::WGPUBlas,
    transform: *const f32,
    custom_data: u32,
    mask: u32,
) -> b::WGPUStatus {
    unsafe { wgpuTlasSetInstanceEx(tlas, index, blas, transform, custom_data, mask, 0, 0) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTlasSetInstanceEx(
    tlas: b::WGPUTlas,
    index: u32,
    blas: b::WGPUBlas,
    transform: *const f32,
    custom_data: u32,
    mask: u32,
    intersection_index: u32,
    flags: b::WGPUAccelerationStructureInstanceFlags,
) -> b::WGPUStatus {
    let Some(tlas_data) = (unsafe { as_tlas_data(tlas) }) else {
        return b::WGPUStatus_Error;
    };
    let Some(blas_data) = (unsafe { as_blas_data(blas) }) else {
        return b::WGPUStatus_Error;
    };
    if transform.is_null()
        || mask > u32::from(u8::MAX)
        || custom_data >= (1 << 24)
        || intersection_index >= (1 << 24)
        || (flags
            & !(b::WGPUAccelerationStructureInstanceFlags_FrontFaceCcw
                | b::WGPUAccelerationStructureInstanceFlags_ForceOpaque
                | b::WGPUAccelerationStructureInstanceFlags_ForceNoOpaque))
            != 0
    {
        return b::WGPUStatus_Error;
    }
    let mut values = [0.0f32; 12];
    unsafe {
        std::ptr::copy_nonoverlapping(transform, values.as_mut_ptr(), 12);
    }
    let mut guard = write_lock(&tlas_data.tlas);
    let count = guard.get().len();
    if index as usize >= count {
        return b::WGPUStatus_Error;
    }
    guard[index as usize] = Some(w::TlasInstance::new(
        &blas_data.blas,
        values,
        custom_data,
        mask as u8,
        intersection_index,
        conv::acceleration_structure_instance_flags_from_c(flags),
    ));
    b::WGPUStatus_Success
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuTlasClearInstance(tlas: b::WGPUTlas, index: u32) {
    let Some(tlas_data) = (unsafe { as_tlas_data(tlas) }) else {
        return;
    };
    let mut guard = write_lock(&tlas_data.tlas);
    let count = guard.get().len();
    if index as usize >= count {
        return;
    }
    guard[index as usize] = None;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderBuildAccelerationStructures(
    encoder: b::WGPUCommandEncoder,
    blas_entries: *const b::WGPUBlasBuildEntry,
    blas_entry_count: usize,
    tlases: *const b::WGPUTlas,
    tlas_count: usize,
) {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return;
    };
    if blas_entry_count > MAX_GEOMETRIES || tlas_count > MAX_GEOMETRIES {
        return;
    }
    if blas_entry_count > 0 && blas_entries.is_null() {
        return;
    }
    if tlas_count > 0 && tlases.is_null() {
        return;
    }
    let mut c_entries = Vec::with_capacity(blas_entry_count);
    if blas_entry_count > 0 {
        c_entries.extend_from_slice(unsafe { std::slice::from_raw_parts(blas_entries, blas_entry_count) });
    }
    let mut entries: Vec<w::BlasBuildEntry> = Vec::with_capacity(c_entries.len());
    for entry in &c_entries {
        let Some(blas_data) = (unsafe { as_blas_data(entry.blas) }) else {
            return;
        };
        let geometry = match &blas_data.sizes {
            BlasGeometrySizes::Triangles(descriptors) => {
                if entry.triangleCount == 0
                    || entry.triangles.is_null()
                    || entry.triangleCount as usize > descriptors.len()
                {
                    return;
                }
                let list = unsafe { std::slice::from_raw_parts(entry.triangles, entry.triangleCount as usize) };
                let mut geometries = Vec::with_capacity(list.len());
                for (i, item) in list.iter().enumerate() {
                    let Some(vertex_buffer) = (unsafe { as_buffer(item.vertexBuffer) }) else {
                        return;
                    };
                    let index_buffer = if item.indexBuffer.is_null() {
                        None
                    } else {
                        match unsafe { as_buffer(item.indexBuffer) } {
                            Some(buffer) => Some(buffer),
                            None => return,
                        }
                    };
                    let transform_buffer = if item.transformBuffer.is_null() {
                        None
                    } else {
                        match unsafe { as_buffer(item.transformBuffer) } {
                            Some(buffer) => Some(buffer),
                            None => return,
                        }
                    };
                    geometries.push(w::BlasTriangleGeometry {
                        size: &descriptors[i],
                        vertex_buffer,
                        first_vertex: item.firstVertex,
                        vertex_stride: item.vertexStride,
                        index_buffer,
                        first_index: index_buffer.map(|_| item.firstIndex),
                        transform_buffer,
                        transform_buffer_offset: transform_buffer.map(|_| item.transformBufferOffset),
                    });
                }
                w::BlasGeometries::TriangleGeometries(geometries)
            }
            BlasGeometrySizes::Aabbs(descriptors) => {
                if entry.aabbCount == 0 || entry.aabbs.is_null() || entry.aabbCount as usize > descriptors.len() {
                    return;
                }
                let list = unsafe { std::slice::from_raw_parts(entry.aabbs, entry.aabbCount as usize) };
                let mut geometries = Vec::with_capacity(list.len());
                for (i, item) in list.iter().enumerate() {
                    let Some(aabb_buffer) = (unsafe { as_buffer(item.aabbBuffer) }) else {
                        return;
                    };
                    geometries.push(w::BlasAabbGeometry {
                        size: &descriptors[i],
                        stride: item.stride,
                        aabb_buffer,
                        primitive_offset: item.primitiveOffset,
                    });
                }
                w::BlasGeometries::AabbGeometries(geometries)
            }
        };
        entries.push(w::BlasBuildEntry { blas: &blas_data.blas, geometry });
    }
    let mut tlas_guards = Vec::with_capacity(tlas_count);
    if tlas_count > 0 {
        let list = unsafe { std::slice::from_raw_parts(tlases, tlas_count) };
        let mut seen: Vec<*mut b::WGPUTlasImpl> = Vec::with_capacity(list.len());
        for handle in list {
            if seen.contains(handle) {
                continue;
            }
            let Some(data) = (unsafe { as_tlas_data(*handle) }) else {
                return;
            };
            seen.push(*handle);
            tlas_guards.push(read_lock(&data.tlas));
        }
    }
    let mut guard = lock(encoder);
    let Some(enc) = guard.as_mut() else {
        return;
    };
    let tlas_refs: Vec<&w::Tlas> = tlas_guards.iter().map(|g| &**g).collect();
    enc.build_acceleration_structures(entries.iter(), tlas_refs.iter().copied());
}

// ---------------------------------------------------------------------------
// BLAS compaction
// ---------------------------------------------------------------------------

fn call_compaction_callback(
    info: b::WGPUBlasCompactionCallbackInfo,
    status: b::WGPUBlasCompactionStatus,
    message: &str,
) {
    if let Some(callback) = info.callback {
        let view = conv::c_view(message);
        unsafe { callback(status, view, info.userdata1, info.userdata2) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBlasPrepareCompaction(
    blas: b::WGPUBlas,
    callback_info: b::WGPUBlasCompactionCallbackInfo,
) -> b::WGPUFuture {
    let Some(data) = (unsafe { as_blas_data(blas) }) else {
        call_compaction_callback(callback_info, b::WGPUBlasCompactionStatus_Error, "invalid BLAS");
        return b::WGPUFuture { id: 0 };
    };
    if !data.flags.contains(w::AccelerationStructureFlags::ALLOW_COMPACTION) {
        data.ready_for_compaction.store(false, std::sync::atomic::Ordering::Relaxed);
        call_compaction_callback(
            callback_info,
            b::WGPUBlasCompactionStatus_Error,
            "BLAS was created without allow_compaction",
        );
        return b::WGPUFuture { id: 0 };
    }
    data.ready_for_compaction.store(false, std::sync::atomic::Ordering::Relaxed);
    let ready = &data.ready_for_compaction;
    let callback = callback_info.callback;
    let mode = callback_info.mode;
    let u1 = callback_info.userdata1 as usize;
    let u2 = callback_info.userdata2 as usize;
    data.blas.prepare_compaction_async(move |result| {
        let info = b::WGPUBlasCompactionCallbackInfo {
            nextInChain: std::ptr::null_mut(),
            mode,
            callback,
            userdata1: u1 as *mut std::ffi::c_void,
            userdata2: u2 as *mut std::ffi::c_void,
        };
        match result {
            Ok(()) => {
                ready.store(true, std::sync::atomic::Ordering::Relaxed);
                call_compaction_callback(info, b::WGPUBlasCompactionStatus_Success, "");
            }
            Err(_) => {
                ready.store(false, std::sync::atomic::Ordering::Relaxed);
                call_compaction_callback(info, b::WGPUBlasCompactionStatus_Error, "BLAS compaction preparation failed");
            }
        }
    });
    b::WGPUFuture { id: 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuBlasIsReadyForCompaction(blas: b::WGPUBlas) -> b::WGPUBool {
    let Some(data) = (unsafe { as_blas_data(blas) }) else {
        return 0;
    };
    data.ready_for_compaction.load(std::sync::atomic::Ordering::Relaxed) as b::WGPUBool
}

// ---------------------------------------------------------------------------
// Ray tracing pipelines and passes
// ---------------------------------------------------------------------------

struct OwnedStage<'a> {
    module: &'a w::ShaderModule,
    entry: Option<String>,
    constants: Vec<(String, f64)>,
}

impl<'a> OwnedStage<'a> {
    fn parse(raw: &b::WGPURayTracingStage) -> Option<OwnedStage<'a>> {
        let module = unsafe { as_shader_module(raw.module) }?;
        let entry = unsafe { conv::str_view(raw.entryPoint) };
        let entry = if entry.is_empty() { None } else { Some(entry) };
        let mut constants = Vec::new();
        if raw.constantCount > 0 {
            if raw.constants.is_null() {
                return None;
            }
            let list = unsafe { std::slice::from_raw_parts(raw.constants, raw.constantCount) };
            for item in list {
                constants.push((unsafe { conv::str_view(item.key) }, item.value));
            }
        }
        Some(OwnedStage { module, entry, constants })
    }
}

struct OwnedIntersection<'a> {
    closest_hit: OwnedStage<'a>,
    any_hit: Option<OwnedStage<'a>>,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuDeviceCreateRayTracingPipeline(
    device: b::WGPUDevice,
    descriptor: *const b::WGPURayTracingPipelineDescriptor,
) -> b::WGPURayTracingPipeline {
    let Some(d) = (unsafe { as_device(device) }) else {
        return std::ptr::null_mut();
    };
    if descriptor.is_null() {
        return std::ptr::null_mut();
    }
    let desc = unsafe { &*descriptor };
    let label = unsafe { conv::opt_str_view(desc.label) };
    let layout_ref = if desc.layout.is_null() { None } else { unsafe { as_pipeline_layout(desc.layout) } };
    if !desc.layout.is_null() && layout_ref.is_none() {
        return std::ptr::null_mut();
    }
    let Some(ray_generation) = OwnedStage::parse(&desc.rayGeneration) else {
        return std::ptr::null_mut();
    };
    let Some(miss) = OwnedStage::parse(&desc.miss) else {
        return std::ptr::null_mut();
    };
    let sbt = desc.shaderBindingTable;
    let mut intersections: Vec<OwnedIntersection> = Vec::new();
    if sbt.entryCount > 0 {
        if sbt.entries.is_null() {
            return std::ptr::null_mut();
        }
        let entries = unsafe { std::slice::from_raw_parts(sbt.entries, sbt.entryCount) };
        for entry in entries {
            let Some(closest_hit) = OwnedStage::parse(&entry.closestHit) else {
                return std::ptr::null_mut();
            };
            let any_hit = if entry.hasAnyHit != 0 {
                match OwnedStage::parse(&entry.anyHit) {
                    Some(stage) => Some(stage),
                    None => return std::ptr::null_mut(),
                }
            } else {
                None
            };
            intersections.push(OwnedIntersection { closest_hit, any_hit });
        }
    }
    let ray_constants: Vec<(&str, f64)> = ray_generation.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let miss_constants: Vec<(&str, f64)> = miss.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    type IntersectionConstants<'a> = (Vec<(&'a str, f64)>, Vec<(&'a str, f64)>);
    let intersection_constants: Vec<IntersectionConstants<'_>> = intersections
        .iter()
        .map(|item| {
            (
                item.closest_hit.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect(),
                item.any_hit
                    .as_ref()
                    .map(|stage| stage.constants.iter().map(|(k, v)| (k.as_str(), *v)).collect())
                    .unwrap_or_default(),
            )
        })
        .collect();
    let wgpu_intersections: Vec<w::RayTracingIntersectionDescriptor<'_>> = intersections
        .iter()
        .zip(intersection_constants.iter())
        .map(|(item, (closest_constants, any_constants))| w::RayTracingIntersectionDescriptor::Triangle {
            closest_hit: w::RayTracingStage {
                module: item.closest_hit.module,
                entry_point: item.closest_hit.entry.as_deref(),
                compilation_options: w::PipelineCompilationOptions {
                    constants: closest_constants,
                    zero_initialize_workgroup_memory: true,
                },
            },
            any_hit: item.any_hit.as_ref().map(|stage| w::RayTracingStage {
                module: stage.module,
                entry_point: stage.entry.as_deref(),
                compilation_options: w::PipelineCompilationOptions {
                    constants: any_constants,
                    zero_initialize_workgroup_memory: true,
                },
            }),
        })
        .collect();
    let ray_stage = w::RayTracingStage {
        module: ray_generation.module,
        entry_point: ray_generation.entry.as_deref(),
        compilation_options: w::PipelineCompilationOptions {
            constants: &ray_constants,
            zero_initialize_workgroup_memory: true,
        },
    };
    let miss_stage = w::RayTracingStage {
        module: miss.module,
        entry_point: miss.entry.as_deref(),
        compilation_options: w::PipelineCompilationOptions {
            constants: &miss_constants,
            zero_initialize_workgroup_memory: true,
        },
    };
    let pipeline_desc = w::RayTracingPipelineDescriptor {
        label: label.as_deref(),
        layout: layout_ref,
        ray_generation: ray_stage,
        miss: miss_stage,
        intersections: &wgpu_intersections,
        max_recursion_depth: desc.maxRecursionDepth,
        cache: None,
    };
    let guard = d.device.push_error_scope(w::ErrorFilter::Validation);
    let created =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.device.create_ray_tracing_pipeline(&pipeline_desc)));
    let _ = d.device.poll(w::PollType::Poll);
    let error = pollster::block_on(guard.pop());
    let Ok(pipeline) = created else {
        return std::ptr::null_mut();
    };
    if error.is_some() {
        return std::ptr::null_mut();
    }
    new_handle::<b::WGPURayTracingPipelineImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::RayTracingPipeline(pipeline),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPipelineGetBindGroupLayout(
    pipeline: b::WGPURayTracingPipeline,
    group_index: u32,
) -> b::WGPUBindGroupLayout {
    let Some(pipeline) = (unsafe { as_ray_tracing_pipeline(pipeline) }) else {
        return std::ptr::null_mut();
    };
    let layout = pipeline.get_bind_group_layout(group_index);
    new_handle::<b::WGPUBindGroupLayoutImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::BindGroupLayout(layout),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPipelineSetLabel(pipeline: b::WGPURayTracingPipeline, label: b::WGPUStringView) {
    unsafe { set_label(pipeline, label) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuCommandEncoderBeginRayTracingPass(
    encoder: b::WGPUCommandEncoder,
    descriptor: *const b::WGPURayTracingPassDescriptor,
) -> b::WGPURayTracingPassEncoder {
    let Some(encoder) = (unsafe { as_encoder(encoder) }) else {
        return std::ptr::null_mut();
    };
    let label = if descriptor.is_null() { None } else { unsafe { conv::opt_str_view((*descriptor).label) } };
    let mut guard = lock(encoder);
    let Some(enc) = guard.as_mut() else {
        return std::ptr::null_mut();
    };
    let pass = enc.begin_ray_tracing_pass(&w::RayTracingPassDescriptor { label: label.as_deref() }).forget_lifetime();
    new_handle::<b::WGPURayTracingPassEncoderImpl>(Object {
        label: Mutex::new(String::new()),
        inner: Inner::RayTracingPass(Mutex::new(Some(pass))),
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderSetPipeline(
    pass: b::WGPURayTracingPassEncoder,
    pipeline: b::WGPURayTracingPipeline,
) {
    let (Some(pass), Some(pipeline)) =
        (unsafe { as_ray_tracing_pass(pass) }, unsafe { as_ray_tracing_pipeline(pipeline) })
    else {
        return;
    };
    if let Some(pass) = lock(pass).as_mut() {
        pass.set_pipeline(pipeline);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderSetBindGroup(
    pass: b::WGPURayTracingPassEncoder,
    group_index: u32,
    group: b::WGPUBindGroup,
    dynamic_offset_count: usize,
    dynamic_offsets: *const u32,
) {
    let Some(pass) = (unsafe { as_ray_tracing_pass(pass) }) else {
        return;
    };
    let offsets: Vec<w::DynamicOffset> = if dynamic_offset_count > 0 && !dynamic_offsets.is_null() {
        unsafe { std::slice::from_raw_parts(dynamic_offsets, dynamic_offset_count) }.to_vec()
    } else {
        Vec::new()
    };
    let group = unsafe { as_bind_group(group) };
    if let Some(pass) = lock(pass).as_mut() {
        match group {
            Some(group) => pass.set_bind_group(group_index, group, &offsets),
            None => pass.set_bind_group::<Option<&w::BindGroup>>(group_index, None, &offsets),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderTraceRays(
    pass: b::WGPURayTracingPassEncoder,
    x: u32,
    y: u32,
    z: u32,
) {
    let Some(pass) = (unsafe { as_ray_tracing_pass(pass) }) else {
        return;
    };
    if let Some(pass) = lock(pass).as_mut() {
        pass.trace_rays(x, y, z);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderTraceRaysIndirect(
    pass: b::WGPURayTracingPassEncoder,
    indirect_buffer: b::WGPUBuffer,
    indirect_offset: u64,
) {
    let (Some(pass), Some(buffer)) = (unsafe { as_ray_tracing_pass(pass) }, unsafe { as_buffer(indirect_buffer) })
    else {
        return;
    };
    if let Some(pass) = lock(pass).as_mut() {
        pass.trace_rays_indirect(buffer, indirect_offset);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderSetImmediates(
    pass: b::WGPURayTracingPassEncoder,
    offset: u32,
    data: *const u8,
    size: usize,
) {
    let Some(pass) = (unsafe { as_ray_tracing_pass(pass) }) else {
        return;
    };
    let slice = if size > 0 && !data.is_null() { unsafe { std::slice::from_raw_parts(data, size) } } else { &[] };
    if let Some(pass) = lock(pass).as_mut() {
        pass.set_immediates(offset, slice);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderInsertDebugMarker(
    pass: b::WGPURayTracingPassEncoder,
    marker: b::WGPUStringView,
) {
    let Some(pass) = (unsafe { as_ray_tracing_pass(pass) }) else {
        return;
    };
    let marker = unsafe { conv::str_view(marker) };
    if let Some(pass) = lock(pass).as_mut() {
        pass.insert_debug_marker(&marker);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderPushDebugGroup(
    pass: b::WGPURayTracingPassEncoder,
    group: b::WGPUStringView,
) {
    let Some(pass) = (unsafe { as_ray_tracing_pass(pass) }) else {
        return;
    };
    let group = unsafe { conv::str_view(group) };
    if let Some(pass) = lock(pass).as_mut() {
        pass.push_debug_group(&group);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderPopDebugGroup(pass: b::WGPURayTracingPassEncoder) {
    let Some(pass) = (unsafe { as_ray_tracing_pass(pass) }) else {
        return;
    };
    if let Some(pass) = lock(pass).as_mut() {
        pass.pop_debug_group();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderEnd(pass: b::WGPURayTracingPassEncoder) {
    if let Some(pass) = unsafe { as_ray_tracing_pass(pass) } {
        let _ = lock(pass).take();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wgpuRayTracingPassEncoderSetLabel(
    pass: b::WGPURayTracingPassEncoder,
    label: b::WGPUStringView,
) {
    unsafe { set_label(pass, label) };
}
