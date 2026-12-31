//! Native versioned Draco bridge. Its only public operation copies validated little-endian attribute
//! data into storage supplied by the caller. No files, network access or allocator ownership cross the ABI.

use draco_core::{DataType, DecodeLimits, DecoderBuffer, ErrorKind, Mesh, MeshDecoder, PointIndex};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::slice;

const OK: i32 = 0;
const INVALID: i32 = 1;
const LIMIT: i32 = 2;
const PANIC: i32 = 3;
const MAX_BYTES: usize = 512 * 1024 * 1024;
const MAX_ELEMENTS: usize = 4_000_000;
const REQUEST_BYTES: usize = 28;
const MAX_ATTRIBUTES: usize = 32;

#[derive(Clone, Copy, Debug)]
struct Request {
    index: bool,
    id: u32,
    component: u32,
    parts: usize,
    count: usize,
    offset: usize,
    stride: usize,
}

impl Request {
    fn parse(bytes: &[u8]) -> Result<Self, i32> {
        let get = |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
        Ok(Self {
            index: match get(0) {
                0 => false,
                1 => true,
                _ => return Err(INVALID),
            },
            id: get(1),
            component: get(2),
            parts: get(3) as usize,
            count: get(4) as usize,
            offset: get(5) as usize,
            stride: get(6) as usize,
        })
    }

    fn data_type(self) -> Result<DataType, i32> {
        Ok(match self.component {
            5121 => DataType::Uint8,
            5123 => DataType::Uint16,
            5125 => DataType::Uint32,
            5126 => DataType::Float32,
            _ => return Err(INVALID),
        })
    }
}

/// Validate the entire destination layout before invoking the decoder. Attribute regions are ordered,
/// disjoint, contiguous, and padded exactly as the glTF loader's accessor validation expects.
fn requests(
    descriptors: &[u8],
    vertices: usize,
    faces: usize,
    indexed: bool,
    bytes: usize,
) -> Result<Vec<Request>, i32> {
    if descriptors.is_empty()
        || !descriptors.len().is_multiple_of(REQUEST_BYTES)
        || descriptors.len() / REQUEST_BYTES > MAX_ATTRIBUTES + 1
        || vertices == 0
        || faces == 0
        || vertices > MAX_ELEMENTS
        || faces > MAX_ELEMENTS
        || bytes == 0
        || bytes > MAX_BYTES
    {
        return Err(LIMIT);
    }
    let corners = faces.checked_mul(3).ok_or(LIMIT)?;
    if !indexed && vertices != corners {
        return Err(INVALID);
    }
    let mut requests = Vec::<Request>::new();
    let mut index_count = 0;
    let mut cursor = 0usize;
    for raw in descriptors.as_chunks::<REQUEST_BYTES>().0 {
        let r = Request::parse(raw)?;
        let ty = r.data_type()?;
        let width = ty.byte_length();
        if r.offset != cursor || r.parts == 0 || r.parts > 4 {
            return Err(INVALID);
        }
        let size = width * r.parts;
        if r.index {
            if !indexed
                || index_count != 0
                || r.parts != 1
                || r.count != corners
                || r.stride != width
                || ty == DataType::Float32
            {
                return Err(INVALID);
            }
            index_count += 1;
        } else if index_count != 0
            || r.count != vertices
            || r.stride != size.next_multiple_of(4)
            || ty == DataType::Uint32
            || requests.iter().any(|old| !old.index && old.id == r.id)
        {
            return Err(INVALID);
        }
        cursor = cursor.checked_add(r.count.checked_mul(r.stride).ok_or(LIMIT)?).ok_or(LIMIT)?;
        if cursor > bytes {
            return Err(LIMIT);
        }
        requests.push(r);
    }
    if cursor != bytes || index_count != usize::from(indexed) || requests.len() <= index_count {
        return Err(INVALID);
    }
    Ok(requests)
}

fn decode(
    compressed: &[u8],
    descriptors: &[u8],
    vertices: usize,
    faces: usize,
    indexed: bool,
    out: &mut [u8],
) -> Result<(), i32> {
    if compressed.len() < 11 || compressed.len() > MAX_BYTES || &compressed[..5] != b"DRACO" {
        return Err(INVALID);
    }
    let requests = requests(descriptors, vertices, faces, indexed, out.len())?;
    // The pinned decoder charges the reconstructed attributes against its explicit ceiling and has a
    // separate defensive budget for illegal reservations unsupported by the compressed stream.
    let limits = DecodeLimits::default()
        .with_max_points(vertices as u64)
        .with_max_faces(faces as u64)
        .with_max_decoded_bytes(out.len() as u64);
    let mut buffer = DecoderBuffer::new(compressed).with_limits(limits);
    let mut mesh = Mesh::new();
    MeshDecoder::new()
        .decode(&mut buffer, &mut mesh)
        .map_err(|error| if error.kind() == ErrorKind::LimitExceeded { LIMIT } else { INVALID })?;
    if mesh.num_faces() != faces
        || mesh.num_points() == 0
        || indexed && mesh.num_points() != vertices
        || mesh.num_points() > vertices
        || usize::try_from(mesh.num_attributes()).ok() != Some(requests.iter().filter(|r| !r.index).count())
        || mesh.faces().iter().flatten().any(|point| point.0 as usize >= mesh.num_points())
    {
        return Err(INVALID);
    }
    // A padded BIN chunk may contribute at most three zero bytes, never an extra hidden stream.
    if buffer.remaining_size() > 3 || compressed[buffer.position()..].iter().any(|&b| b != 0) {
        return Err(INVALID);
    }
    out.fill(0);
    for r in requests {
        let ty = r.data_type()?;
        let width = ty.byte_length();
        let size = width * r.parts;
        if r.index {
            for (i, point) in mesh.faces().iter().flatten().enumerate() {
                let offset = r.offset + i * r.stride;
                let dst = &mut out[offset..offset + width];
                match ty {
                    DataType::Uint8 => dst[0] = u8::try_from(point.0).map_err(|_| INVALID)?,
                    DataType::Uint16 => {
                        dst.copy_from_slice(&u16::try_from(point.0).map_err(|_| INVALID)?.to_le_bytes())
                    }
                    DataType::Uint32 => dst.copy_from_slice(&point.0.to_le_bytes()),
                    _ => return Err(INVALID),
                }
            }
        } else {
            let attribute = mesh.attribute_by_unique_id(r.id).ok_or(INVALID)?;
            if attribute.num_components() as usize != r.parts || attribute.data_type() != ty {
                return Err(INVALID);
            }
            for i in 0..r.count {
                // For an unindexed glTF primitive, expand Draco's face point mapping in draw order.
                let point = if indexed { PointIndex(i as u32) } else { mesh.faces()[i / 3][i % 3] };
                let bytes = attribute.value_bytes(point).filter(|b| b.len() == size).ok_or(INVALID)?;
                let offset = r.offset + i * r.stride;
                out[offset..offset + size].copy_from_slice(bytes);
            }
        }
    }
    Ok(())
}

/// Decode one Draco triangular mesh into the caller's validated attribute/index regions.
///
/// Returns 0 on success, 1 for invalid stream/layout, 2 for a size limit, and 3 for a trapped panic.
/// # Safety
/// All non-null pointers must designate live, non-overlapping regions of the provided lengths during the call.
/// Descriptors are packed little-endian u32 words: kind (0=attribute, 1=index), Draco id, glTF componentType,
/// components, count, byte offset, byte stride. The caller owns output and must discard it on nonzero status.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrot_draco_decode_v1(
    input: *const u8,
    input_len: usize,
    descriptor: *const u8,
    descriptor_len: usize,
    vertices: usize,
    faces: usize,
    indexed: u32,
    output: *mut u8,
    output_len: usize,
) -> i32 {
    if input.is_null() || descriptor.is_null() || output.is_null() || indexed > 1 {
        return INVALID;
    }
    if input_len > MAX_BYTES || output_len > MAX_BYTES || descriptor_len > (MAX_ATTRIBUTES + 1) * REQUEST_BYTES {
        return LIMIT;
    }
    // SAFETY: the C contract guarantees that these bounded regions are valid and do not alias output.
    let (input, descriptors, output) = unsafe {
        (
            slice::from_raw_parts(input, input_len),
            slice::from_raw_parts(descriptor, descriptor_len),
            slice::from_raw_parts_mut(output, output_len),
        )
    };
    match catch_unwind(AssertUnwindSafe(|| decode(input, descriptors, vertices, faces, indexed != 0, output))) {
        Ok(Ok(())) => OK,
        Ok(Err(code)) => code,
        Err(_) => PANIC,
    }
}

/// Guest allocations for the explicitly initialized browser provider. The caller must free
/// exactly the returned non-null address and size after use, and never let ranges overlap.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn carrot_draco_alloc_v1(size: usize) -> *mut u8 {
    if size == 0 || size > MAX_BYTES {
        return std::ptr::null_mut();
    }
    let Ok(layout) = std::alloc::Layout::from_size_align(size, 8) else {
        return std::ptr::null_mut();
    };
    // SAFETY: size and alignment have been checked. Allocation failure returns null.
    unsafe { std::alloc::alloc_zeroed(layout) }
}

/// # Safety
/// The address must be a live allocation from carrot_draco_alloc_v1 with exactly this size.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn carrot_draco_free_v1(address: *mut u8, size: usize) {
    if !address.is_null() && size > 0 && size <= MAX_BYTES {
        if let Ok(layout) = std::alloc::Layout::from_size_align(size, 8) {
            // SAFETY: required by the versioned browser provider ABI.
            unsafe { std::alloc::dealloc(address, layout) }
        }
    }
}
