use super::*;
use inkwell::{
    OptimizationLevel,
    context::Context,
    memory_buffer::MemoryBuffer,
    targets::{InitializationConfig, Target as LlvmTarget},
};

#[test]
fn one_core_never_grants_a_process_wide_permission() {
    LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
    let cx = Context::create();
    // Only the pure decision function runs. These simulated CPUID/XCR0 words cannot
    // cause an optional instruction to execute, on any host architecture.
    let text = include_str!("decode.ll.in").replace("define internal", "define");
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "x86-feature-oracle");
    let module = cx.create_module_from_ir(bytes).unwrap();
    module.verify().unwrap();
    let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
    type Decode = unsafe extern "C" fn(u32, u32, u32, u32) -> u32;
    // SAFETY: the four 32-bit words and the result are exactly the signature in decode.ll.in.
    let decode = unsafe { engine.get_function::<Decode>("carrot.cpu.decode") }.unwrap();
    // Every combination of prerequisites, OS state, and independent system-wide permission.
    for flags in 0u32..128 {
        let local = |i: u32| (flags >> i) & 1;
        let ecx = local(0) << 1
            | local(1) << 9
            | local(2) << 19
            | local(3) << 20
            | local(4) << 26
            | local(5) << 27
            | local(6) << 28;
        for ext in 0..4 {
            let avx2 = ext & 1;
            let sha = (ext >> 1) & 1;
            let ebx = avx2 << 5 | sha << 29;
            for xcr0 in [0, 2, 4, 6] {
                for system in (0..32).step_by(2) {
                    let allowed = |lane| system & lane != 0;
                    let want = NARROW
                        | (u32::from(allowed(WIDE) && local(4) & local(5) & local(6) & avx2 != 0 && xcr0 == 6) * WIDE)
                        | (u32::from(allowed(SHA) && local(1) & local(2) & sha != 0) * SHA)
                        | (u32::from(allowed(CRC) && local(0) & local(2) != 0) * CRC)
                        | (u32::from(allowed(CRCC) && local(3) != 0) * CRCC);
                    // SAFETY: purely integral inputs, no memory access or hardware instructions.
                    assert_eq!(unsafe { decode.call(system, ecx, ebx, xcr0) }, want);
                }
            }
        }
    }
}

#[test]
fn generic_cpu_does_not_assume_all_x86_cores_report_the_same_flags() {
    let linux = Target::parse("x86_64-unknown-linux-gnu").unwrap();
    let win = Target::parse("x86_64-pc-windows-msvc").unwrap();
    let generic = CpuBaseline::GENERIC;
    assert!(!ir(linux, generic).contains("cpuid"));
    for lane in [WIDE, SHA, CRC, CRCC] {
        assert!(!possible(linux, generic, lane));
    }
    assert!(possible(win, generic, WIDE) && possible(win, generic, CRCC));
    assert!(!possible(win, generic, SHA) && !possible(win, generic, CRC));
    let sha_only = generic.with_features("sha").unwrap();
    assert!(!possible(linux, sha_only, SHA));
    assert!(possible(win, sha_only, SHA)); // OS must separately certify the shuffle instructions.
    let crc_only = generic.with_features("+crc32").unwrap();
    assert!(possible(linux, crc_only, CRCC));
    assert!(!crc_only.guarantees_x86("sse4.2") && !possible(linux, crc_only, CRC));
    let v2 = CpuBaseline::parse("x86-64-v2").unwrap();
    assert!(possible(linux, v2, CRCC));
    assert!(!possible(linux, v2, SHA) && !possible(linux, v2, WIDE));
    assert!(!ir(linux, v2).contains("xgetbv"));
    assert!(possible(linux, v2.with_features("sha").unwrap(), SHA));
    assert!(possible(linux, v2.with_features("pclmul").unwrap(), CRC));
}

#[test]
fn racing_first_call_publishes_one_mask_and_does_not_spin() {
    LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
    let cx = Context::create();
    let cache = include_str!("cache.ll.in").replace("@MASK_COMDAT@", "").replace("@FN_COMDAT@", "");
    let text = format!(
        "{cache}
@calls = internal global i32 0, align 4
define internal i32 @carrot.cpu.probe() {{
  %n = atomicrmw add ptr @calls, i32 1 monotonic
  %nested = call i32 @carrot.cpu.available.v2()
  %scalar = icmp eq i32 %nested, 0
  %ok = select i1 %scalar, i32 1, i32 2
  ret i32 %ok
}}
define i32 @read_mask() {{
  %mask = call i32 @carrot.cpu.available.v2()
  ret i32 %mask
}}
define i32 @probe_calls() {{
  %n = load atomic i32, ptr @calls monotonic, align 4
  ret i32 %n
}}"
    );
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "once-cache");
    let module = cx.create_module_from_ir(bytes).unwrap();
    module.verify().unwrap();
    let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
    type Get = unsafe extern "C" fn() -> u32;
    // Look up a strong C-ABI wrapper, not the weak_odr hidden cache entry. MCJIT's
    // COFF symbol table need not publish the latter by name. Both the wrapper and
    // the reentrant probe call the actual cache template with unmodified linkage.
    // SAFETY: both functions take no arguments and return an i32. The engine is
    // kept alive through every join; workers share only generated atomic memory.
    unsafe {
        let get: Get = engine.get_function::<Get>("read_mask").unwrap().as_raw();
        let calls = engine.get_function::<Get>("probe_calls").unwrap();
        let gate = std::sync::Barrier::new(8);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    gate.wait();
                    for _ in 0..64 {
                        let found = get();
                        assert!(matches!(found, 0 | 1 | 33));
                    }
                });
            }
        });
        assert_eq!(get(), 33);
        assert_eq!(calls.call(), 1);
    }
}

#[test]
fn platform_contracts_enable_only_the_lanes_the_os_can_certify() {
    let dst = |s| Target::parse(s).unwrap();
    let generic = CpuBaseline::GENERIC;
    let android = dst("x86_64-linux-android");
    assert!(possible(android, generic, CRCC));
    assert!(!possible(android, generic, CRC) && !possible(android, generic, SHA));
    assert!(!possible(android, generic, WIDE));
    assert!(!ir(android, generic).contains("xgetbv"));
    assert!(possible(android, generic.with_features("+sha").unwrap(), SHA));

    let mac = dst("x86_64-apple-darwin");
    let code = ir(mac, generic);
    assert!(possible(mac, generic, WIDE) && possible(mac, generic, CRCC));
    assert!(code.contains("hw.optional.avx2_0") && code.contains("hw.optional.sse4_2"));
    assert!(!possible(mac, generic, SHA) && !possible(mac, generic, CRC));
    assert!(!code.contains("hw.optional.sse4_1"));
    assert!(ir(mac, generic.with_features("+pclmul").unwrap()).contains("hw.optional.sse4_1"));

    let ios = ir(dst("aarch64-apple-ios"), generic);
    assert!(ios.contains("hw.optional.armv8_crc32"));
    assert!(!ios.contains("cpuid"));
}

#[test]
fn unavailable_or_truncated_apple_selectors_do_not_certify_an_instruction() {
    LlvmTarget::initialize_native(&InitializationConfig::default()).unwrap();
    let cx = Context::create();
    let helper = include_str!("apple-query.ll.in").replace("declare i32 @sysctlbyname(ptr, ptr, ptr, ptr, i64)", "");
    let text = format!(
        "{helper}
@rc = internal global i32 0
@width = internal global i64 0
@answer = internal global i32 0
define i32 @sysctlbyname(ptr %key, ptr %out, ptr %len, ptr %in, i64 %n) {{
  %v = load i32, ptr @answer
  store i32 %v, ptr %out
  %size = load i64, ptr @width
  store i64 %size, ptr %len
  %r = load i32, ptr @rc
  ret i32 %r
}}
define i32 @query(i32 %err, i64 %n, i32 %answer) {{
  store i32 %err, ptr @rc
  store i64 %n, ptr @width
  store i32 %answer, ptr @answer
  %res = call i1 @carrot.cpu.apple(ptr null)
  %v = zext i1 %res to i32
  ret i32 %v
}}
"
    );
    let text = text.replace("@sysctlbyname(", "@mock_selector(");
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "apple-selector");
    let module = cx.create_module_from_ir(bytes).unwrap();
    module.verify().unwrap();
    let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
    type Query = unsafe extern "C" fn(i32, u64, i32) -> u32;
    // SAFETY: this mock accepts exactly the three by-value integers in the IR.
    let query = unsafe { engine.get_function::<Query>("query") }.unwrap();
    for rc in [0, -1, 1] {
        for size in [0, 1, 4, 8] {
            for value in [-1, 0, 1, 2] {
                assert_eq!(unsafe { query.call(rc, size, value) }, u32::from(rc == 0 && size == 4 && value > 0));
            }
        }
    }
}
