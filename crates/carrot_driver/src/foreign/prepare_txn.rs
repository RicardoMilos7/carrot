//! Publish project metadata only after every selected package has been prepared and verified.

use super::{Outcome, atomic_write, read_bounded};
use carrot_pkg::resolve::SyncPlan;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

pub(super) fn read_optional(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => read_bounded(path, limit).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("reading {}: {error}", path.display())),
    }
}

/// A change checked against the exact bytes observed while preparing a transaction.
pub(super) struct Change {
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    pub bound: usize,
}

impl Change {
    fn verify(&self) -> Result<(), String> {
        if read_optional(&self.path, self.bound)? != self.before {
            return Err(format!(
                "{} changed during foreign dependency preparation; retry the command",
                self.path.display()
            ));
        }
        Ok(())
    }

    fn apply(&self) -> Result<bool, String> {
        self.verify()?;
        let Some(after) = &self.after else { return Ok(false) };
        if self.before.as_ref() == Some(after) {
            return Ok(false);
        }
        atomic_write(&self.path, after)?;
        Ok(true)
    }

    fn rollback(&self) -> Result<(), String> {
        // Do not undo a concurrent edit. The serialization guard excludes other foreign preparers, not editors.
        if read_optional(&self.path, self.bound)? != self.after {
            return Err(format!("{} was changed by another process", self.path.display()));
        }
        if let Some(before) = &self.before {
            atomic_write(&self.path, before)
        } else {
            fs::remove_file(&self.path).map_err(|why| format!("removing {}: {why}", self.path.display()))
        }
    }

    fn byte_len(&self) -> usize {
        self.before.as_ref().map_or(0, Vec::len).saturating_add(self.after.as_ref().map_or(0, Vec::len))
    }
}

pub(super) struct Refresh {
    pub cache: PathBuf,
    pub targets: Vec<String>,
    pub manifest_sha256: String,
    pub previous_sha256: String,
    pub current_sha256: String,
}

pub(super) struct ProjectPlan {
    /// Hold the project's guard until the entire workspace transaction has concluded.
    pub _guard: File,
    pub files: [Change; 3],
    pub refresh: Refresh,
    pub outcome: Outcome,
}

impl ProjectPlan {
    pub fn byte_len(&self) -> usize {
        self.files.iter().map(Change::byte_len).sum()
    }
}

pub(super) fn publish(plans: Vec<ProjectPlan>, native: Option<SyncPlan>) -> Result<Outcome, String> {
    for plan in &plans {
        for file in &plan.files {
            file.verify()?;
        }
    }
    let mut applied = Vec::new();
    let result = (|| -> Result<(), String> {
        for plan in &plans {
            for file in &plan.files {
                if file.apply()? {
                    applied.push(file);
                }
            }
        }
        if let Some(native) = native {
            native.publish()?;
        }
        Ok(())
    })();
    if let Err(why) = result {
        let failures: Vec<String> = applied.into_iter().rev().filter_map(|file| file.rollback().err()).collect();
        return if failures.is_empty() {
            Err(why)
        } else {
            Err(format!("{why}; restoring earlier changes also failed: {}", failures.join("; ")))
        };
    }

    let mut outcome = Outcome::default();
    for plan in plans {
        let refresh = &plan.refresh;
        super::refresh_unchanged_indexes(
            &refresh.cache,
            &refresh.targets,
            &refresh.manifest_sha256,
            &refresh.previous_sha256,
            &refresh.current_sha256,
        );
        outcome.extend(plan.outcome);
    }
    Ok(outcome)
}
