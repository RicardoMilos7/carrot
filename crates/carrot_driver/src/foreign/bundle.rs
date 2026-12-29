//! One explicit locked build may install verified foreign resources beside its executable.
//! The regular build, passive resolver, editor, and generated program never copy or download packages.
use super::{cache_dir, digest, read_bounded};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};

static OUTPUT: OnceLock<PathBuf> = OnceLock::new();
const LIMIT: usize = 512 * 1024 * 1024;

pub(crate) fn configure(exe: &Path) -> Result<(), String> {
    let exe = std::path::absolute(exe).map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("foreign bundle executable must have a parent")?;
    fs::create_dir_all(dir).map_err(|e| format!("creating output directory {}: {e}", dir.display()))?;
    OUTPUT.set(dir.into()).map_err(|_| "foreign bundle already configured".into())
}

pub(super) fn enabled() -> bool {
    OUTPUT.get().is_some()
}

fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.chars().any(|c| c.is_control() || matches!(c, '\\' | ':'))
        && path.split('/').all(|c| !c.is_empty() && c != "." && c != ".." && c.len() <= 255)
}

/// Reject non-directory ancestors and symlink leaves even when the bytes at their target would match.
fn plain(root: &Path, path: &str) -> Result<PathBuf, String> {
    let mut at = root.to_path_buf();
    for parent in path.split('/').take(path.split('/').count() - 1) {
        at.push(parent);
        if !fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return Err(format!("invalid foreign bundle directory {}", at.display()));
        }
    }
    at.push(path.rsplit('/').next().unwrap());
    Ok(at)
}

fn verify(target: &Path, expected: &BTreeMap<String, String>) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    let mut dirs = vec![(target.to_owned(), String::new())];
    let mut budget = LIMIT;
    while let Some((directory, prefix)) = dirs.pop() {
        if !fs::symlink_metadata(&directory).is_ok_and(|m| m.is_dir()) {
            return Err(format!("invalid foreign bundle directory {}", directory.display()));
        }
        for e in fs::read_dir(&directory).map_err(|e| e.to_string())? {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name().into_string().map_err(|_| "non-UTF8 foreign bundle file")?;
            let rel = format!("{prefix}{name}");
            let k = e.file_type().map_err(|e| e.to_string())?;
            if k.is_dir() {
                let p = format!("{rel}/");
                if expected.range(p.clone()..).next().is_none_or(|(key, _)| !key.starts_with(&p)) {
                    return Err(format!("unexpected directory in foreign bundle: {rel}"));
                }
                dirs.push((e.path(), p));
            } else {
                let hash = expected.get(&rel).ok_or_else(|| format!("unexpected foreign bundle file: {rel}"))?;
                let data = read_bounded(&e.path(), budget)?;
                budget -= data.len();
                if digest(&data) != *hash {
                    return Err(format!("foreign bundle digest mismatch for {rel}"));
                }
                seen.insert(rel);
            }
        }
    }
    if seen.len() != expected.len() {
        return Err(format!("missing assets in foreign bundle {}", target.display()));
    }
    Ok(())
}

/// 'expected' is calculated exclusively from locked archive bytes and the compiler's own adapter.
pub(super) fn stage(id: &str, source: &Path, expected: &BTreeMap<String, String>) -> Result<(), String> {
    let output = OUTPUT.get().ok_or("foreign bundle staging was not requested")?;
    stage_into(output, id, source, expected)
}

fn stage_into(output: &Path, id: &str, source: &Path, expected: &BTreeMap<String, String>) -> Result<(), String> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    if id.len() > 160
        || id.is_empty()
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        || expected.is_empty()
        || expected.len() > 65536
        || !expected.keys().all(|k| relative(k))
    {
        return Err("invalid or oversized native foreign bundle manifest".into());
    }
    let root = cache_dir(output, Path::new("carrot.foreign"))?;
    let dest = root.join(id);
    match fs::symlink_metadata(&dest) {
        Ok(_) => return verify(&dest, expected),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    let tmp = root.join(format!(".stage-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&tmp).map_err(|e| format!("creating temporary foreign bundle: {e}"))?;
    let result = (|| {
        let mut budget = LIMIT;
        for (rel, hash) in expected {
            let src = plain(source, rel)?;
            let bytes = read_bounded(&src, budget)?;
            budget -= bytes.len();
            if digest(&bytes) != *hash {
                return Err(format!("locked foreign payload mismatch: {rel}"));
            }
            let target = Path::new(rel);
            let dir = cache_dir(&tmp, target.parent().unwrap())?;
            fs::write(dir.join(target.file_name().unwrap()), bytes).map_err(|e| e.to_string())?;
        }
        match fs::rename(&tmp, &dest) {
            Ok(()) => Ok(()),
            Err(_) if dest.exists() => verify(&dest, expected),
            Err(e) => Err(format!("publishing native foreign bundle: {e}")),
        }
    })();
    // Only the scratch directory created above by this invocation, never an existing destination.
    if tmp.exists() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_escape_tampering_and_unlisted_resources_without_mutating_the_output() {
        let temp = crate::TempDir::new().unwrap();
        let base = &temp.path;
        let src = base.join("cache");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("main.js"), b"good").unwrap();
        let expected = BTreeMap::from([("main.js".into(), digest(b"good"))]);
        let id = "npm-fixture";
        let target = base.join("carrot.foreign").join(id);
        stage_into(base, id, &src, &expected).unwrap();
        assert_eq!(fs::read(target.join("main.js")).unwrap(), b"good");
        stage_into(base, id, &src, &expected).unwrap();
        fs::write(target.join("extra"), b"stop").unwrap();
        assert!(stage_into(base, id, &src, &expected).unwrap_err().contains("unexpected"));
        assert!(target.join("extra").is_file());
        assert!(stage_into(base, "npm-new", &src, &BTreeMap::from([("main.js".into(), digest(b"forged"))])).is_err());
        assert!(!base.join("carrot.foreign/npm-new").exists());
        for path in ["../outside", "a/../outside", "/absolute", "a//b", "a\\b", "C:win", "file/"] {
            assert!(!relative(path));
        }
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_in_verified_resource_source_and_destination() {
        use std::os::unix::fs::symlink;
        let temp = crate::TempDir::new().unwrap();
        let base = &temp.path;
        let src = base.join("cache");
        fs::create_dir(&src).unwrap();
        fs::write(base.join("real"), b"ok").unwrap();
        symlink(base.join("real"), src.join("entry")).unwrap();
        let files = BTreeMap::from([("entry".into(), digest(b"ok"))]);
        assert!(stage_into(base, "npm-test", &src, &files).is_err());
        fs::remove_file(src.join("entry")).unwrap();
        fs::write(src.join("entry"), b"ok").unwrap();
        stage_into(base, "npm-test", &src, &files).unwrap();
        let target = base.join("carrot.foreign/npm-test/entry");
        fs::remove_file(&target).unwrap();
        symlink(base.join("real"), target).unwrap();
        assert!(stage_into(base, "npm-test", &src, &files).is_err());
    }
}
