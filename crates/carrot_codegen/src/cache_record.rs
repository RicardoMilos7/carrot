//! Integrity-checked, bounded cache receipts for optional compiler artifacts. A miss or
//! interrupted publication must never fail a build or expose partial bytes to the backend.
use carrot_sha256::Sha256;
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

pub(crate) fn read(path: &Path, magic: &[u8; 8], max_bytes: usize, key: &[u8; 32]) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    const HEADER: usize = 8 + 32 + 32;
    if !meta.is_file() || meta.len() <= HEADER as u64 || meta.len() > (HEADER + max_bytes) as u64 {
        return None;
    }
    let mut header = [0; HEADER];
    f.read_exact(&mut header).ok()?;
    if header[..8] != magic[..] || &header[8..40] != key {
        return None;
    }
    let mut b = Vec::with_capacity(meta.len() as usize - HEADER);
    f.take((max_bytes + 1) as u64).read_to_end(&mut b).ok()?;
    let mut h = Sha256::new();
    h.update(key);
    h.update(&b);
    (b.len() == meta.len() as usize - HEADER && h.finish()[..] == header[40..]).then_some(b)
}

pub(crate) fn write(name: &Path, magic: &[u8; 8], max_bytes: usize, key: &[u8; 32], b: &[u8]) {
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    let Some(parent) = name.parent() else { return };
    if b.is_empty() || b.len() > max_bytes || std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let tmp = name.with_extension(format!("tmp-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    let result = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        let mut h = Sha256::new();
        h.update(key);
        h.update(b);
        for part in [&magic[..], key, &h.finish(), b] {
            f.write_all(part)?;
        }
        drop(f);
        std::fs::rename(&tmp, name)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
}
