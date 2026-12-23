//! Reproducible whole-program ISA baselines. Never ask LLVM to silently accept an
//! unknown CPU (it warns and falls back), and never infer host features for a cross target.

use carrot_tir::target::Arch;

/// A profile may promise one of these CPU levels for every machine that will run its output.
/// This is distinct from detecting optional instruction support at run time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CpuBaseline {
    #[default]
    Generic,
    X86_64V2,
    X86_64V3,
    X86_64V4,
    AppleM1,
    NeoverseN1,
    CortexA72,
}

impl CpuBaseline {
    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "generic" => Ok(Self::Generic),
            "x86-64-v2" => Ok(Self::X86_64V2),
            "x86-64-v3" => Ok(Self::X86_64V3),
            "x86-64-v4" => Ok(Self::X86_64V4),
            "apple-m1" => Ok(Self::AppleM1),
            "neoverse-n1" => Ok(Self::NeoverseN1),
            "cortex-a72" => Ok(Self::CortexA72),
            _ => Err(format!(
                "unknown target CPU `{name}`: use generic, x86-64-v2/v3/v4, apple-m1, neoverse-n1, or cortex-a72"
            )),
        }
    }

    pub fn spelling(self) -> &'static str {
        match self {
            Self::Generic => "generic",
            Self::X86_64V2 => "x86-64-v2",
            Self::X86_64V3 => "x86-64-v3",
            Self::X86_64V4 => "x86-64-v4",
            Self::AppleM1 => "apple-m1",
            Self::NeoverseN1 => "neoverse-n1",
            Self::CortexA72 => "cortex-a72",
        }
    }

    /// Check the *destination* processor, independently of the compiler's host.
    pub fn check(self, arch: Arch) -> Result<(), String> {
        let supported = match self {
            Self::Generic => true,
            Self::X86_64V2 | Self::X86_64V3 | Self::X86_64V4 => arch == Arch::X86_64,
            Self::AppleM1 | Self::NeoverseN1 | Self::CortexA72 => arch == Arch::Aarch64,
        };
        if supported {
            Ok(())
        } else {
            Err(format!(
                "target CPU `{}` is not compatible with {arch:?}; `generic` works on every target",
                self.spelling()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baselines_are_explicit_and_never_come_from_the_build_machine() {
        for arch in [Arch::X86_64, Arch::Aarch64, Arch::Wasm32] {
            assert!(CpuBaseline::default().check(arch).is_ok());
            for (cpu, target) in [
                ("x86-64-v2", Arch::X86_64),
                ("x86-64-v3", Arch::X86_64),
                ("x86-64-v4", Arch::X86_64),
                ("apple-m1", Arch::Aarch64),
                ("neoverse-n1", Arch::Aarch64),
                ("cortex-a72", Arch::Aarch64),
            ] {
                let baseline = CpuBaseline::parse(cpu).unwrap();
                assert_eq!(baseline.spelling(), cpu);
                assert_eq!(baseline.check(arch).is_ok(), arch == target);
            }
        }
        assert!(CpuBaseline::parse("native").is_err());
        assert!(CpuBaseline::parse("apple-M1").is_err());
    }
}
