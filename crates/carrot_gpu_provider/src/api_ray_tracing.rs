//! Acceleration-structure and ray-query C ABI exports (additive extensions).

#![allow(clippy::missing_safety_doc)]

use std::sync::RwLock;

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
    new_handle::<b::WGPUBlasImpl>(Object { inner: Inner::Blas(BlasData { blas, sizes: stored }) })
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
    new_handle::<b::WGPUTlasImpl>(Object { inner: Inner::Tlas(TlasData { tlas: RwLock::new(tlas) }) })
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
    let Some(tlas_data) = (unsafe { as_tlas_data(tlas) }) else {
        return b::WGPUStatus_Error;
    };
    let Some(blas_data) = (unsafe { as_blas_data(blas) }) else {
        return b::WGPUStatus_Error;
    };
    if transform.is_null() || mask > u32::from(u8::MAX) || custom_data >= (1 << 24) {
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
        0,
        w::AccelerationStructureInstanceFlags::empty(),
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
