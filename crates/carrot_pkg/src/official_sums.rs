//! The checksums of the official packages, remembered between builds (`spec/packages.md`, PKG17).
//!
//! Every resolution needs the checksum of each official package of the graph, and hashing their contents again takes
//! longer than checking a small package. The files come with the compiler and hardly ever change, so the sum of a
//! package is kept with a stamp of its files (each one's path, size, and modification time) and used again while the
//! stamp is the same. A file that changed a moment ago can change again within the clock's resolution, so nothing is
//! remembered until its files are settled.
//!
//! ```text
//! <home>/cache/official/<package>-<hash of its directory>    "<stamp> <checksum>\n"
//! ```

use crate::resolve::{CheckoutFiles, SourceFile, hash_files, source_files};
use crate::sha256::Sha256;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// How old the newest file of a package must be before its checksum is remembered: longer than the resolution of the
/// modification times of every file system a package may be on (two seconds, on FAT).
const SETTLED: Duration = Duration::from_secs(3);

/// The checksum of the official package in `dir`, which is `crate::resolve::checksum`'s.
pub(crate) fn checksum(dir: &Path) -> Result<String, String> {
    checksum_in(crate::cache::carrot_home().ok().map(|home| home.join("cache").join("official")).as_deref(), dir)
}

fn checksum_in(memory: Option<&Path>, dir: &Path) -> Result<String, String> {
    let files = source_files(dir, CheckoutFiles::Current)?;
    let (Some(memory), Some(stamp)) = (memory, stamp(&files)) else {
        return hash_files(&files);
    };
    let path = entry(memory, dir);
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Some((kept, sum)) = text.trim_end().split_once(' ')
        && kept == stamp
        && is_checksum(sum)
    {
        return Ok(sum.to_string());
    }
    let sum = hash_files(&files)?;
    // A file written while the others were read would leave the sum of one state under the stamp of another.
    if source_files(dir, CheckoutFiles::Current).is_ok_and(|now| self::stamp(&now).as_deref() == Some(&stamp)) {
        remember(&path, &format!("{stamp} {sum}\n"));
    }
    Ok(sum)
}

fn is_checksum(sum: &str) -> bool {
    sum.strip_prefix("sha256:").is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn entry(memory: &Path, dir: &Path) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(dir.as_os_str().as_encoded_bytes());
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    memory.join(format!("{name}-{}", &hasher.finish_hex()[..16]))
}

/// What identifies the contents of `files` without reading them, or `None` when one of them is too new, or its
/// metadata cannot be read.
fn stamp(files: &[SourceFile]) -> Option<String> {
    let now = SystemTime::now();
    let mut hasher = Sha256::new();
    for file in files {
        let metadata = file.metadata.as_ref()?;
        let modified = metadata.modified().ok()?;
        // A time in the future says nothing about when the file was written.
        if now.duration_since(modified).ok()? < SETTLED {
            return None;
        }
        let since = modified.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        hasher.update(format!("{}\0{}\0{}\0", file.relative, metadata.len(), since.as_nanos()).as_bytes());
        // A tool that sets the modification time back still changes this one.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            hasher.update(format!("{}.{}\0", metadata.ctime(), metadata.ctime_nsec()).as_bytes());
        }
    }
    Some(hasher.finish_hex())
}

/// Writes `text` to `path` through a rename, so a parallel build reads a whole entry. A failure only means the next
/// build hashes the package again.
fn remember(path: &Path, text: &str) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let Some(parent) = path.parent() else { return };
    let temporary = parent.join(format!(".tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let written = std::fs::create_dir_all(parent)
        .and_then(|()| std::fs::write(&temporary, text))
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Scratch(PathBuf);

    impl Scratch {
        /// A package whose files were written an hour ago.
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("carrot-official-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("json/src")).unwrap();
            let scratch = Scratch(dir);
            scratch.write("carrot.toml", "[package]\nname = \"json\"\n", 3600);
            scratch.write("src/json.ct", "fn f() {}\n", 3600);
            scratch
        }

        fn write(&self, name: &str, text: &str, age: u64) {
            let path = self.0.join("json").join(name);
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }

        fn sum(&self) -> String {
            checksum_in(Some(&self.0.join("memory")), &self.0.join("json")).unwrap()
        }

        fn kept(&self) -> Vec<PathBuf> {
            fs::read_dir(self.0.join("memory")).into_iter().flatten().map(|e| e.unwrap().path()).collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_remembered_checksum_is_used_until_a_file_changes() {
        let s = Scratch::new("remembered");
        let first = s.sum();
        assert_eq!(first, crate::resolve::checksum(&s.0.join("json")).unwrap());
        let [entry] = s.kept().try_into().expect("one entry");
        // The entry is what answers: another sum under the same stamp comes back.
        let other = format!("sha256:{}", "ab".repeat(32));
        let text = fs::read_to_string(&entry).unwrap();
        fs::write(&entry, text.replace(&first, &other)).unwrap();
        assert_eq!(s.sum(), other);
        // A changed file, a new one, and a removed one each make it hash the package again.
        for change in [
            (|s: &Scratch| s.write("src/json.ct", "fn g() {}\n", 1800)) as fn(&Scratch),
            |s| s.write("src/more.ct", "fn h() {}\n", 3600),
            |s| fs::remove_file(s.0.join("json/src/more.ct")).unwrap(),
        ] {
            let before = s.sum();
            change(&s);
            let sum = s.sum();
            assert_ne!(sum, before);
            assert_eq!(sum, crate::resolve::checksum(&s.0.join("json")).unwrap());
        }
    }

    #[test]
    fn a_file_written_a_moment_ago_and_a_damaged_entry_are_not_trusted() {
        let s = Scratch::new("settled");
        s.write("src/json.ct", "fn g() {}\n", 0);
        let sum = s.sum();
        assert_eq!(sum, crate::resolve::checksum(&s.0.join("json")).unwrap());
        assert!(s.kept().is_empty(), "a package that just changed was remembered");
        s.write("src/json.ct", "fn g() {}\n", 60);
        assert_eq!(s.sum(), sum);
        let [entry] = s.kept().try_into().expect("one entry");
        let text = fs::read_to_string(&entry).unwrap();
        fs::write(&entry, &text[..text.len() - 9]).unwrap();
        assert_eq!(s.sum(), sum);
    }
}
