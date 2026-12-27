//! One conservative feature mask for the private standard-library byte kernels in a linked image.
//! Neither a per-core CPUID observation nor a caller's test mask is an OS-wide ISA promise.
use crate::CpuBaseline;
use carrot_tir::target::{Arch, Os, Target};
use std::fmt::Write as _;

pub(crate) const NARROW: u32 = 1;
pub(crate) const WIDE: u32 = 2;
pub(crate) const SHA: u32 = 4;
pub(crate) const CRC: u32 = 8;
pub(crate) const CRCC: u32 = 16;

pub(super) fn x86_deployment(cpu: CpuBaseline) -> u32 {
    (u32::from(cpu.guarantees_x86("avx2")) * WIDE)
        | (u32::from(cpu.guarantees_x86("sha") && cpu.guarantees_x86("sse4.1")) * SHA)
        | (u32::from(cpu.guarantees_x86("pclmul") && cpu.guarantees_x86("sse4.1")) * CRC)
        | (u32::from(cpu.guarantees_x86("sse4.2")) * CRCC)
}

/// Could there be *any* certified execution of this lane? Do not even link a
/// per-function ISA kernel that can never be reached in this deployment.
pub(crate) fn possible(target: Target, cpu: CpuBaseline, lane: u32) -> bool {
    if target.arch == Arch::X86_64 {
        let windows = target.os == Os::Windows;
        return lane == NARROW
            || x86_deployment(cpu) & lane != 0
            || windows
                && (matches!(lane, WIDE | CRCC)
                    || lane == SHA && cpu.guarantees_x86("sha")
                    || lane == CRC && cpu.guarantees_x86("pclmul"));
    }
    target.arch == Arch::Aarch64 && lane != WIDE
}

fn x86(target: Target, cpu: CpuBaseline) -> String {
    let promised = x86_deployment(cpu);
    if promised == 0 && target.os != Os::Windows {
        // Linux x86 HWCAP does not certify these optional lanes. A single core's
        // CPUID (or a snapshot of /proc/cpuinfo) is not a continuous OS guarantee.
        return constant(NARROW);
    }
    let mut policy = format!("%allowed0 = add i32 0, {promised}\n");
    let mut extra = "";
    let mut index = 0;
    if target.os == Os::Windows {
        extra = "declare i32 @IsProcessorFeaturePresent(i32)\n";
        // PF_AVX2_INSTRUCTIONS_AVAILABLE, PF_SSE4_2_INSTRUCTIONS_AVAILABLE and PF_SSE4_1.
        // Windows does not publish equivalent SHA/PCLMUL flags; those bits must be an
        // explicit deployment promise, but the SSE4.1 prerequisite can come from the OS.
        let sse41 = (u32::from(cpu.guarantees_x86("sha")) * SHA) | (u32::from(cpu.guarantees_x86("pclmul")) * CRC);
        for (pf, lanes) in [(40, WIDE), (38, CRCC), (37, sse41)] {
            if lanes & !promised == 0 {
                continue;
            }
            writeln!(policy, "  %pf{index} = call i32 @IsProcessorFeaturePresent(i32 {pf})\n  %has{index} = icmp ne i32 %pf{index}, 0\n  %bits{index} = select i1 %has{index}, i32 {lanes}, i32 0\n  %allowed{} = or i32 %allowed{index}, %bits{index}", index+1).unwrap();
            index += 1;
        }
    }
    writeln!(policy, "  %system = add i32 %allowed{index}, 0").unwrap();
    let avx = if possible(target, cpu, WIDE) {
        // XGETBV is itself optional. Even probing it requires process-wide AVX2 permission
        // as well as local leaf 1's XSAVE, OSXSAVE, AVX and the presence of leaf 7.
        include_str!("cpurt/avx-state.ll.in").trim_end()
    } else {
        "%xcr0 = add i32 0, 0"
    };
    format!(
        "{extra}{}{}",
        include_str!("cpurt/x86.ll.in").replace("@POLICY@", &policy).replace("@AVX_STATE@", avx),
        include_str!("cpurt/decode.ll.in")
    )
}

fn constant(mask: u32) -> String {
    format!("define internal i32 @carrot.cpu.probe() {{ ret i32 {mask} }}\n")
}

fn arm(os: Os) -> String {
    let (decl, probe) = match os {
        Os::Linux | Os::Android => ("declare i64 @getauxval(i64)", include_str!("cpurt/arm-linux.ll.in")),
        Os::Windows => ("declare i32 @IsProcessorFeaturePresent(i32)", include_str!("cpurt/arm-windows.ll.in")),
        Os::MacOs => return constant(NARROW | SHA | CRC | CRCC),
        Os::Ios | Os::IosSimulator => return constant(NARROW | SHA),
        _ => return constant(0),
    };
    include_str!("cpurt/arm.ll.in").replace("@DECLARE@", decl).replace("@PROBE@", probe)
}

pub(crate) fn ir(target: Target, cpu: CpuBaseline) -> String {
    debug_assert!(!target.is_wasm());
    let mut s = if target.arch == Arch::X86_64 { x86(target, cpu) } else { arm(target.os) };
    let (mask, function) = if target.os == Os::Windows {
        s.push_str("$carrot.cpu.mask.v2 = comdat any\n$carrot.cpu.available.v2 = comdat any\n");
        (", comdat", "comdat")
    } else {
        ("", "")
    };
    s.push_str(&include_str!("cpurt/cache.ll.in").replace("@MASK_COMDAT@", mask).replace("@FN_COMDAT@", function));
    s
}

#[cfg(test)]
#[path = "cpurt/tests.rs"]
mod tests;
