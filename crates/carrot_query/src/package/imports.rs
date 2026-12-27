//! Which names the source files of a package import (`spec/packages.md`, PKG15). Resolving the dependencies of a
//! workspace and loading each of its packages ask this of the same files again and again, so the answer for a file is
//! kept while its size and modification time are the same. The answers for the official packages, whose files come
//! with the compiler, are also kept between runs:
//!
//! ```text
//! <home>/cache/imports/<package>-<hash of its directory>    one file per line: "<path>\t<size>\t<time>\t<names>"
//! ```

use super::{home_dir, may_import, official_root, used_package_names};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// The first line of a kept answer. The compiler's version is part of it, since the lexer decides what a file imports.
const HEADER: &str = concat!("carrot-imports 1 ", env!("CARGO_PKG_VERSION"));

/// How old a file must be before its answer is kept: longer than the resolution of the modification times of every
/// file system, so an edit that follows changes the time.
const SETTLED: Duration = Duration::from_secs(3);

type Names = Arc<Vec<String>>;

/// The size of a file and its modification time, in nanoseconds since 1970.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    size: u64,
    modified: u128,
}

impl Seen {
    fn of(metadata: &std::fs::Metadata) -> Option<Seen> {
        let modified = metadata.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH).ok()?;
        Some(Seen { size: metadata.len(), modified: modified.as_nanos() })
    }

    fn settled(self) -> bool {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        self.modified + SETTLED.as_nanos() <= now.as_nanos()
    }
}

/// A source file, with what its directory says about it.
pub(super) struct SourceFile {
    pub(super) path: PathBuf,
    seen: Option<Seen>,
}

impl SourceFile {
    pub(super) fn new(path: PathBuf) -> SourceFile {
        let seen = std::fs::metadata(&path).ok().as_ref().and_then(Seen::of);
        SourceFile { path, seen }
    }
}

/// Every `.ct` file under `dir`, recursively, in no particular order. A directory that cannot be read contributes
/// nothing: the loader reports the real error when it discovers the modules.
pub(super) fn source_files(dir: &Path, files: &mut Vec<SourceFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        // The entry's own metadata is of a link, not of what it names.
        let metadata = match entry.metadata() {
            Ok(metadata) if !metadata.file_type().is_symlink() => Some(metadata),
            _ => std::fs::metadata(&path).ok(),
        };
        if metadata.as_ref().is_some_and(std::fs::Metadata::is_dir) {
            source_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "ct") {
            files.push(SourceFile { path, seen: metadata.as_ref().and_then(Seen::of) });
        }
    }
}

#[derive(Default)]
struct Memo {
    files: HashMap<PathBuf, (Seen, Names)>,
    /// The official packages whose answers of earlier runs are in `files`.
    read: HashSet<PathBuf>,
}

static MEMO: Mutex<Option<Memo>> = Mutex::new(None);

fn with_memo<T>(f: impl FnOnce(&mut Memo) -> T) -> T {
    f(MEMO.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default())
}

/// The names each of `files` imports, in their order; `None` for one that cannot be read. `dir` is the package they
/// belong to.
pub(super) fn of_package(dir: &Path, files: &[SourceFile]) -> Vec<Option<Names>> {
    let kept = kept_in(dir);
    if let Some(kept) = &kept
        && with_memo(|memo| memo.read.insert(dir.to_path_buf()))
    {
        let known = read_kept(kept, dir);
        with_memo(|memo| memo.files.extend(known));
    }
    let (names, scanned) = names_of(files);
    if let Some(kept) = &kept
        && scanned
        && files.iter().all(|file| file.seen.is_some_and(Seen::settled))
    {
        keep(kept, dir, files, &names);
    }
    names
}

/// What `files` import, and whether any had to be read.
fn names_of(files: &[SourceFile]) -> (Vec<Option<Names>>, bool) {
    let mut names: Vec<Option<Names>> = with_memo(|memo| {
        let known = |file: &SourceFile| {
            let (seen, names) = memo.files.get(&file.path)?;
            (Some(*seen) == file.seen).then(|| names.clone())
        };
        files.iter().map(known).collect()
    });
    let unknown: Vec<usize> = (0..files.len()).filter(|&i| names[i].is_none()).collect();
    if unknown.is_empty() {
        return (names, false);
    }
    let read = |i: usize| {
        let text = std::fs::read_to_string(&files[i].path).ok()?;
        // Only lex a file that might import something.
        let names = if may_import(&text, |_| true) { used_package_names(&text) } else { Default::default() };
        Some(Arc::new(names.into_iter().collect::<Vec<_>>()))
    };
    let found = unknown.iter().copied().zip(carrot_jobs::read_each(&unknown, |&i| read(i)));
    with_memo(|memo| {
        for (i, answer) in found {
            if let (Some(answer), Some(seen)) = (&answer, files[i].seen)
                && seen.settled()
            {
                memo.files.insert(files[i].path.clone(), (seen, answer.clone()));
            }
            names[i] = answer;
        }
    });
    (names, true)
}

/// Where the answers for the package in `dir` are kept between runs: only for an official package.
fn kept_in(dir: &Path) -> Option<PathBuf> {
    let dir = dir.canonicalize().ok()?;
    if dir.parent()? != official_root()?.canonicalize().ok()? {
        return None;
    }
    let hash = carrot_sha256::hex(dir.as_os_str().as_encoded_bytes());
    let name = dir.file_name()?.to_string_lossy().into_owned();
    Some(home_dir()?.join("cache").join("imports").join(format!("{name}-{}", &hash[..16])))
}

/// The answers in the file `kept` for the package in `dir`. A line that does not read is left out, and its file is
/// read again.
fn read_kept(kept: &Path, dir: &Path) -> Vec<(PathBuf, (Seen, Names))> {
    let Ok(text) = std::fs::read_to_string(kept) else { return Vec::new() };
    let mut lines = text.split_terminator('\n');
    // A file cut short would lose the end of its last line.
    if lines.next() != Some(HEADER) || !text.ends_with('\n') {
        return Vec::new();
    }
    let read = |line: &str| {
        let mut parts = line.split('\t');
        let path = dir.join(parts.next()?);
        let seen = Seen { size: parts.next()?.parse().ok()?, modified: parts.next()?.parse().ok()? };
        let names = parts.next()?.split(' ').filter(|name| !name.is_empty()).map(str::to_string).collect();
        Some((path, (seen, Arc::new(names))))
    };
    lines.filter_map(read).collect()
}

/// Writes the answers through a rename, so a parallel run reads a whole file. A failure only means the next run reads
/// the sources again.
fn keep(kept: &Path, dir: &Path, files: &[SourceFile], names: &[Option<Names>]) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut text = format!("{HEADER}\n");
    for (file, names) in files.iter().zip(names) {
        let (Some(seen), Some(names)) = (file.seen, names) else { continue };
        let Some(path) = file.path.strip_prefix(dir).ok().and_then(Path::to_str) else { continue };
        if !path.contains(['\t', '\n']) {
            let _ = writeln!(text, "{path}\t{}\t{}\t{}", seen.size, seen.modified, names.join(" "));
        }
    }
    let Some(parent) = kept.parent() else { return };
    let temporary = parent.join(format!(".tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let written = std::fs::create_dir_all(parent)
        .and_then(|()| std::fs::write(&temporary, text))
        .and_then(|()| std::fs::rename(&temporary, kept));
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
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("carrot-imports-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("src/deep")).unwrap();
            Scratch(dir)
        }

        fn write(&self, name: &str, text: &str, age: u64) {
            let path = self.0.join("src").join(name);
            fs::write(&path, text).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }

        fn files(&self) -> Vec<SourceFile> {
            let mut files = Vec::new();
            source_files(&self.0.join("src"), &mut files);
            files.sort_by(|a, b| a.path.cmp(&b.path));
            files
        }

        /// The names each file imports, and whether any was read to tell.
        fn names(&self) -> (Vec<String>, bool) {
            let (names, read) = names_of(&self.files());
            (names.iter().map(|names| names.as_ref().unwrap().join(" ")).collect(), read)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_is_read_again_only_when_it_changed() {
        let s = Scratch::new("memo");
        s.write("a.ct", "use json\nuse text.{Lines}\n", 60);
        s.write("deep/b.ct", "// use nothing\nfn f() {}\n", 60);
        assert_eq!(s.names(), (vec!["json text".to_string(), String::new()], true));
        assert_eq!(s.names(), (vec!["json text".to_string(), String::new()], false));
        s.write("deep/b.ct", "pub use toml\n", 30);
        assert_eq!(s.names(), (vec!["json text".to_string(), "toml".to_string()], true));
        // The same size and an edit a moment ago: nothing is kept, so the next edit is seen whatever the clock says.
        s.write("deep/b.ct", "pub use yaml\n", 0);
        assert_eq!(s.names().0[1], "yaml");
        assert_eq!(s.names(), (vec!["json text".to_string(), "yaml".to_string()], true));
    }

    #[test]
    fn what_is_kept_reads_back_and_a_damaged_file_does_not() {
        let s = Scratch::new("kept");
        s.write("a.ct", "use json\nuse text\n", 60);
        s.write("deep/b.ct", "fn f() {}\n", 60);
        let files = s.files();
        let (names, _) = names_of(&files);
        let kept = s.0.join("kept/entry");
        keep(&kept, &s.0, &files, &names);
        let mut back = read_kept(&kept, &s.0);
        back.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(back.len(), 2);
        for ((path, (seen, found)), (file, names)) in back.iter().zip(files.iter().zip(&names)) {
            assert_eq!(path, &file.path);
            assert!(Some(*seen) == file.seen);
            assert_eq!(Some(found), names.as_ref());
        }
        let text = fs::read_to_string(&kept).unwrap();
        for damaged in [&text[..text.len() - 1], &text[1..], ""] {
            fs::write(&kept, damaged).unwrap();
            assert!(read_kept(&kept, &s.0).is_empty(), "{damaged:?}");
        }
    }
}
