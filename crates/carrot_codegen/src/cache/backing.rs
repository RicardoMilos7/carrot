//! Verified per-user backing objects for dependency archive members. An object crosses project
//! boundaries only when its input key and payload digest both match. This is a regenerable cache,
//! not a trust or signing mechanism. Shipped archive manifests are verified separately.

use carrot_sha256::Sha256;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"CTMEM01\0";
const KEY_BYTES: usize = 64;
const HEADER: u64 = (8 + KEY_BYTES + 32) as u64;
/// Oversized members compile normally without being cached. Each ordinary CA is at most 64 members.
const LIMIT: u64 = 8 * 1024 * 1024;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

fn copy_hashed(input: &mut File, output: &mut File, len: u64) -> io::Result<[u8; 32]> {
    let mut sha = Sha256::new();
    let mut count = 0;
    let mut buf = [0; 32 * 1024];
    loop {
        let n = match input.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > len {
            return Err(io::Error::other("archive member grew"));
        }
        sha.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    if count != len {
        return Err(io::Error::other("truncated archive member"));
    }
    Ok(sha.finish())
}

pub(super) fn fetch(path: &Path, key: &str, to: &Path) -> bool {
    let read = || -> io::Result<bool> {
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || !(HEADER + 1..=HEADER + LIMIT).contains(&meta.len()) {
            return Ok(false);
        }
        let mut input = File::open(path)?;
        let mut header = [0; HEADER as usize];
        input.read_exact(&mut header)?;
        if &header[..8] != MAGIC || &header[8..8 + KEY_BYTES] != key.as_bytes() {
            return Ok(false);
        }
        // `to` is this build's private temporary object. A bad envelope never reaches the linker.
        let mut out = File::create(to)?;
        let digest = copy_hashed(&mut input, &mut out, meta.len() - HEADER)?;
        Ok(header[8 + KEY_BYTES..] == digest)
    };
    let hit = read().unwrap_or(false);
    if !hit {
        let _ = std::fs::remove_file(to);
    }
    hit
}

pub(super) fn store(path: &Path, key: &str, from: &Path) {
    let Some(dir) = path.parent() else { return };
    if key.len() != KEY_BYTES || std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let temp = dir.join(format!("{key}.tmp-{}-{}", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
    let write = || -> io::Result<()> {
        let mut input = File::open(from)?;
        let meta = input.metadata()?;
        if !meta.is_file() || !(1..=LIMIT).contains(&meta.len()) {
            return Ok(());
        }
        let mut out = OpenOptions::new().create_new(true).write(true).open(&temp)?;
        out.write_all(MAGIC)?;
        out.write_all(key.as_bytes())?;
        out.write_all(&[0; 32])?;
        let digest = copy_hashed(&mut input, &mut out, meta.len())?;
        out.seek(SeekFrom::Start(HEADER - 32))?;
        out.write_all(&digest)?;
        drop(out);
        std::fs::rename(&temp, path)
    };
    if write().is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}
