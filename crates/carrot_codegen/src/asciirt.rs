//! Private target-specific ASCII scanners. They are linked only into units that ask for them.
//! The fixed-size vector loads and scalar tail never touch storage beyond the caller's slice.
use crate::CpuBaseline;
use carrot_tir::target::{Arch, Os, Target};
use inkwell::{
    memory_buffer::MemoryBuffer,
    module::{Linkage, Module},
    values::FunctionValue,
};

const ENTRY: &str = "carrot.ascii.prefix";
fn vector(name: &str, feature: &str, width: u32, neon: bool) -> String {
    let check = if neon {
        "%max = call i8 @llvm.vector.reduce.umax.v16i8(<16 x i8> %v)\n  %high = icmp slt i8 %max, 0".into()
    } else {
        format!(
            "%negative = icmp slt <{width} x i8> %v, zeroinitializer\n  %bits = bitcast <{width} x i1> %negative to i{width}\n  %high = icmp ne i{width} %bits, 0"
        )
    };
    include_str!("asciirt/vector.ll.in")
        .replace("@NAME@", name)
        .replace("@FEATURE@", feature)
        .replace("@W@", &width.to_string())
        .replace("@CHECK@", &check)
}

fn ir(target: Target, cpu: CpuBaseline) -> String {
    let bits = if target.arch == Arch::Wasm32 { "i32" } else { "i64" };
    let mut out = include_str!("asciirt/scalar.ll.in").replace("@I@", bits);
    if target.arch == Arch::Wasm32 {
        out.push_str("define i32 @carrot.ascii.prefix(ptr %p, i32 %n, i32 %allow) nounwind {\n %v = call i32 @carrot.ascii.tail(ptr %p, i32 %n, i32 0)\n ret i32 %v\n}\n");
        return out;
    }
    let baseline;
    let mut wide = "br label %narrow";
    if target.arch == Arch::X86_64 {
        // SSE2 is in every supported x86-64 ABI. A sample from one core does not certify *all* CPUs.
        baseline = "sse2";
        out.push_str(&vector("sse2", "+sse2", 16, false));
        let deployment = matches!(cpu, CpuBaseline::X86_64V3 | CpuBaseline::X86_64V4);
        if target.os == Os::Windows || deployment {
            let platform = if deployment {
                "br label %check"
            } else {
                out.push_str("declare i32 @IsProcessorFeaturePresent(i32)\n");
                "%pf = call i32 @IsProcessorFeaturePresent(i32 40)\n  %present = icmp ne i32 %pf, 0\n  br i1 %present, label %check, label %fallback"
            };
            out.push_str(&include_str!("asciirt/x86-avx2.ll.in").replace("@PLATFORM@", platform));
            out.push_str(&vector("avx2", "+avx2", 32, false));
            wide = "%ymm = and i32 %use, 2\n  %has = icmp ne i32 %ymm, 0\n  br i1 %has, label %call32, label %narrow\ncall32:\n  %b = call i64 @carrot.ascii.avx2(ptr %data, i64 %len)\n  ret i64 %b";
        } else {
            out.push_str("define internal i32 @carrot.ascii.probe() { ret i32 5 }\n");
        }
    } else {
        baseline = "neon";
        out.push_str("declare i8 @llvm.vector.reduce.umax.v16i8(<16 x i8>)\n");
        out.push_str(&vector("neon", "+neon", 16, true));
        let detection = match target.os {
            Os::Linux | Os::Android => {
                out.push_str("declare i64 @getauxval(i64)\n");
                "%hw = call i64 @getauxval(i64 16)\n  %simd = and i64 %hw, 2\n  %ok = icmp ne i64 %simd, 0"
            }
            Os::Windows => {
                out.push_str("declare i32 @IsProcessorFeaturePresent(i32)\n");
                "%pf = call i32 @IsProcessorFeaturePresent(i32 19)\n  %ok = icmp ne i32 %pf, 0"
            }
            // Advanced SIMD is part of the Apple arm64 ABI.
            Os::MacOs | Os::Ios | Os::IosSimulator => "%ok = icmp eq i32 0, 0",
            _ => "%ok = icmp ne i32 0, 0",
        };
        out.push_str(&format!("define internal i32 @carrot.ascii.probe() {{\n  {detection}\n  %mask = select i1 %ok, i32 5, i32 4\n  ret i32 %mask\n}}\n"));
    }
    out.push_str(&include_str!("asciirt/dispatch.ll.in").replace("@WIDE@", wide).replace("@BASE@", baseline));
    out
}

pub(crate) fn get<'ctx>(module: &Module<'ctx>, cpu: CpuBaseline) -> Result<FunctionValue<'ctx>, String> {
    if let Some(f) = module.get_function(ENTRY) {
        return Ok(f);
    }
    let text = ir(carrot_tir::target::current(), cpu);
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "carrot.ascii.runtime");
    let sub = module.get_context().create_module_from_ir(bytes).map_err(|e| format!("ASCII scanner: {e}"))?;
    sub.set_triple(&module.get_triple());
    sub.set_data_layout(&module.get_data_layout());
    module.link_in_module(sub).map_err(|e| format!("linking ASCII scanner: {e}"))?;
    let f = module.get_function(ENTRY).ok_or("linked ASCII entry is missing")?;
    f.set_linkage(Linkage::Internal);
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::{
        OptimizationLevel,
        context::Context,
        targets::{CodeModel, FileType, InitializationConfig, RelocMode, Target as LlvmTarget, TargetTriple},
    };

    #[test]
    fn every_destination_verifies_and_lowers_only_its_guarded_lanes() {
        LlvmTarget::initialize_all(&InitializationConfig::default());
        let cx = Context::create();
        for (target, _) in Target::SUPPORTED {
            let triple = TargetTriple::create(target.backend_triple());
            let backend = LlvmTarget::from_triple(&triple).unwrap();
            let cpus = if target.arch == Arch::X86_64 {
                &[CpuBaseline::Generic, CpuBaseline::X86_64V3][..]
            } else {
                &[CpuBaseline::Generic][..]
            };
            for &cpu in cpus {
                let text = ir(target, cpu);
                let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "ascii");
                let module = cx.create_module_from_ir(bytes).unwrap();
                module.set_triple(&triple);
                let reloc = if target.is_wasm() { RelocMode::Static } else { RelocMode::PIC };
                let machine = backend
                    .create_target_machine(
                        &triple,
                        cpu.spelling(),
                        "",
                        OptimizationLevel::Default,
                        reloc,
                        CodeModel::Default,
                    )
                    .unwrap();
                module.set_data_layout(&machine.get_target_data().get_data_layout());
                module.verify().unwrap();
                let object = machine.write_to_memory_buffer(&module, FileType::Object).unwrap();
                assert!(!object.as_slice().is_empty(), "{target:?} {cpu:?}");
                if target.is_wasm() {
                    assert!(!text.contains("target-features") && !text.contains("cmpxchg"));
                    continue;
                }
                assert!(text.contains("cmpxchg") && text.contains("and i32 %allow, %available"));
                let optional_avx =
                    target.arch == Arch::X86_64 && (target.os == Os::Windows || cpu == CpuBaseline::X86_64V3);
                assert_eq!(text.contains(r#""target-features"="+avx2""#), optional_avx);
                assert_eq!(text.contains("xgetbv"), optional_avx);
                if optional_avx {
                    assert!(text.contains("%state = and i32 %xcr0, 6"));
                    assert!(text.contains("br i1 %safe, label %os, label %fallback"));
                    assert!(text.contains("br i1 %has, label %call32, label %narrow"));
                }
            }
        }
    }

    #[test]
    fn native_offsets_tails_alignment_and_disable_mask_match_oracle() {
        LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
        let cx = Context::create();
        let text = ir(Target::host(), CpuBaseline::Generic);
        let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "ascii");
        let module = cx.create_module_from_ir(bytes).unwrap();
        let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
        type Scan = unsafe extern "C" fn(*const u8, usize, u32) -> usize;
        // SAFETY: this is the native-target module's exact ABI. The engine is alive for all calls below.
        let scan = unsafe { engine.get_function::<Scan>(ENTRY) }.unwrap();
        let mut bytes = [0x7f; 160];
        for start in 0..32 {
            for len in 0..=96 {
                for high in 0..=len {
                    if high < len {
                        bytes[start + high] = if high % 2 == 0 { 0x80 } else { 0xff };
                    }
                    for mask in [0, 1, 2, 3, u32::MAX] {
                        let slice = &bytes[start..start + len];
                        // SAFETY: the pointer and length describe a live readable slice, including length zero.
                        let found = unsafe { scan.call(slice.as_ptr(), slice.len(), mask) };
                        assert_eq!(found, high, "start={start} len={len} mask={mask}");
                    }
                    if high < len {
                        bytes[start + high] = 0x7f;
                    }
                }
            }
        }
    }
}
