//! Opt-in deterministic test/bench counters (#2036). No hooks, globals or clock reads in normal builds.
use inkwell::{
    AtomicOrdering, AtomicRMWBinOp, IntPredicate,
    module::{Linkage, Module},
    values::CallSiteValue,
};

/// Binary frame. An isolated runner consumes this private stderr record before exposing test output.
pub const PREFIX: &[u8; 16] = b"\x1eCARROT-METRIC1:";
pub const SUFFIX: &[u8; 8] = b":END\x1f\r\n\0";
pub(crate) const BEGIN: &str = "carrot.perf.scope.begin";
pub(crate) const END: &str = "carrot.perf.scope.end";
const KEYS: [&str; 3] = ["carrot.perf.allocs", "carrot.perf.bytes", "carrot.perf.copies"];

/// A genuine hardware PMU event on the two supported native Linux ABIs. Refusals (e.g. perf_event_paranoid)
/// are handled inside the helper without substituting a software count or asking for elevated permissions.
fn link_pmu(m: &Module<'_>) -> Result<bool, String> {
    let triple = m.get_triple();
    let triple = triple.as_str().to_string_lossy();
    if !triple.contains("linux") || triple.contains("android") {
        return Ok(false);
    }
    let nr = if triple.starts_with("x86_64") {
        "298"
    } else if triple.starts_with("aarch64") {
        "241"
    } else {
        return Ok(false);
    };
    let text = include_str!("perf_metrics/linux.ll").replace("@NR@", nr);
    let buf = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "perf instructions");
    let part = m.get_context().create_module_from_ir(buf).map_err(|e| e.to_string_lossy().to_string())?;
    part.set_triple(&m.get_triple());
    part.set_data_layout(&m.get_data_layout());
    m.link_in_module(part).map_err(|e| e.to_string_lossy().to_string())?;
    for name in ["carrot.perf.hw.begin", "carrot.perf.hw.end"] {
        m.get_function(name).ok_or("missing PMU helper")?.set_linkage(Linkage::Internal);
    }
    Ok(true)
}

/// Scopes begin after process/static setup and finish immediately after the user function.
pub(crate) fn declare(m: &Module<'_>) -> Result<(), String> {
    let pmu = link_pmu(m)?;
    let cx = m.get_context();
    let i64t = cx.i64_type();
    let b = cx.create_builder();
    let writer = m.get_function("carrot_rt_write_all").ok_or("missing runtime write_all")?;
    let usize_ty = writer.get_type().get_param_types()[2].into_int_type();
    let begin = m.add_function(BEGIN, cx.void_type().fn_type(&[], false), Some(Linkage::Internal));
    let end = m.add_function(END, cx.void_type().fn_type(&[], false), Some(Linkage::Internal));
    let start_block = cx.append_basic_block(begin, "entry");
    let end_block = cx.append_basic_block(end, "entry");
    let start = cx.const_string(PREFIX, false);
    let tail = cx.const_string(SUFFIX, false);
    let frame_ty = cx.struct_type(
        &[
            start.get_type().into(),
            i64t.into(),
            i64t.into(),
            i64t.into(),
            i64t.into(),
            i64t.into(),
            tail.get_type().into(),
        ],
        false,
    );
    b.position_at_end(end_block);
    let hw = if pmu {
        Some(
            b.build_call(m.get_function("carrot.perf.hw.end").expect("linked"), &[], "")
                .map_err(|e| e.to_string())?
                .try_as_basic_value()
                .basic()
                .expect("instruction pair")
                .into_struct_value(),
        )
    } else {
        None
    };
    let frame = b.build_alloca(frame_ty, "metrics.frame").map_err(|e| e.to_string())?;
    let head = b.build_struct_gep(frame_ty, frame, 0, "").map_err(|e| e.to_string())?;
    b.build_store(head, start).map_err(|e| e.to_string())?;
    for i in 0..2 {
        let v = if let Some(pair) = hw {
            b.build_extract_value(pair, i, "").map_err(|e| e.to_string())?.into_int_value()
        } else {
            i64t.const_zero()
        };
        let field = b.build_struct_gep(frame_ty, frame, 4 + i, "").map_err(|e| e.to_string())?;
        b.build_store(field, v).map_err(|e| e.to_string())?;
    }
    let foot = b.build_struct_gep(frame_ty, frame, 6, "").map_err(|e| e.to_string())?;
    b.build_store(foot, tail).map_err(|e| e.to_string())?;
    for (i, key) in KEYS.iter().enumerate() {
        let g = m.add_global(i64t, None, key);
        g.set_linkage(Linkage::Internal);
        g.set_alignment(8);
        g.set_initializer(&i64t.const_zero());
        b.position_at_end(start_block);
        let reset = b.build_store(g.as_pointer_value(), i64t.const_zero()).map_err(|e| e.to_string())?;
        reset.set_atomic_ordering(AtomicOrdering::Monotonic).map_err(|e| e.to_string())?;
        b.position_at_end(end_block);
        let v = b.build_load(i64t, g.as_pointer_value(), "").map_err(|e| e.to_string())?;
        use inkwell::values::BasicValue;
        v.as_instruction_value()
            .expect("a load")
            .set_atomic_ordering(AtomicOrdering::Monotonic)
            .map_err(|e| e.to_string())?;
        let dst = b.build_struct_gep(frame_ty, frame, (i + 1) as u32, "").map_err(|e| e.to_string())?;
        b.build_store(dst, v).map_err(|e| e.to_string())?;
    }
    b.position_at_end(start_block);
    if pmu {
        b.build_call(m.get_function("carrot.perf.hw.begin").expect("linked"), &[], "").map_err(|e| e.to_string())?;
    }
    b.build_return(None).map_err(|e| e.to_string())?;
    b.position_at_end(end_block);
    b.build_call(
        writer,
        &[cx.i32_type().const_int(2, false).into(), frame.into(), usize_ty.const_int(64, false).into()],
        "",
    )
    .map_err(|e| e.to_string())?;
    b.build_return(None).map_err(|e| e.to_string())?;
    Ok(())
}

/// Count successful global allocator requests and non-empty compiler/runtime byte-copy operations. The
/// checking realloc delegates to alloc; counting both would double-charge that allocation.
pub(crate) fn instrument(m: &Module<'_>, checking: bool) -> Result<(), String> {
    let cx = m.get_context();
    let b = cx.create_builder();
    let i64t = cx.i64_type();
    let counters = KEYS.map(|k| m.get_global(k).expect("declared metrics globals").as_pointer_value());
    for f in m.get_functions() {
        if f.get_name().to_bytes().starts_with(b"carrot.perf.") {
            continue;
        }
        let param = match f.get_name().to_bytes() {
            b"carrot_rt_alloc" | b"carrot_rt_try_alloc" => Some(0),
            b"carrot_rt_realloc" | b"carrot_rt_try_realloc" if !checking => Some(1),
            _ => None,
        };
        for block in f.get_basic_block_iter() {
            let mut next = block.get_first_instruction();
            while let Some(ins) = next {
                next = ins.get_next_instruction();
                if let Some(idx) = param
                    && ins.get_opcode() == inkwell::values::InstructionOpcode::Return
                {
                    b.position_before(&ins);
                    let ptr = ins
                        .get_operand(0)
                        .and_then(|v| v.value())
                        .ok_or("allocator returned no pointer")?
                        .into_pointer_value();
                    let ok = b.build_is_not_null(ptr, "").map_err(|e| e.to_string())?;
                    let one = b.build_int_z_extend(ok, i64t, "").map_err(|e| e.to_string())?;
                    let bytes = f.get_nth_param(idx).expect("byte count").into_int_value();
                    let bytes = b.build_int_z_extend_or_bit_cast(bytes, i64t, "").map_err(|e| e.to_string())?;
                    let bytes =
                        b.build_select(ok, bytes, i64t.const_zero(), "").map_err(|e| e.to_string())?.into_int_value();
                    for (dst, value) in [(counters[0], one), (counters[1], bytes)] {
                        b.build_atomicrmw(AtomicRMWBinOp::Add, dst, value, AtomicOrdering::Monotonic)
                            .map_err(|e| e.to_string())?;
                    }
                }
                let Some(callee) = CallSiteValue::try_from(ins).ok().and_then(CallSiteValue::get_called_fn_value)
                else {
                    continue;
                };
                let name = callee.get_name().to_bytes();
                if !(name.starts_with(b"llvm.memcpy.") || name.starts_with(b"llvm.memmove.")) {
                    continue;
                }
                b.position_before(&ins);
                let len =
                    ins.get_operand(2).and_then(|v| v.value()).ok_or("copy intrinsic without size")?.into_int_value();
                let nonzero = b
                    .build_int_compare(IntPredicate::NE, len, len.get_type().const_zero(), "")
                    .map_err(|e| e.to_string())?;
                let count = b.build_int_z_extend(nonzero, i64t, "").map_err(|e| e.to_string())?;
                b.build_atomicrmw(AtomicRMWBinOp::Add, counters[2], count, AtomicOrdering::Monotonic)
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}
