use super::*;
use inkwell::{
    OptimizationLevel,
    context::Context,
    targets::{CodeModel, FileType, InitializationConfig, RelocMode, Target as LlvmTarget, TargetTriple},
};

const KERNELS: [Kernel; 3] = [Kernel::Sha256, Kernel::Crc32, Kernel::Crc32c];

#[test]
fn every_destination_verifies_and_guards_the_instructions() {
    LlvmTarget::initialize_all(&InitializationConfig::default());
    let cx = Context::create();
    for (target, _) in Target::SUPPORTED {
        let triple = TargetTriple::create(target.backend_triple());
        let tuned = match target.arch {
            Arch::X86_64 => "+avx2,+pclmul,+sha,+sse4.2",
            Arch::Aarch64 => "+neon,+sha2,+crc",
            Arch::Wasm32 => "+simd128",
        };
        for cpu in [CpuBaseline::GENERIC, CpuBaseline::GENERIC.with_features(tuned).unwrap()] {
            let machine = LlvmTarget::from_triple(&triple)
                .unwrap()
                .create_target_machine(
                    &triple,
                    cpu.spelling(),
                    &cpu.llvm_features(),
                    OptimizationLevel::Default,
                    if target.is_wasm() { RelocMode::Static } else { RelocMode::PIC },
                    CodeModel::Default,
                )
                .unwrap();
            for kernel in KERNELS {
                let text = ir(target, cpu, kernel);
                let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "hash");
                let module = cx.create_module_from_ir(bytes).unwrap_or_else(|e| panic!("{target:?} {kernel:?}: {e}"));
                module.set_triple(&triple);
                module.set_data_layout(&machine.get_target_data().get_data_layout());
                module.verify().unwrap();
                let object = machine.write_to_memory_buffer(&module, FileType::Object).unwrap();
                assert!(!object.as_slice().is_empty(), "{target:?} {kernel:?}");
                if !cpurt::possible(target, cpu, kernel.lane()) {
                    assert!(!text.contains("target-features"));
                } else {
                    // Only the kernel may use the extra instructions, and only a mask that names it reaches it.
                    assert!(text.contains(&format!("target-features\"=\"{}\"", kernel.features(target.arch))));
                    assert!(text.contains("br i1 %has, label %run, label %none"));
                }
            }
        }
    }
}

type Entry = unsafe extern "C" fn(*mut u32, *const u8, usize, u32) -> usize;

fn portable_sha256(state: &mut [u32; 8], data: &[u8]) {
    for block in data.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut s = *state;
        for i in 0..64 {
            let s1 = s[4].rotate_right(6) ^ s[4].rotate_right(11) ^ s[4].rotate_right(25);
            let choose = (s[4] & s[5]) ^ (!s[4] & s[6]);
            let t1 = s[7].wrapping_add(s1).wrapping_add(choose).wrapping_add(SHA256_K[i]).wrapping_add(w[i]);
            let s0 = s[0].rotate_right(2) ^ s[0].rotate_right(13) ^ s[0].rotate_right(22);
            let majority = (s[0] & s[1]) ^ (s[0] & s[2]) ^ (s[1] & s[2]);
            s.rotate_right(1);
            s[4] = s[4].wrapping_add(t1);
            s[0] = t1.wrapping_add(s0).wrapping_add(majority);
        }
        for (into, word) in state.iter_mut().zip(s) {
            *into = into.wrapping_add(word);
        }
    }
}

fn portable_crc(polynomial: u32, state: &mut u32, data: &[u8]) {
    for byte in data {
        *state ^= u32::from(*byte);
        for _ in 0..8 {
            *state = if *state & 1 == 1 { polynomial ^ (*state >> 1) } else { *state >> 1 };
        }
    }
}

#[test]
fn native_kernels_match_the_portable_hashes_at_every_length_and_offset() {
    LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
    let cx = Context::create();
    let data: Vec<u8> = (0..1200u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    // A CI lane or operator can run this on a certified/pinned CPU. Never derive
    // permission for optional instructions from whichever CPU happens to run rustc.
    let cpu =
        CpuBaseline::GENERIC.with_features(&std::env::var("CARROT_TEST_CPU_FEATURES").unwrap_or_default()).unwrap();
    cpu.check(Target::host().arch).unwrap();
    for kernel in KERNELS {
        let text = ir(Target::host(), cpu, kernel);
        let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "hash");
        let engine =
            cx.create_module_from_ir(bytes).unwrap().create_jit_execution_engine(OptimizationLevel::Default).unwrap();
        // SAFETY: this is the ABI of the native target's entry point, and the engine outlives every call.
        let entry = unsafe { engine.get_function::<Entry>(&kernel.entry()) }.unwrap();
        let (least, block) = kernel.sizes();
        let mut ran = false;
        for start in 0..17 {
            for len in (0..=300).chain([511, 512, 1023, 1024, 1100]) {
                let input = &data[start..start + len];
                let before: [u32; 8] = std::array::from_fn(|i| (i as u32 + 3).wrapping_mul(0x9e37_79b9));
                for allow in [u32::MAX, kernel.bit(), 0, !kernel.bit()] {
                    let mut state = before;
                    // SAFETY: the state has the eight words the largest kernel writes, and the input is `len` bytes.
                    let took = unsafe { entry.call(state.as_mut_ptr(), input.as_ptr(), len, allow) };
                    if took > 0 {
                        ran = true;
                        assert_eq!(took, len / block as usize * block as usize);
                    }
                    assert!(took == 0 || (len >= least as usize && allow & kernel.bit() != 0));
                    let mut want = before;
                    match kernel {
                        Kernel::Sha256 => portable_sha256(&mut want, &input[..took]),
                        Kernel::Crc32 => portable_crc(0xedb8_8320, &mut want[0], &input[..took]),
                        Kernel::Crc32c => portable_crc(0x82f6_3b78, &mut want[0], &input[..took]),
                    }
                    assert_eq!(state, want, "{kernel:?} start={start} len={len} allow={allow}");
                }
            }
        }
        if Target::host().arch == Arch::X86_64 && cpurt::x86_deployment(cpu) & kernel.lane() != 0 {
            assert!(ran, "explicitly certified {kernel:?} never consumed data");
        }
        println!("{kernel:?}: {}", if ran { "hardware" } else { "scalar" });
    }
}
