//! Decode the isolated executable's binary counter frame without interpreting ordinary stderr as text.
use carrot_codegen::perf_metrics::{PREFIX, SUFFIX};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Limits {
    pub allocs: Option<u64>,
    pub bytes: Option<u64>,
    pub copies: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Metrics {
    pub allocs: u64,
    pub bytes: u64,
    pub copies: u64,
    /// User instructions on the probe thread, when the kernel scheduled a hardware counter.
    pub instructions: Option<u64>,
}

impl std::fmt::Display for Metrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} heap allocations, {} requested bytes, {} buffer copies", self.allocs, self.bytes, self.copies)?;
        if let Some(n) = self.instructions {
            write!(f, ", {n} retired instructions")?;
        }
        Ok(())
    }
}
impl Metrics {
    fn pairs(self, old: Self) -> Vec<(&'static str, u64, u64)> {
        let mut pairs = vec![
            ("heap allocations", old.allocs, self.allocs),
            ("requested heap bytes", old.bytes, self.bytes),
            ("buffer copies", old.copies, self.copies),
        ];
        if let (Some(a), Some(b)) = (old.instructions, self.instructions) {
            pairs.push(("retired instructions", a, b));
        }
        pairs
    }
    /// Report decreases too; absence or lack of a PMU reading is never compared as a zero.
    pub fn changes(self, old: Self) -> Vec<String> {
        self.pairs(old)
            .into_iter()
            .filter(|(_, a, b)| a != b)
            .map(|(name, a, b)| format!("{name}: {a} -> {b}"))
            .collect()
    }
    /// Counts are discrete, not timing samples. A zero baseline turning nonzero is always a regression.
    pub fn regressions(self, old: Self, limit: f64) -> Option<String> {
        let exceeded = self
            .pairs(old)
            .into_iter()
            .filter(|(_, a, b)| b > a && (*a == 0 || (*b - *a) as f64 * 100.0 > (*a as f64) * limit))
            .map(|(name, a, b)| format!("{name}: {a} -> {b}"))
            .collect::<Vec<_>>();
        (!exceeded.is_empty()).then(|| format!("operation counts regressed over the baseline: {}", exceeded.join("; ")))
    }
}
impl Limits {
    pub fn applies(self) -> bool {
        self.allocs.is_some() || self.bytes.is_some() || self.copies.is_some()
    }
    pub fn failure(self, actual: Option<Metrics>) -> Option<String> {
        if !self.applies() {
            return None;
        }
        let Some(m) = actual else {
            return Some("performance budget unavailable: test or bench did not return counters".into());
        };
        let violations = [
            ("heap allocations", m.allocs, self.allocs),
            ("requested heap bytes", m.bytes, self.bytes),
            ("buffer copies", m.copies, self.copies),
        ]
        .into_iter()
        .filter_map(|(name, n, limit)| limit.filter(|max| n > *max).map(|max| format!("{name}: {n} (maximum {max})")))
        .collect::<Vec<_>>();
        (!violations.is_empty()).then(|| format!("performance budget exceeded: {}", violations.join("; ")))
    }
}

pub(crate) fn json(m: Option<Metrics>) -> String {
    let v = |n: Option<u64>| n.map_or_else(|| "null".to_owned(), |x| x.to_string());
    format!(
        "{{\"heap_allocs\":{},\"heap_bytes\":{},\"buffer_copies\":{},\"retired_instructions\":{}}}",
        v(m.map(|x| x.allocs)),
        v(m.map(|x| x.bytes)),
        v(m.map(|x| x.copies)),
        v(m.and_then(|x| x.instructions))
    )
}

pub(crate) fn take(stderr: &mut Vec<u8>) -> Option<Metrics> {
    let mut frames = stderr.windows(64).enumerate().filter(|(_, s)| s.starts_with(PREFIX) && s.ends_with(SUFFIX));
    let (at, frame) = frames.next()?;
    if frames.next().is_some() {
        return None;
    }
    let v = |n: usize| u64::from_le_bytes(frame[16 + n * 8..24 + n * 8].try_into().expect("fixed frame"));
    let instructions = match v(3) {
        0 => None,
        1 => Some(v(4)),
        _ => return None,
    };
    let metrics = Metrics { allocs: v(0), bytes: v(1), copies: v(2), instructions };
    stderr.drain(at..at + 64);
    Some(metrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames_are_binary_complete_and_unique() {
        let mut frame = PREFIX.to_vec();
        for n in [2u64, 13, 1, 1, 0] {
            frame.extend(n.to_le_bytes());
        }
        frame.extend(SUFFIX);
        let mut bytes = [b"a\xff".as_slice(), &frame, b"z"].concat();
        let m = take(&mut bytes).unwrap();
        assert_eq!(bytes, b"a\xffz");
        assert_eq!(m, Metrics { allocs: 2, bytes: 13, copies: 1, instructions: Some(0) });
        assert!(take(&mut [frame.clone(), frame].concat()).is_none());
        assert!(take(&mut b"0".to_vec()).is_none());
        assert_eq!(Limits { allocs: Some(2), ..Default::default() }.failure(Some(m)), None);
        assert!(Limits { bytes: Some(12), ..Default::default() }.failure(Some(m)).unwrap().contains("13 (maximum 12)"));
        let unavailable = Metrics { instructions: None, ..m };
        assert_eq!(unavailable.changes(m), Vec::<String>::new());
        assert_eq!(m.regressions(unavailable, 0.0), None);
        let more = Metrics { instructions: Some(3), ..m };
        assert!(more.regressions(m, 99999.0).unwrap().contains("retired instructions: 0 -> 3"));
        assert_eq!(more.changes(m), vec!["retired instructions: 0 -> 3"]);
        assert!(json(None).contains("\"heap_allocs\":null"));
    }
}
