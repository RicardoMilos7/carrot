//! Private hash kernels that use the CPU's own instructions: SHA-256, CRC-32, and CRC-32C (`spec/cpu.md`, CPU6).
//!
//! A kernel hashes the whole blocks at the start of the data and returns how many bytes it took. It takes none when
//! the CPU lacks the instructions, so the portable code of the package that calls it is always the fallback, and also
//! hashes the tail.

use carrot_tir::target::{Arch, Os, Target};
use inkwell::{
    memory_buffer::MemoryBuffer,
    module::{Linkage, Module},
    values::FunctionValue,
};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kernel {
    Sha256,
    /// The IEEE polynomial of zip, gzip, and PNG.
    Crc32,
    /// The Castagnoli polynomial.
    Crc32c,
}

/// The bits of the process's feature mask. `READY` marks a mask that was computed.
const SHA256: u32 = 1;
const CRC32: u32 = 2;
const CRC32C: u32 = 4;
const READY: u32 = 8;

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

impl Kernel {
    fn name(self) -> &'static str {
        match self {
            Self::Sha256 => "sha256",
            Self::Crc32 => "crc32",
            Self::Crc32c => "crc32c",
        }
    }

    fn entry(self) -> String {
        format!("carrot.hash.{}", self.name())
    }

    fn bit(self) -> u32 {
        match self {
            Self::Sha256 => SHA256,
            Self::Crc32 => CRC32,
            Self::Crc32c => CRC32C,
        }
    }

    /// The fewest bytes worth a call, and the block size: the kernel takes a multiple of it.
    fn sizes(self) -> (u32, u32) {
        match self {
            Self::Sha256 => (64, 64),
            Self::Crc32 => (64, 16),
            Self::Crc32c => (16, 8),
        }
    }

    fn features(self, arch: Arch) -> &'static str {
        match (self, arch) {
            (Self::Sha256, Arch::X86_64) => "+sha,+sse4.1",
            (Self::Crc32, Arch::X86_64) => "+pclmul,+sse4.1",
            (Self::Crc32c, Arch::X86_64) => "+sse4.2,+crc32",
            (Self::Sha256, _) => "+sha2",
            (Self::Crc32 | Self::Crc32c, _) => "+crc",
        }
    }

    fn body(self, arch: Arch) -> String {
        match (self, arch) {
            (Self::Sha256, _) => sha256(arch),
            (Self::Crc32, Arch::X86_64) => include_str!("hashrt/crc32-pclmul.ll.in").to_string(),
            (Self::Crc32c, Arch::X86_64) => crc_words("i64", "llvm.x86.sse42.crc32.64.64"),
            (Self::Crc32, _) => crc_words("i32", "llvm.aarch64.crc32x"),
            (Self::Crc32c, _) => crc_words("i32", "llvm.aarch64.crc32cx"),
        }
    }
}

/// The loop of a kernel whose instruction takes eight bytes at a time and keeps the CRC in a `state`.
fn crc_words(state: &str, instruction: &str) -> String {
    let (enter, leave) = if state == "i64" {
        ("%first = zext i32 %in to i64", "%out = trunc i64 %next to i32")
    } else {
        ("%first = add i32 %in, 0", "%out = add i32 %next, 0")
    };
    include_str!("hashrt/crc-words.ll.in")
        .replace("@STATE@", state)
        .replace("@CRC@", instruction)
        .replace("@ENTER@", enter)
        .replace("@LEAVE@", leave)
}

/// The SHA-256 loop with its 64 rounds written out, four at a time.
fn sha256(arch: Arch) -> String {
    let x86 = arch == Arch::X86_64;
    let mut rounds = String::new();
    let mut line = |text: String| writeln!(rounds, "  {text}").expect("writing to a string");
    for i in 0..4 {
        line(format!("%p{i} = getelementptr i8, ptr %block, i64 {}", i * 16));
        line(format!("%le{i} = load <4 x i32>, ptr %p{i}, align 1"));
        line(format!("%w{i} = call <4 x i32> @llvm.bswap.v4i32(<4 x i32> %le{i})"));
    }
    for i in 0..16 {
        if i >= 4 {
            let (a, b, c, d) = (i - 4, i - 3, i - 2, i - 1);
            if x86 {
                line(format!("%m{i} = call <4 x i32> @llvm.x86.sha256msg1(<4 x i32> %w{a}, <4 x i32> %w{b})"));
                line(format!(
                    "%n{i} = shufflevector <4 x i32> %w{c}, <4 x i32> %w{d}, <4 x i32> <i32 1, i32 2, i32 3, i32 4>"
                ));
                line(format!("%o{i} = add <4 x i32> %m{i}, %n{i}"));
                line(format!("%w{i} = call <4 x i32> @llvm.x86.sha256msg2(<4 x i32> %o{i}, <4 x i32> %w{d})"));
            } else {
                line(format!(
                    "%m{i} = call <4 x i32> @llvm.aarch64.crypto.sha256su0(<4 x i32> %w{a}, <4 x i32> %w{b})"
                ));
                line(format!(
                    "%w{i} = call <4 x i32> @llvm.aarch64.crypto.sha256su1(<4 x i32> %m{i}, <4 x i32> %w{c}, <4 x i32> %w{d})"
                ));
            }
        }
        let k: Vec<String> = SHA256_K[i * 4..i * 4 + 4].iter().map(|k| format!("i32 {k}")).collect();
        line(format!("%k{i} = add <4 x i32> %w{i}, <{}>", k.join(", ")));
        let next = i + 1;
        if x86 {
            // Two rounds a step: `x` holds the words a, b, e, f and `y` holds c, d, g, h.
            line(format!(
                "%y{next} = call <4 x i32> @llvm.x86.sha256rnds2(<4 x i32> %y{i}, <4 x i32> %x{i}, <4 x i32> %k{i})"
            ));
            line(format!(
                "%h{i} = shufflevector <4 x i32> %k{i}, <4 x i32> poison, <4 x i32> <i32 2, i32 3, i32 0, i32 0>"
            ));
            line(format!(
                "%x{next} = call <4 x i32> @llvm.x86.sha256rnds2(<4 x i32> %x{i}, <4 x i32> %y{next}, <4 x i32> %h{i})"
            ));
        } else {
            line(format!(
                "%x{next} = call <4 x i32> @llvm.aarch64.crypto.sha256h(<4 x i32> %x{i}, <4 x i32> %y{i}, <4 x i32> %k{i})"
            ));
            line(format!(
                "%y{next} = call <4 x i32> @llvm.aarch64.crypto.sha256h2(<4 x i32> %y{i}, <4 x i32> %x{i}, <4 x i32> %k{i})"
            ));
        }
    }
    // x86 keeps the state as (f, e, b, a) and (h, g, d, c); Arm keeps (a, b, c, d) and (e, f, g, h).
    let (enter_x, enter_y, leave_x, leave_y) = if x86 {
        (
            "i32 5, i32 4, i32 1, i32 0",
            "i32 7, i32 6, i32 3, i32 2",
            "i32 3, i32 2, i32 7, i32 6",
            "i32 1, i32 0, i32 5, i32 4",
        )
    } else {
        (
            "i32 0, i32 1, i32 2, i32 3",
            "i32 4, i32 5, i32 6, i32 7",
            "i32 0, i32 1, i32 2, i32 3",
            "i32 4, i32 5, i32 6, i32 7",
        )
    };
    include_str!("hashrt/sha256.ll.in")
        .replace("@ROUNDS@", &rounds)
        .replace("@ENTER_X@", enter_x)
        .replace("@ENTER_Y@", enter_y)
        .replace("@LEAVE_X@", leave_x)
        .replace("@LEAVE_Y@", leave_y)
}

/// The function that computes the feature mask.
///
/// The x86-64 kernels use only the registers every x86-64 system saves, so the CPU's own answer is enough and the
/// operating system need not be asked. The answer of one core stands for all: SHA, PCLMULQDQ, and SSE4 are the same on
/// every core of the hybrid x86-64 processors there are.
fn probe(target: Target) -> String {
    if target.arch == Arch::X86_64 {
        return include_str!("hashrt/x86-probe.ll.in").to_string();
    }
    let always = |mask: u32| format!("define internal i32 @carrot.hash.probe() {{\n  ret i32 {}\n}}\n", mask | READY);
    match target.os {
        // HWCAP_SHA2 is bit 6 and HWCAP_CRC32 is bit 7.
        Os::Linux | Os::Android => include_str!("hashrt/arm-probe.ll.in")
            .replace("@DECLARE@", "declare i64 @getauxval(i64)")
            .replace("@SHA@", "%hw = call i64 @getauxval(i64 16)\n  %s = and i64 %hw, 64\n  %sha = icmp ne i64 %s, 0")
            .replace("@CRC@", "%c = and i64 %hw, 128\n  %crc = icmp ne i64 %c, 0"),
        // PF_ARM_V8_CRYPTO_INSTRUCTIONS_AVAILABLE and PF_ARM_V8_CRC32_INSTRUCTIONS_AVAILABLE.
        Os::Windows => include_str!("hashrt/arm-probe.ll.in")
            .replace("@DECLARE@", "declare i32 @IsProcessorFeaturePresent(i32)")
            .replace("@SHA@", "%s = call i32 @IsProcessorFeaturePresent(i32 30)\n  %sha = icmp ne i32 %s, 0")
            .replace("@CRC@", "%c = call i32 @IsProcessorFeaturePresent(i32 31)\n  %crc = icmp ne i32 %c, 0"),
        // Every Apple silicon Mac has both; an older 64-bit iPhone has only the SHA instructions.
        Os::MacOs => always(SHA256 | CRC32 | CRC32C),
        Os::Ios | Os::IosSimulator => always(SHA256),
        _ => always(0),
    }
}

fn ir(target: Target, kernel: Kernel) -> String {
    let name = kernel.name();
    if target.arch == Arch::Wasm32 {
        return format!(
            "define i32 @carrot.hash.{name}(ptr %state, ptr %data, i32 %len, i32 %allow) nounwind {{\n  ret i32 0\n}}\n"
        );
    }
    let (least, block) = kernel.sizes();
    let mut out = include_str!("hashrt/dispatch.ll.in")
        .replace("@LEAST@", &least.to_string())
        .replace("@BLOCKS@", &(-i64::from(block)).to_string())
        .replace("@BIT@", &kernel.bit().to_string());
    out.push_str(&kernel.body(target.arch).replace("@FEATURES@", kernel.features(target.arch)));
    out.push_str(&probe(target));
    out.replace("@K@", name)
}

/// The entry point of `kernel` in `module`, linked in on the first use:
/// `(state, data, length, allowed features) -> bytes hashed`.
pub(crate) fn get<'ctx>(module: &Module<'ctx>, kernel: Kernel) -> Result<FunctionValue<'ctx>, String> {
    if let Some(f) = module.get_function(&kernel.entry()) {
        return Ok(f);
    }
    let text = ir(carrot_tir::target::current(), kernel);
    let bytes = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), "carrot.hash.runtime");
    let sub = module.get_context().create_module_from_ir(bytes).map_err(|e| format!("hash kernel: {e}"))?;
    sub.set_triple(&module.get_triple());
    sub.set_data_layout(&module.get_data_layout());
    module.link_in_module(sub).map_err(|e| format!("linking a hash kernel: {e}"))?;
    let f = module.get_function(&kernel.entry()).ok_or("a linked hash kernel has no entry")?;
    f.set_linkage(Linkage::Internal);
    Ok(f)
}

#[cfg(test)]
#[path = "hashrt/tests.rs"]
mod tests;
