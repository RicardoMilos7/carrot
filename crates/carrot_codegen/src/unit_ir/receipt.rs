//! Small, versioned receipts connect an exact unit-TIR key, an ordinary TG11 object key,
//! the emitted object's bytes, and outputs a linked executable must return to the driver.
//! A lookup never interprets a name supplied by the file as a path.
use super::{Key, canonical_object_key, object_receipt};
use crate::{ObjectCache, partition::UnitInfo};
use carrot_sha256::Sha256;
use std::io::Read;
use std::path::Path;

pub(super) const MAGIC: &[u8; 8] = b"CTIRINFO";
pub(crate) const MAX_BYTES: usize = 256 << 10;
const MAX_ROWS: usize = 16_384;
const MAX_OBJECT: u64 = 128 << 20;

pub(crate) struct Receipt {
    pub(crate) original: String,
    len: u64,
    digest: Key,
    pub(crate) info: UnitInfo,
}

pub(crate) enum Fetch {
    Hit,
    Missing,
    Damaged,
}

// A project-local object may have been interrupted or edited independently of the IR slot.
// Hash the actual staged output before using it. Never read more than MAX_OBJECT bytes.
fn fingerprint(path: &Path) -> Option<(u64, Key)> {
    let m = path.symlink_metadata().ok()?;
    if !m.is_file() || m.len() == 0 || m.len() > MAX_OBJECT {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut read = file.take(m.len().checked_add(1)?);
    let mut buf = [0u8; 32 << 10];
    let (mut h, mut len) = (Sha256::new(), 0u64);
    loop {
        let n = read.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        len += n as u64;
        h.update(&buf[..n]);
    }
    (len == m.len()).then(|| (len, h.finish()))
}

impl Receipt {
    pub(crate) fn fetch(&self, cache: &ObjectCache, output: &Path) -> Fetch {
        // Check the size before copying. The cache's own copy/store remains authoritative
        // about platform suffixes; inspect only this already-canonical hexadecimal key.
        let ext = output.extension().and_then(|e| e.to_str()).unwrap_or("o");
        let p = cache.dir.join(format!("{}.{ext}", self.original));
        let Ok(m) = p.symlink_metadata() else { return Fetch::Missing };
        if !m.is_file() || m.len() != self.len {
            return Fetch::Damaged;
        }
        if !cache.fetch(&self.original, output) {
            return Fetch::Missing;
        }
        if fingerprint(output) == Some((self.len, self.digest)) { Fetch::Hit } else { Fetch::Damaged }
    }
}

fn parse(mut b: &[u8], functions: usize) -> Option<Receipt> {
    fn number(b: &mut &[u8]) -> Option<usize> {
        let (head, rest) = b.split_at_checked(4)?;
        *b = rest;
        Some(u32::from_le_bytes(head.try_into().ok()?) as usize)
    }
    fn strings(b: &mut &[u8]) -> Option<Vec<String>> {
        let n = number(b)?;
        if n > MAX_ROWS || n > b.len() / 4 {
            return None;
        }
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let len = number(b)?;
            let (s, rest) = b.split_at_checked(len)?;
            *b = rest;
            out.push(std::str::from_utf8(s).ok()?.to_owned());
        }
        Some(out)
    }
    let (key, rest) = b.split_at_checked(64)?;
    let original = canonical_object_key(key)?.to_string();
    let (size, rest) = rest.split_at_checked(8)?;
    let len = u64::from_le_bytes(size.try_into().ok()?);
    if len == 0 || len > MAX_OBJECT {
        return None;
    }
    let (hash, rest) = rest.split_at_checked(32)?;
    let digest: Key = hash.try_into().ok()?;
    let (flag, rest) = rest.split_first()?;
    let runs_tasks = match flag {
        0 => false,
        1 => true,
        _ => return None,
    };
    b = rest;
    let library_copies = number(&mut b)?;
    let n = number(&mut b)?;
    if n > MAX_ROWS || n > functions || n > b.len() / 4 || library_copies > n {
        return None;
    }
    let mut compiled = Vec::with_capacity(n);
    for _ in 0..n {
        let id = number(&mut b)?;
        if id >= functions {
            return None;
        }
        compiled.push(id);
    }
    let library_functions = strings(&mut b)?;
    let library_needs = strings(&mut b)?;
    b.is_empty().then_some(Receipt {
        original,
        len,
        digest,
        info: UnitInfo { compiled, runs_tasks, library_copies, library_functions, library_needs, ..Default::default() },
    })
}

pub(crate) fn load(c: &ObjectCache, index: usize, key: &Key, functions: usize, cap: usize) -> Option<Receipt> {
    parse(&crate::cache_record::read(&object_receipt(c, index), MAGIC, cap.min(MAX_BYTES), key)?, functions)
}

pub(crate) fn store(
    c: &ObjectCache,
    index: usize,
    key: &Key,
    original: &str,
    path: &Path,
    info: &UnitInfo,
    cap: usize,
) {
    let cap = cap.min(MAX_BYTES);
    if canonical_object_key(original.as_bytes()).is_none()
        || info.compiled.len() > MAX_ROWS
        || info.library_functions.len() > MAX_ROWS
        || info.library_needs.len() > MAX_ROWS
        || info.library_copies > info.compiled.len()
        || info.compiled.iter().any(|&i| i > u32::MAX as usize)
    {
        return;
    }
    let Some(required) = info
        .library_functions
        .iter()
        .chain(&info.library_needs)
        .try_fold(121 + info.compiled.len() * 4, |n, s| n.checked_add(4)?.checked_add(s.len()))
    else {
        return;
    };
    if required > cap {
        return;
    }
    let Some((len, digest)) = fingerprint(path) else {
        return;
    };
    let mut b = Vec::with_capacity(required);
    b.extend_from_slice(original.as_bytes());
    b.extend_from_slice(&len.to_le_bytes());
    b.extend_from_slice(&digest);
    b.push(info.runs_tasks as u8);
    b.extend_from_slice(&(info.library_copies as u32).to_le_bytes());
    b.extend_from_slice(&(info.compiled.len() as u32).to_le_bytes());
    for id in &info.compiled {
        b.extend_from_slice(&(*id as u32).to_le_bytes());
    }
    for items in [&info.library_functions, &info.library_needs] {
        b.extend_from_slice(&(items.len() as u32).to_le_bytes());
        for n in items {
            b.extend_from_slice(&(n.len() as u32).to_le_bytes());
            b.extend_from_slice(n.as_bytes());
        }
    }
    debug_assert_eq!(b.len(), required);
    crate::cache_record::write(&object_receipt(c, index), MAGIC, cap, key, &b);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_object_and_bounded_auxiliary_outputs_round_trip_or_miss() {
        let c = ObjectCache {
            dir: std::env::temp_dir().join(format!("carrot-unit-ir-receipt-test-{}", std::process::id())),
            identity: "compiler".into(),
        };
        std::fs::create_dir_all(&c.dir).unwrap();
        let k = [47; 32];
        let object = "a".repeat(64);
        let output = c.dir.join("program.o");
        std::fs::write(&output, b"object").unwrap();
        let info = UnitInfo {
            compiled: vec![1, 3],
            library_functions: vec!["a".into()],
            library_needs: vec!["std.b".into()],
            library_copies: 1,
            runs_tasks: true,
            ..Default::default()
        };
        store(&c, 1, &k, &object, &output, &info, MAX_BYTES);
        let got = load(&c, 1, &k, 5, MAX_BYTES).unwrap();
        assert_eq!(got.info.compiled, [1, 3]);
        assert_eq!(got.info.library_functions, ["a"]);
        assert_eq!(got.info.library_needs, ["std.b"]);
        assert!(got.info.runs_tasks);
        assert_eq!(got.info.library_copies, 1);
        assert!(load(&c, 1, &k, 3, MAX_BYTES).is_none());
        assert!(matches!(got.fetch(&c, &output), Fetch::Missing));
        let p = c.dir.join(format!("{object}.o"));
        std::fs::write(&p, b"object").unwrap();
        assert!(matches!(got.fetch(&c, &output), Fetch::Hit));
        std::fs::write(&p, b"broken").unwrap();
        assert!(matches!(got.fetch(&c, &output), Fetch::Damaged));
        std::fs::write(&p, b"obj").unwrap();
        assert!(matches!(got.fetch(&c, &output), Fetch::Damaged));
        assert!(load(&c, 1, &[46; 32], 5, MAX_BYTES).is_none());
        let record = super::super::object_receipt(&c, 1);
        let mut body = crate::cache_record::read(&record, MAGIC, MAX_BYTES, &k).unwrap();
        body[0] = b'/';
        assert!(parse(&body, 5).is_none());
        body[0] = b'a';
        body.push(0);
        assert!(parse(&body, 5).is_none());
        body.truncate(109);
        assert!(parse(&body, 5).is_none());
        let _ = std::fs::remove_dir_all(&c.dir);
    }
}
