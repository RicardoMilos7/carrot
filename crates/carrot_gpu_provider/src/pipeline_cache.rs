//! Optional private provider extension. Never feed untrusted bytes into the
//! driver; the caller explicitly attests to an app-owned prior export.
#![allow(clippy::missing_safety_doc)]
use std::ffi::c_void;
use wgpu as w;

use crate::bindings as b;
use crate::objects::{DeviceData, as_device};

const MAGIC: &[u8; 8] = b"CGPC0001";
const HEAD: usize = 8 + 32 + 8 + 32;
const MAX_DATA: usize = 16 * 1024 * 1024;

fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut sha = carrot_sha256::Sha256::new();
    sha.update(bytes);
    sha.finish()
}

pub fn identity(info: &w::AdapterInfo, features: w::Features) -> Option<[u8; 32]> {
    let key = w::util::pipeline_cache_key(info)?;
    // Include driver and provider/wgpu version, device and device feature mask.
    let text =
        format!("carrot-gpu-cache-v1|wgpu31.0.1|provider{}|{key}|{:?}|{:?}", env!("CARGO_PKG_VERSION"), info, features);
    Some(digest(text.as_bytes()))
}

fn envelope(key: &[u8; 32], bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_DATA {
        return None;
    }
    let mut out = Vec::with_capacity(HEAD + bytes.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(key);
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&digest(bytes));
    out.extend_from_slice(bytes);
    Some(out)
}

fn parse<'a>(key: &[u8; 32], blob: &'a [u8]) -> Option<&'a [u8]> {
    if blob.len() <= HEAD
        || blob.len() > HEAD + MAX_DATA
        || &blob[..8] != MAGIC
        || &blob[8..40] != key
        || u64::from_le_bytes(blob[40..48].try_into().ok()?) != (blob.len() - HEAD) as u64
        || digest(&blob[HEAD..]) != blob[48..80]
    {
        return None;
    }
    Some(&blob[HEAD..])
}

struct Cache {
    device: w::Device,
    native: w::PipelineCache,
    key: [u8; 32],
}

// A null handle is never dereferenced; these functions are private FFI with
// pointers owned by the Carrot package. Device identity is checked for each use.
pub unsafe fn for_device<'a>(handle: *mut c_void, device: &DeviceData) -> Option<&'a w::PipelineCache> {
    let cache = unsafe { (handle as *mut Cache).as_ref()? };
    (cache.device == device.device).then_some(&cache.native)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrotGpuPipelineCacheCreate(
    device: b::WGPUDevice,
    input: *const u8,
    len: usize,
    accepted: *mut u32,
) -> *mut c_void {
    if let Some(flag) = unsafe { accepted.as_mut() } {
        *flag = 0;
    }
    let Some(d) = (unsafe { as_device(device) }) else { return std::ptr::null_mut() };
    let Some(key) = d.cache_identity else { return std::ptr::null_mut() };
    if !d.device.features().contains(w::Features::PIPELINE_CACHE) {
        return std::ptr::null_mut();
    }
    let data = if !input.is_null() && len <= HEAD + MAX_DATA && len > HEAD {
        // SAFETY: the trusted-origin contract is explicit at the public import
        // method. Envelope checks catch corruption, not hostile re-signing.
        parse(&key, unsafe { std::slice::from_raw_parts(input, len) })
    } else {
        None
    };
    let native = unsafe {
        d.device.create_pipeline_cache(&w::PipelineCacheDescriptor {
            label: Some("Carrot application pipeline cache"),
            data,
            fallback: true,
        })
    };
    if let Some(flag) = unsafe { accepted.as_mut() } {
        // This records the envelope admission, not a driver cache hit.
        *flag = u32::from(data.is_some());
    }
    Box::into_raw(Box::new(Cache { device: d.device.clone(), native, key })).cast()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrotGpuPipelineCacheRelease(handle: *mut c_void) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle.cast::<Cache>()) });
    }
}

/// Return required byte count; copy only when the caller provides full
/// capacity. A zero result means export unavailable or exceeds storage budget.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrotGpuPipelineCacheExport(handle: *mut c_void, output: *mut u8, cap: usize) -> usize {
    let Some(cache) = (unsafe { (handle as *mut Cache).as_ref() }) else { return 0 };
    let Some(data) = cache.native.get_data() else { return 0 };
    let Some(blob) = envelope(&cache.key, &data) else { return 0 };
    if !output.is_null() && cap >= blob.len() {
        unsafe { std::ptr::copy_nonoverlapping(blob.as_ptr(), output, blob.len()) };
    }
    blob.len()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrotGpuPipelineCacheIdentity(device: b::WGPUDevice, output: *mut u8) -> u32 {
    let Some(d) = (unsafe { as_device(device) }) else { return 0 };
    let Some(key) = d.cache_identity else { return 0 };
    if output.is_null() {
        return 0;
    }
    unsafe { std::ptr::copy_nonoverlapping(key.as_ptr(), output, key.len()) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_pipeline_cache_envelopes_fail_closed() {
        let key = [42; 32];
        let blob = envelope(&key, b"prior export").unwrap();
        assert_eq!(parse(&key, &blob), Some(b"prior export".as_slice()));
        assert!(parse(&[43; 32], &blob).is_none());
        for len in 0..blob.len() {
            assert!(parse(&key, &blob[..len]).is_none());
        }
        let mut corrupt = blob;
        corrupt[HEAD] ^= 1;
        assert!(parse(&key, &corrupt).is_none());
        assert!(envelope(&key, &[]).is_none());
        assert!(envelope(&key, &vec![0; MAX_DATA + 1]).is_none());
    }
}
