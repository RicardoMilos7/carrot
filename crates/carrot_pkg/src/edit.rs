//! Optimistic publication for dependency edits. Never hold the writer guard over Git or graph resolution.
use carrot_query::lockfile::{self, Lockfile};
use carrot_query::workspace;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Temporary {
    fn stage(path: &Path, text: &str) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)
            .map_err(|e| format!("cannot stage {}: {e}", path.display()))?;
        let staged = Self(tmp);
        if let Ok(meta) = path.metadata() {
            f.set_permissions(meta.permissions())
                .map_err(|e| format!("cannot preserve permissions for {}: {e}", path.display()))?;
        }
        f.write_all(text.as_bytes())
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("cannot stage {}: {e}", path.display()))?;
        Ok(staged)
    }

    fn publish(self, path: &Path) -> Result<(), String> {
        fs::rename(&self.0, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
    }
}

fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => Err(format!("cannot replace non-regular file {}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        _ => fs::read_to_string(path).map(Some).map_err(|e| format!("cannot read {}: {e}", path.display())),
    }
}

fn verify(path: &Path, expected: Option<&str>) -> Result<(), String> {
    if read(path)?.as_deref() != expected {
        return Err(format!(
            "{} changed during dependency resolution; review the new file before retrying",
            path.display()
        ));
    }
    Ok(())
}

pub(crate) struct Edit {
    manifest: PathBuf,
    lock: PathBuf,
    pub text: String,
    pins: Option<String>,
}

impl Edit {
    pub fn capture(dir: &Path) -> Result<Self, String> {
        let manifest = dir.join("carrot.toml");
        let text = read(&manifest)?.ok_or_else(|| format!("cannot read {}: file missing", manifest.display()))?;
        let lock = workspace::lock_dir(dir)?.join(lockfile::FILE_NAME);
        let pins = read(&lock)?;
        Ok(Self { manifest, lock, text, pins })
    }

    pub fn existing(&self) -> Result<Option<Lockfile>, String> {
        self.pins.as_deref().map(lockfile::parse).transpose().map_err(|e| format!("{}: {e}", self.lock.display()))
    }

    pub fn publish(&self, manifest: Option<&str>, lock: Option<&Lockfile>) -> Result<(), String> {
        let new_manifest = manifest.map(|s| Temporary::stage(&self.manifest, s)).transpose()?;
        let new_lock = lock.map(|l| Temporary::stage(&self.lock, &l.render())).transpose()?;
        let guard = self.lock.with_file_name(".carrot-edit.lock");
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&guard)
            .map_err(|e| format!("cannot acquire package edit guard {}: {e}", guard.display()))?;
        let _guard = Temporary(guard);
        drop(file);
        verify(&self.lock, self.pins.as_deref())?;
        verify(&self.manifest, Some(&self.text))?;
        if let Some(staged) = new_manifest {
            staged.publish(&self.manifest)?;
        }
        if let Some(staged) = new_lock {
            let result = verify(&self.lock, self.pins.as_deref()).and_then(|_| staged.publish(&self.lock));
            if let Err(error) = result {
                if let Some(candidate) = manifest {
                    let rollback = Temporary::stage(&self.manifest, &self.text).and_then(|original| {
                        verify(&self.manifest, Some(candidate))?;
                        original.publish(&self.manifest)
                    });
                    return match rollback {
                        Ok(()) => Err(format!("{error}; restored the original carrot.toml")),
                        Err(e) => Err(format!(
                            "{error}; carrot.toml was published and rollback failed: {e}; review both files"
                        )),
                    };
                }
                return Err(error);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concurrent_manifest_and_lock_edits_are_preserved() {
        let dir = std::env::temp_dir().join(format!("carrot-edit-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let manifest = dir.join("carrot.toml");
        let lock = dir.join("carrot.lock");
        fs::write(&manifest, "[package]\nname = \"app\"\nversion = \"1.0.0\"\nedition = \"2027\"\n").unwrap();
        let wanted = Lockfile { packages: vec![] };
        for path in [&manifest, &lock] {
            let edit = Edit::capture(&dir).unwrap();
            let saved = format!("{}# editor save\n", read(path).unwrap().unwrap_or_default());
            fs::write(path, &saved).unwrap();
            assert!(edit.publish(Some("candidate"), Some(&wanted)).unwrap_err().contains("changed"));
            assert_eq!(fs::read_to_string(path).unwrap(), saved);
        }
        let edit = Edit::capture(&dir).unwrap();
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        assert!(edit.publish(Some("candidate"), Some(&wanted)).is_err());
        assert_eq!(read(&manifest).unwrap().unwrap(), edit.text);
        fs::remove_dir(&lock).unwrap();
        fs::remove_file(&manifest).unwrap();
        fs::remove_dir(&dir).unwrap();
    }
}
