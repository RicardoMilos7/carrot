//! Explicit maintenance of the shared, disposable checked-library/compiled
//! archive store. It is not the package, registry, vendor, Git, or shipped SDK.

use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

// Older compilers already use this grace interval when they prune the
// library store. New native compilations also hold a shared file lease until
// linking is finished. Never shorten the grace for a manual prune.
const IN_USE: Duration = Duration::from_secs(60 * 60);
const LEASE: &str = ".archive-cache.lock";

/// Native compilation (including relink) retains archive paths until the
/// linker has consumed them. An explicit prune cannot run in that interval.
pub(crate) fn build_lease() -> Option<File> {
    let root = carrot_query::library::writable_cache_root()?;
    if protected(&root) {
        return None;
    }
    fs::create_dir_all(&root).ok()?;
    let root = root.canonicalize().ok()?;
    if protected(&root) {
        return None;
    }
    let file = open_lease(&root).ok()?;
    file.lock_shared().ok()?;
    Some(file)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Checked,
    Compiled,
}

#[derive(Default)]
struct Totals {
    checked_files: u64,
    checked_bytes: u64,
    compiled_files: u64,
    compiled_bytes: u64,
}

impl Totals {
    fn add(&mut self, kind: Kind, bytes: u64) {
        let (files, size) = match kind {
            Kind::Checked => (&mut self.checked_files, &mut self.checked_bytes),
            Kind::Compiled => (&mut self.compiled_files, &mut self.compiled_bytes),
        };
        *files = files.saturating_add(1);
        *size = size.saturating_add(bytes);
    }

    fn print(&self, label: &str) {
        println!(
            "{label}: {} checked snapshots ({} bytes), {} compiled artifacts ({} bytes)",
            self.checked_files, self.checked_bytes, self.compiled_files, self.compiled_bytes
        );
    }
}

/// Refuse any installation cache, even when CARROT_STD_CACHE_DIR explicitly
/// names it. A release supplies the `compiler` marker beside its archives.
fn protected(root: &Path) -> bool {
    if fs::symlink_metadata(root.join("compiler")).is_ok() {
        return true;
    }
    carrot_query::library::distribution_cache_root().is_some_and(|install| {
        let canonical = install.canonicalize().unwrap_or(install);
        root.starts_with(&canonical) || canonical.starts_with(root)
    })
}

fn open_lease(root: &Path) -> io::Result<File> {
    let path = root.join(LEASE);
    // Do not open a symlink, junction or other non-file in an overridden
    // cache. The lease is never truncated, unlinked or written to.
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_file()) {
        return Err(io::Error::other("archive cache lease is not a regular file"));
    }
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)
}

fn hex_len(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// A package name (which can itself contain dashes) followed by the
/// compiler-generated 16-digit content key.
fn library_stem(stem: &str) -> bool {
    stem.rsplit_once('-').is_some_and(|(package, key)| !package.is_empty() && hex_len(key, 16))
}

fn cache_kind(name: &str, place: Place) -> Option<Kind> {
    let (stem, ext) = name.rsplit_once('.')?;
    if stem.starts_with('.') {
        return None; // a staged writer's temporary name
    }
    match place {
        Place::Root if ext == "bstd" && stem.strip_prefix("std-").is_some_and(|s| hex_len(s, 16)) => {
            Some(Kind::Checked)
        }
        Place::Libraries if matches!(ext, "ctlib" | "bundle") && library_stem(stem) => Some(Kind::Checked),
        Place::Libraries if ext == "code" && library_stem(stem) => Some(Kind::Compiled),
        Place::Libraries
            if matches!(ext, "a" | "lib")
                && stem.rsplit_once('-').is_some_and(|(base, digest)| library_stem(base) && hex_len(digest, 8)) =>
        {
            Some(Kind::Compiled)
        }
        Place::Members if ext == "cobj" && hex_len(stem, 64) => Some(Kind::Compiled),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Place {
    Root,
    Libraries,
    Members,
}

fn regular_dir(path: &Path) -> bool {
    // A configured root may itself be a user-chosen symlink (it was resolved
    // above); below it, never follow a symlink or junction elsewhere.
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir()) && path.canonicalize().is_ok_and(|p| p == path)
}

struct Entry {
    path: PathBuf,
    kind: Kind,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl Entry {
    fn eligible(&self, now: SystemTime) -> bool {
        self.modified.and_then(|modified| now.duration_since(modified).ok()).is_some_and(|age| age > IN_USE)
    }

    fn still_same(&self, now: SystemTime) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|m| {
            m.file_type().is_file()
                && m.len() == self.bytes
                && m.modified().ok() == self.modified
                && self.path.canonicalize().is_ok_and(|canonical| canonical == self.path)
                && self.eligible(now)
        })
    }
}

fn entry(path: PathBuf, place: Place, meta: Metadata) -> Option<Entry> {
    if !meta.file_type().is_file() {
        return None;
    }
    let kind = cache_kind(path.file_name()?.to_str()?, place)?;
    Some(Entry { path, kind, bytes: meta.len(), modified: meta.modified().ok() })
}

fn scan_dir(path: &Path, place: Place, out: &mut Vec<Entry>) -> io::Result<()> {
    for item in fs::read_dir(path)? {
        let item = item?;
        let path = item.path();
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if let Some(record) = entry(path, place, meta) {
            out.push(record);
        }
    }
    Ok(())
}

fn scan(root: &Path) -> io::Result<Vec<Entry>> {
    let mut files = Vec::new();
    scan_dir(root, Place::Root, &mut files)?;
    let libraries = root.join("libraries");
    if regular_dir(&libraries) {
        scan_dir(&libraries, Place::Libraries, &mut files)?;
        let members = libraries.join("archive-members-v1");
        if regular_dir(&members) {
            for pkg in fs::read_dir(&members)? {
                let pkg = pkg?;
                let path = pkg.path();
                if pkg.file_name().to_str().is_some_and(|s| hex_len(s, 16)) && regular_dir(&path) {
                    scan_dir(&path, Place::Members, &mut files)?;
                }
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Report the current writable archive store and its eligible old files.
/// With dry_run, create and delete nothing, even when the cache is absent.
pub(super) fn clean(dry_run: bool) -> Result<(), String> {
    // A command that has switched caching off may still inspect its store.
    let selected = carrot_query::library::cache_root_for_maintenance();
    println!("Archive cache: {}", selected.display());
    let root = match selected.canonicalize() {
        Ok(root) => root,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Totals::default().print("Current");
            Totals::default().print("Eligible");
            return Ok(());
        }
        Err(error) => return Err(format!("cannot resolve archive cache: {error}")),
    };
    if protected(&root) {
        println!("This is a distribution cache; installed SDK archives are protected.");
        return if dry_run { Ok(()) } else { Err("cannot prune an installed distribution cache".into()) };
    }
    // A process from a previous compiler may not take this lease. The
    // existing one-hour last-use guard protects its readers too.
    let _exclusive = if dry_run {
        None
    } else {
        let file = open_lease(&root).map_err(|e| format!("cannot open archive cache lease: {e}"))?;
        match file.try_lock() {
            Ok(()) => Some(file),
            Err(TryLockError::WouldBlock) => {
                return Err("archive cache is in use by a native compilation; try again when it finishes".into());
            }
            Err(error) => return Err(format!("cannot obtain archive cache lease: {error}")),
        }
    };
    let files = scan(&root).map_err(|e| format!("cannot scan archive cache: {e}"))?;
    let now = SystemTime::now();
    let mut current = Totals::default();
    let mut eligible = Totals::default();
    let mut removed = Totals::default();
    let mut skipped = 0u64;
    for file in files {
        current.add(file.kind, file.bytes);
        if !file.eligible(now) {
            continue;
        }
        eligible.add(file.kind, file.bytes);
        if dry_run {
            continue;
        }
        // Recheck before deletion to avoid an intervening replacement or
        // last-use touch by an older compiler. Do not follow symlinks.
        if !file.still_same(SystemTime::now()) {
            skipped += 1;
            continue;
        }
        match fs::remove_file(&file.path) {
            Ok(()) => removed.add(file.kind, file.bytes),
            Err(error)
                if error.kind() == io::ErrorKind::NotFound || error.kind() == io::ErrorKind::PermissionDenied =>
            {
                // In particular, Windows protects files still held open.
                skipped += 1;
            }
            Err(error) => {
                eprintln!("warning: cannot prune {}: {error}", file.path.display());
                skipped += 1;
            }
        }
    }
    current.print("Current");
    eligible.print("Eligible (unused for over one hour)");
    if dry_run {
        println!("Dry run: these logical file bytes would be removed; no files were changed.");
    } else {
        removed.print("Removed (logical file bytes)");
        if skipped > 0 {
            println!("Skipped {skipped} changed, missing, or open files.");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_archive_names_are_candidates() {
        assert!(cache_kind("my-lib-0123456789abcdef.ctlib", Place::Libraries) == Some(Kind::Checked));
        assert!(cache_kind("my-lib-0123456789abcdef-1234abcd.a", Place::Libraries) == Some(Kind::Compiled));
        assert!(cache_kind("official-0123456789abcdef.bundle", Place::Libraries) == Some(Kind::Checked));
        assert!(cache_kind("std-0123456789abcdef.bstd", Place::Root) == Some(Kind::Checked));
        assert!(cache_kind(&format!("{}.cobj", "a".repeat(64)), Place::Members).is_some());
        assert!(cache_kind("source.ctlib", Place::Libraries).is_none());
        assert!(cache_kind(".42-0.my-lib-0123456789abcdef.code", Place::Libraries).is_none());
        assert!(cache_kind("compiler", Place::Root).is_none());
    }
}
