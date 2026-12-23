//! Optional AOT object backing for relocation-free Cranelift function leaves (#2031). Never
//! use machine bytes in a JIT or for a function carrying external relocations, traps or stack
//! maps. The regular object writer supplies the symbol, linkage and section each time.
use crate::{ObjectCache, cache_record};
use carrot_sha256::Sha256;
use cranelift_codegen::{Context, isa::TargetIsa};
use cranelift_module::{FuncId, Module};
use std::hash::{Hash, Hasher};

const MAGIC: &[u8; 8] = b"CTCLIFL1";
const MAX: usize = 64 * 1024;

/// Cranelift keys the instruction selection on its linear IR stencil + the concrete target and
/// flags. For leaf-only, relocation-free output there is no external name to remap, no unwind
/// data to patch and no source location in the machine image. Version and compiler are pinned.
struct Digest(Sha256);
impl Hasher for Digest {
    fn write(&mut self, data: &[u8]) {
        self.0.update(data);
    }
    fn finish(&self) -> u64 {
        unreachable!("Hash inputs are streamed into SHA-256, not a u64 key")
    }
}

fn key(c: &ObjectCache, ctx: &Context, isa: &dyn TargetIsa) -> Option<[u8; 32]> {
    if !ctx.func.params.user_named_funcs().is_empty() {
        return None;
    }
    let mut h = Digest(Sha256::new());
    MAGIC.hash(&mut h);
    c.identity.hash(&mut h);
    isa.name().hash(&mut h);
    isa.triple().hash(&mut h);
    isa.flags().hash(&mut h);
    isa.isa_flags_hash_key().hash(&mut h);
    ctx.func.stencil.hash(&mut h);
    Some(h.0.finish())
}

/// Use one of 256 slots, not one file per edit; a collision is just a verified miss.
pub(crate) fn define<M: Module>(
    c: &ObjectCache,
    module: &mut M,
    id: FuncId,
    ctx: &mut Context,
) -> Result<bool, String> {
    let Some(key) = key(c, ctx, module.isa()) else {
        module.define_function(id, ctx).map_err(|e| e.to_string())?;
        return Ok(false);
    };
    let slot = c.dir.join(format!("clif-leaf-{:02x}.cgu", id.as_u32() % 256));
    if let Some(record) = cache_record::read(&slot, MAGIC, MAX, &key)
        && let Some((&alignment, bytes)) = record.split_first()
        && !bytes.is_empty()
        && alignment.is_power_of_two()
        && alignment <= 64
    {
        module.define_function_bytes(id, u64::from(alignment), bytes, &[]).map_err(|e| e.to_string())?;
        return Ok(true);
    }
    module.define_function(id, ctx).map_err(|e| e.to_string())?;
    if let Some(code) = ctx.compiled_code() {
        let b = &code.buffer;
        if b.relocs().is_empty()
            && b.traps().is_empty()
            && b.user_stack_maps().is_empty()
            && b.alignment.is_power_of_two()
            && b.alignment <= 64
            && !b.data().is_empty()
            && b.data().len() < MAX
        {
            let mut record = Vec::with_capacity(1 + b.data().len());
            record.push(b.alignment as u8);
            record.extend_from_slice(b.data());
            cache_record::write(&slot, MAGIC, MAX, &key, &record);
        }
    }
    Ok(false)
}
