//! Private target-specific byte scanners. They are linked only into units that ask for them.
//! The fixed-size vector loads and scalar tail never touch storage beyond the caller's slice.
use crate::CpuBaseline;
use carrot_tir::target::{Arch, Os, Target};
use inkwell::{
    memory_buffer::MemoryBuffer,
    module::{Linkage, Module},
    values::FunctionValue,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kernel {
    Ascii,
    JsonString,
}

impl Kernel {
    fn name(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::JsonString => "jsonstring",
        }
    }
    fn entry(self) -> &'static str {
        match self {
            Self::Ascii => "carrot.ascii.prefix",
            Self::JsonString => "carrot.jsonstring.prefix",
        }
    }
    fn scalar_stop(self) -> &'static str {
        match self {
            Self::Ascii => "%high = icmp slt i8 %byte, 0",
            Self::JsonString => {
                "%ctl = icmp ult i8 %byte, 32\n  %quote = icmp eq i8 %byte, 34\n  %slash = icmp eq i8 %byte, 92\n  %escape = or i1 %quote, %slash\n  %high = or i1 %ctl, %escape"
            }
        }
    }
}

fn vector(kind: Kernel, name: &str, feature: &str, width: u32, neon: bool) -> String {
    let ty = format!("<{width} x i8>");
    let mask = format!("<{width} x i1>");
    let check = match kind {
        Kernel::Ascii if neon => {
            "%max = call i8 @llvm.vector.reduce.umax.v16i8(<16 x i8> %v)\n  %high = icmp slt i8 %max, 0".into()
        }
        Kernel::Ascii => format!(
            "%matches = icmp slt {ty} %v, zeroinitializer\n  %bits = bitcast {mask} %matches to i{width}\n  %high = icmp ne i{width} %bits, 0"
        ),
        Kernel::JsonString => {
            let stop = format!(
                "%ctl = icmp ult {ty} %v, splat (i8 32)\n  %quote = icmp eq {ty} %v, splat (i8 34)\n  %slash = icmp eq {ty} %v, splat (i8 92)\n  %escape = or {mask} %quote, %slash\n  %matches = or {mask} %ctl, %escape"
            );
            // Horizontal max on AdvSIMD avoids shuffling a vector mask into a scalar bitset.
            if neon {
                format!(
                    "{stop}\n  %lanes = sext {mask} %matches to {ty}\n  %max = call i8 @llvm.vector.reduce.umax.v16i8({ty} %lanes)\n  %high = icmp ne i8 %max, 0"
                )
            } else {
                format!("{stop}\n  %bits = bitcast {mask} %matches to i{width}\n  %high = icmp ne i{width} %bits, 0")
            }
        }
    };
    include_str!("asciirt/vector.ll.in")
        .replace("@NAME@", name)
        .replace("@FEATURE@", feature)
        .replace("@W@", &width.to_string())
        .replace("@CHECK@", &check)
}

fn ir(target: Target, cpu: CpuBaseline, kind: Kernel) -> String {
    let bits = if target.arch == Arch::Wasm32 { "i32" } else { "i64" };
    let mut out = include_str!("asciirt/scalar.ll.in").replace("@I@", bits).replace("@STOP@", kind.scalar_stop());
    if target.arch == Arch::Wasm32 {
        out.push_str("define i32 @carrot.@K@.prefix(ptr %p, i32 %n, i32 %allow) nounwind {\n %v = call i32 @carrot.@K@.tail(ptr %p, i32 %n, i32 0)\n ret i32 %v\n}\n");
        return out.replace("@K@", kind.name());
    }
    let baseline;
    let mut wide = "br label %narrow";
    if target.arch == Arch::X86_64 {
        // SSE2 is in every supported x86-64 ABI. A sample from one core does not certify *all* CPUs.
        baseline = "sse2";
        out.push_str(&vector(kind, "sse2", "+sse2", 16, false));
        let deployment = cpu.guarantees_x86("avx2");
        if target.os == Os::Windows || deployment {
            let platform = if deployment {
                "br label %check"
            } else {
                out.push_str("declare i32 @IsProcessorFeaturePresent(i32)\n");
                "%pf = call i32 @IsProcessorFeaturePresent(i32 40)\n  %present = icmp ne i32 %pf, 0\n  br i1 %present, label %check, label %fallback"
            };
            out.push_str(&include_str!("asciirt/x86-avx2.ll.in").replace("@PLATFORM@", platform));
            out.push_str(&vector(kind, "avx2", "+avx2", 32, false));
            wide = "%ymm = and i32 %use, 2\n  %has = icmp ne i32 %ymm, 0\n  br i1 %has, label %call32, label %narrow\ncall32:\n  %b = call i64 @carrot.@K@.avx2(ptr %data, i64 %len)\n  ret i64 %b";
        } else {
            out.push_str("define internal i32 @carrot.@K@.probe() { ret i32 5 }\n");
        }
    } else {
        baseline = "neon";
        out.push_str("declare i8 @llvm.vector.reduce.umax.v16i8(<16 x i8>)\n");
        out.push_str(&vector(kind, "neon", "+neon", 16, true));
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
        out.push_str(&format!("define internal i32 @carrot.@K@.probe() {{\n  {detection}\n  %mask = select i1 %ok, i32 5, i32 4\n  ret i32 %mask\n}}\n"));
    }
    let comdat = if target.os == Os::Windows {
        // COFF merges the weak definitions of several objects through their COMDAT.
        out.push_str("$carrot.ascii.mask.v1 = comdat any\n");
        ", comdat"
    } else {
        ""
    };
    out.push_str(
        &include_str!("asciirt/dispatch.ll.in")
            .replace("@WIDE@", wide)
            .replace("@BASE@", baseline)
            .replace("@COMDAT@", comdat),
    );
    out.replace("@K@", kind.name())
}

pub(crate) fn get<'ctx>(module: &Module<'ctx>, cpu: CpuBaseline, kind: Kernel) -> Result<FunctionValue<'ctx>, String> {
    if let Some(f) = module.get_function(kind.entry()) {
        return Ok(f);
    }
    let text = ir(carrot_tir::target::current(), cpu, kind);
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "carrot.ascii.runtime");
    let sub = module.get_context().create_module_from_ir(bytes).map_err(|e| format!("byte scanner: {e}"))?;
    sub.set_triple(&module.get_triple());
    sub.set_data_layout(&module.get_data_layout());
    module.link_in_module(sub).map_err(|e| format!("linking byte scanner: {e}"))?;
    let f = module.get_function(kind.entry()).ok_or("linked byte scanner entry is missing")?;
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
                &[CpuBaseline::GENERIC, CpuBaseline::parse("x86-64-v3").unwrap()][..]
            } else {
                &[CpuBaseline::GENERIC][..]
            };
            for &cpu in cpus {
                for kind in [Kernel::Ascii, Kernel::JsonString] {
                    let text = ir(target, cpu, kind);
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
                    let optional_avx = target.arch == Arch::X86_64
                        && (target.os == Os::Windows || cpu == CpuBaseline::parse("x86-64-v3").unwrap());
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
    }

    #[test]
    fn both_scanners_share_one_linked_program_cache() {
        let cx = Context::create();
        let module = cx.create_module("shared-byte-scanners");
        let ascii = get(&module, CpuBaseline::GENERIC, Kernel::Ascii).unwrap();
        let json = get(&module, CpuBaseline::GENERIC, Kernel::JsonString).unwrap();
        assert_eq!(get(&module, CpuBaseline::GENERIC, Kernel::Ascii).unwrap(), ascii);
        assert_eq!(get(&module, CpuBaseline::GENERIC, Kernel::JsonString).unwrap(), json);
        module.verify().unwrap();
        let ir = module.print_to_string().to_string();
        assert_eq!(ir.lines().filter(|line| line.starts_with("@carrot.ascii.mask.")).count(), 1);
    }

    #[test]
    fn disabled_short_and_reentrant_calls_do_not_initialize_the_cache() {
        LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
        let cx = Context::create();
        for kind in [Kernel::Ascii, Kernel::JsonString] {
            let mut text = ir(Target::host(), CpuBaseline::GENERIC, kind);
            // Test-only observer. Seed only uninitialized, initializing, or scalar states, never
            // an unchecked ISA flag. The scanner still makes every actual feature decision itself.
            text.push_str("define i32 @test.mask(i32 %next) {\n %old = atomicrmw xchg ptr @carrot.ascii.mask.v1, i32 %next seq_cst, align 4\n ret i32 %old\n}\n");
            let raw = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "byte-scan-cache");
            let module = cx.create_module_from_ir(raw).unwrap();
            let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
            type Scan = unsafe extern "C" fn(*const u8, usize, u32) -> usize;
            type Mask = unsafe extern "C" fn(u32) -> u32;
            // SAFETY: both signatures match the native module above; the byte view is valid for its own length.
            unsafe {
                let scan = engine.get_function::<Scan>(kind.entry()).unwrap();
                let state = engine.get_function::<Mask>("test.mask").unwrap();
                let text = [b'a'; 128];
                assert_eq!(scan.call(text.as_ptr(), 31, 3), 31);
                assert_eq!(scan.call(text.as_ptr(), 128, 0), 128);
                assert_eq!(state.call(1), 0);
                assert_eq!(scan.call(text.as_ptr(), 128, 3), 128);
                assert_eq!(state.call(0), 1); // a reentrant caller didn't overwrite the elected probe's state
                assert_eq!(scan.call(text.as_ptr(), 128, 3), 128);
                assert!(matches!(state.call(4), 4 | 5 | 7));
                assert_eq!(scan.call(text.as_ptr(), 128, 3), 128);
                assert_eq!(state.call(0), 4); // no per-call reprobe when the certified answer was scalar
            }
        }
    }

    #[test]
    fn native_offsets_tails_alignment_and_disable_mask_match_oracle() {
        LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
        let cx = Context::create();
        for kind in [Kernel::Ascii, Kernel::JsonString] {
            let text = ir(Target::host(), CpuBaseline::GENERIC, kind);
            let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "ascii");
            let module = cx.create_module_from_ir(bytes).unwrap();
            let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
            type Scan = unsafe extern "C" fn(*const u8, usize, u32) -> usize;
            // SAFETY: this is the native-target module's exact ABI. The engine is alive for all calls below.
            let scan = unsafe { engine.get_function::<Scan>(kind.entry()) }.unwrap();
            let mut bytes =
                if kind == Kernel::Ascii { [0x7f; 160] } else { std::array::from_fn(|i| [32, 127, 128, 255][i % 4]) };
            for start in 0..32 {
                for len in 0..=96 {
                    for high in 0..=len {
                        let original = bytes[start + high];
                        if high < len {
                            bytes[start + high] = if kind == Kernel::JsonString {
                                [0, 31, 34, 92, 10][high % 5]
                            } else if high % 2 == 0 {
                                0x80
                            } else {
                                0xff
                            };
                        }
                        for mask in [0, 1, 2, 3, u32::MAX] {
                            let slice = &bytes[start..start + len];
                            // SAFETY: the pointer and length describe a live readable slice, including length zero.
                            let found = unsafe { scan.call(slice.as_ptr(), slice.len(), mask) };
                            assert_eq!(found, high, "start={start} len={len} mask={mask}");
                        }
                        if high < len {
                            bytes[start + high] = original;
                        }
                    }
                }
            }
        }
    }
}
