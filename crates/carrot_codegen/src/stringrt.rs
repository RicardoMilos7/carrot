//! Owned String's private native/wasm representation. Raw file/process byte accumulators remain ordinary
//! heap buffers; a completed heap buffer is also a valid (uncompact) String. C `str` stays a pointer/length.
use inkwell::{
    memory_buffer::MemoryBuffer,
    module::{Linkage, Module},
};

/// Target-neutral IR with explicitly substituted pointer width. Only little-endian 32/64 targets are
/// supported by Carrot. Internalization permits inlining of the small fast paths into calling code.
pub(crate) fn link(m: &Module<'_>, bits: u32) -> Result<(), String> {
    let n = match bits {
        32 => 11,
        64 => 23,
        _ => return Err(format!("unsupported String target pointer width: {bits}")),
    };
    let text = include_str!("stringrt/short.ll.in")
        .replace("@I@", &format!("i{bits}"))
        .replace("@N@", &n.to_string())
        .replace("@PREV@", &(n - 1).to_string())
        .replace("@SIZE@", &(n + 1).to_string());
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "carrot_short_strings");
    let sub = m.get_context().create_module_from_ir(bytes).map_err(|e| format!("String runtime IR: {e}"))?;
    sub.set_triple(&m.get_triple());
    sub.set_data_layout(&m.get_data_layout());
    m.link_in_module(sub).map_err(|e| format!("linking String runtime IR: {e}"))?;
    for f in m.get_functions().filter(|f| f.get_name().to_bytes().starts_with(b"carrot.sso.")) {
        f.set_linkage(Linkage::Internal);
    }
    Ok(())
}
