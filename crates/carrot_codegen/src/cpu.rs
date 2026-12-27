//! Reproducible whole-program ISA baselines. Never ask LLVM to silently accept an
//! unknown CPU (it warns and falls back), and never infer host features for a cross target.

use carrot_tir::target::Arch;

/// A named minimum CPU and any additional instructions promised on **every**
/// deployment CPU. Both parts are destination properties, never host discoveries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuBaseline {
    processor: Processor,
    features: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Processor {
    #[default]
    Generic,
    X86_64V2,
    X86_64V3,
    X86_64V4,
    AppleM1,
    NeoverseN1,
    CortexA72,
}

// Keep the small allowlist explicit: LLVM generally warns and *ignores* an unknown
// feature. A typo in a deployment contract must instead be an error. The index is
// used only inside this process; on-disk keys use canonical feature names.
const FEATURES: &[(&str, &[Arch])] = &[
    ("aes", &[Arch::X86_64, Arch::Aarch64]),
    ("avx2", &[Arch::X86_64]),
    ("avx512f", &[Arch::X86_64]),
    ("crc", &[Arch::Aarch64]),
    ("crc32", &[Arch::X86_64]),
    ("neon", &[Arch::Aarch64]),
    ("pclmul", &[Arch::X86_64]),
    ("sha", &[Arch::X86_64]),
    ("sha2", &[Arch::Aarch64]),
    ("simd128", &[Arch::Wasm32]),
    ("sse4.1", &[Arch::X86_64]),
    ("sse4.2", &[Arch::X86_64]),
];

impl CpuBaseline {
    pub const GENERIC: Self = Self { processor: Processor::Generic, features: 0 };

    pub fn parse(name: &str) -> Result<Self, String> {
        Self::GENERIC.with_processor(name)
    }

    /// Setting the CPU must not erase a preceding or inherited feature field.
    pub fn with_processor(mut self, name: &str) -> Result<Self, String> {
        self.processor = match name {
            "generic" => Processor::Generic,
            "x86-64-v2" => Processor::X86_64V2,
            "x86-64-v3" => Processor::X86_64V3,
            "x86-64-v4" => Processor::X86_64V4,
            "apple-m1" => Processor::AppleM1,
            "neoverse-n1" => Processor::NeoverseN1,
            "cortex-a72" => Processor::CortexA72,
            _ => {
                return Err(format!(
                    "unknown target CPU `{name}`: use generic, x86-64-v2/v3/v4, apple-m1, neoverse-n1, or cortex-a72"
                ));
            }
        };
        Ok(self)
    }

    /// An empty list clears inherited additions. Positive-only promises keep feature
    /// implications well defined and cannot silently turn off CPU-specific ABI features.
    pub fn with_features(mut self, value: &str) -> Result<Self, String> {
        self.features = 0;
        if !value.trim().is_empty() {
            for word in value.split(',') {
                let name = word.trim().strip_prefix('+').unwrap_or(word.trim());
                let Some(i) = FEATURES.iter().position(|(f, _)| *f == name) else {
                    return Err(format!(
                        "unknown target feature `{name}`: use a comma-separated list of supported additional instructions"
                    ));
                };
                if self.features & (1 << i) != 0 {
                    return Err(format!("duplicate target feature `{name}`"));
                }
                self.features |= 1 << i;
            }
        }
        Ok(self)
    }

    pub fn spelling(self) -> &'static str {
        match self.processor {
            Processor::Generic => "generic",
            Processor::X86_64V2 => "x86-64-v2",
            Processor::X86_64V3 => "x86-64-v3",
            Processor::X86_64V4 => "x86-64-v4",
            Processor::AppleM1 => "apple-m1",
            Processor::NeoverseN1 => "neoverse-n1",
            Processor::CortexA72 => "cortex-a72",
        }
    }

    fn set_features(self) -> impl Iterator<Item = &'static (&'static str, &'static [Arch])> {
        FEATURES.iter().enumerate().filter_map(move |(i, f)| (self.features & (1 << i) != 0).then_some(f))
    }

    /// Positive features in LLVM attribute spelling; order never depends on the manifest.
    pub fn llvm_features(self) -> String {
        self.set_features().map(|(f, _)| format!("+{f}")).collect::<Vec<_>>().join(",")
    }

    /// Cache identity. The empty-feature case keeps previous baseline keys unchanged.
    pub fn cache_key(self) -> String {
        let mut key = self.spelling().to_owned();
        if self.features != 0 {
            key.push(':');
            key.push_str(&self.llvm_features());
        }
        key
    }

    /// A lower bound on the instructions permitted on *any* core of this deployment.
    pub(crate) fn guarantees_x86(self, feature: &str) -> bool {
        let explicit = |f: &str| self.set_features().any(|(name, _)| *name == f);
        let v2 = matches!(self.processor, Processor::X86_64V2 | Processor::X86_64V3 | Processor::X86_64V4);
        let v3 = matches!(self.processor, Processor::X86_64V3 | Processor::X86_64V4);
        match feature {
            "sse4.1" => v2 || explicit("sse4.1") || explicit("sse4.2"),
            "sse4.2" => v2 || explicit("sse4.2"),
            "crc32" => v2 || explicit("sse4.2") || explicit("crc32"),
            "avx2" => v3 || explicit("avx2"),
            _ => explicit(feature),
        }
    }

    /// Check the *destination* processor, independently of the compiler's host.
    pub fn check(self, arch: Arch) -> Result<(), String> {
        let supported = match self.processor {
            Processor::Generic => true,
            Processor::X86_64V2 | Processor::X86_64V3 | Processor::X86_64V4 => arch == Arch::X86_64,
            Processor::AppleM1 | Processor::NeoverseN1 | Processor::CortexA72 => arch == Arch::Aarch64,
        };
        if !supported {
            return Err(format!(
                "target CPU `{}` is not compatible with {arch:?}; `generic` works on every target",
                self.spelling()
            ));
        }
        if let Some((name, _)) = self.set_features().find(|(_, arches)| !arches.contains(&arch)) {
            return Err(format!("target feature `{name}` is not compatible with {arch:?}"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn feature_contract_is_canonical_and_destination_specific() {
        let generic = CpuBaseline::default();
        for bad in ["guess-my-host", "-avx2", "avx2,", "+", "aes,+aes"] {
            assert!(generic.with_features(bad).is_err(), "{bad}");
        }
        let x86 = generic.with_features("sha,+sse4.1,pclmul").unwrap();
        assert_eq!(x86.llvm_features(), "+pclmul,+sha,+sse4.1");
        assert_eq!(x86.cache_key(), generic.with_features("sse4.1,pclmul,sha").unwrap().cache_key());
        assert_ne!(x86.cache_key(), generic.cache_key());
        assert!(x86.check(Arch::X86_64).is_ok());
        assert!(x86.check(Arch::Aarch64).is_err());
        assert_eq!(generic.with_features("simd128").unwrap().check(Arch::Wasm32), Ok(()));
        assert!(generic.with_features("avx2").unwrap().check(Arch::Wasm32).is_err());
        let fleet = x86.with_processor("x86-64-v3").unwrap();
        assert!(fleet.guarantees_x86("sse4.2"));
        assert!(fleet.guarantees_x86("sha"));
        let inherited = fleet.with_features("").unwrap();
        assert!(inherited.guarantees_x86("avx2"));
        assert!(!inherited.guarantees_x86("sha"));
        assert!(!inherited.guarantees_x86("pclmul"));
    }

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
