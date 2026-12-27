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

/// Android's x86-64 ABI explicitly requires SSE4.1/SSE4.2 (including CRC32C).
/// Unlike a CPUID observation or a snapshot of a CPU set, an ABI minimum is
/// valid for the lifetime of every conforming process, including after migration.
fn x86_floor(target: Target, cpu: CpuBaseline) -> u32 {
    x86_deployment(cpu)
        | if target.os == Os::Android {
            CRCC | (u32::from(cpu.guarantees_x86("sha")) * SHA) | (u32::from(cpu.guarantees_x86("pclmul")) * CRC)
        } else {
            0
        }
}

/// Could there be *any* certified execution of this lane? Do not even link a
/// per-function ISA kernel that can never be reached in this deployment.
pub(crate) fn possible(target: Target, cpu: CpuBaseline, lane: u32) -> bool {
    if target.arch == Arch::X86_64 {
        let os_queries = matches!(target.os, Os::Windows | Os::MacOs);
        return lane == NARROW
            || x86_floor(target, cpu) & lane != 0
            || os_queries
                && (matches!(lane, WIDE | CRCC)
                    || lane == SHA && cpu.guarantees_x86("sha")
                    || lane == CRC && cpu.guarantees_x86("pclmul"));
    }
    target.arch == Arch::Aarch64 && lane != WIDE
}

/// Apple exposes machine-wide feature selectors. Missing names, errors and short
/// values are not proof: leave that lane off. The selector strings are private so
/// independent compiler units can link their own immutable copies.
fn apple_query(keys: &[(&str, &str)]) -> String {
    let mut text = include_str!("cpurt/apple-query.ll.in").to_owned();
    for (symbol, key) in keys {
        writeln!(
            text,
            "@carrot.cpu.key.{symbol} = private unnamed_addr constant [{} x i8] c\"{key}\\00\"",
            key.len() + 1
        )
        .unwrap();
    }
    text
}

fn x86(target: Target, cpu: CpuBaseline) -> String {
    let promised = x86_floor(target, cpu);
    if promised == 0 && !matches!(target.os, Os::Windows | Os::MacOs) {
        // Linux x86 HWCAP does not certify these optional lanes. A single core's
        // CPUID (or a snapshot of /proc/cpuinfo) is not a continuous OS guarantee.
        return constant(NARROW);
    }
    let mut policy = format!("%allowed0 = add i32 0, {promised}\n");
    let mut extra = String::new();
    let mut index = 0;
    if matches!(target.os, Os::Windows | Os::MacOs) {
        let win = target.os == Os::Windows;
        if win {
            extra = "declare i32 @IsProcessorFeaturePresent(i32)\n".to_owned();
        }
        let mut keys = Vec::new();
        // Neither the Windows nor the x86 macOS feature interface promises SHA/PCLMUL.
        // Those bits need a deployment promise; the SSE4.1 prerequisite can come from the OS.
        let sse41 = (u32::from(cpu.guarantees_x86("sha")) * SHA) | (u32::from(cpu.guarantees_x86("pclmul")) * CRC);
        for (pf, name, key, lanes) in [
            (40, "avx2", "hw.optional.avx2_0", WIDE),
            (38, "sse42", "hw.optional.sse4_2", CRCC),
            (37, "sse41", "hw.optional.sse4_1", sse41),
        ] {
            if lanes & !promised == 0 {
                continue;
            }
            if win {
                writeln!(policy, "  %pf{index} = call i32 @IsProcessorFeaturePresent(i32 {pf})\n  %has{index} = icmp ne i32 %pf{index}, 0").unwrap();
            } else {
                keys.push((name, key));
                writeln!(policy, "  %has{index} = call i1 @carrot.cpu.apple(ptr @carrot.cpu.key.{name})").unwrap();
            }
            writeln!(policy, "  %bits{index} = select i1 %has{index}, i32 {lanes}, i32 0\n  %allowed{} = or i32 %allowed{index}, %bits{index}", index+1).unwrap();
            index += 1;
        }
        if !keys.is_empty() {
            extra = apple_query(&keys);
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
        Os::Ios | Os::IosSimulator => {
            let helper = apple_query(&[("crc", "hw.optional.armv8_crc32")]);
            return format!(
                "{helper}define internal i32 @carrot.cpu.probe() {{\n  %crc = call i1 @carrot.cpu.apple(ptr @carrot.cpu.key.crc)\n  %mask = select i1 %crc, i32 {}, i32 {}\n  ret i32 %mask\n}}\n",
                NARROW | SHA | CRC | CRCC,
                NARROW | SHA
            );
        }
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
