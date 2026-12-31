//! Compiled libraries on disk (`spec/ctlib.md`, CL11-CL14): which packages of a program are libraries, in what order
//! they are checked, the key each one is stored under, and its `.ctlib` file.
//!
//! The libraries of a program form a chain: `std`, then each package after the ones it depends on. A package is
//! checked on top of the state its predecessors left, and its file holds what it adds to that ([`State`]), so the keys
//! chain too: a package's key covers its own text and the key before it.

use crate::std_cache;
use carrot_ctlib::codec::{Decoder, Encode, Encoded, Encoder};
use carrot_ctlib::{LibraryData, LibraryFile, format};
use carrot_diag::{FileId, SourceMap};
use carrot_sha256::Sha256;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

/// What a package is to the build that reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Library {
    /// The embedded `std` or an official package: its sources come with the compiler.
    Bundled,
    /// A dependency of the program: a path, git, registry, or workspace package.
    Dependency,
    /// Checked with the program: the package being built, or one an editor changed.
    #[default]
    No,
}

/// A package as the chain sees it: everything that decides its key, and nothing that needs its syntax trees.
pub struct Described<'a> {
    pub name: &'a str,
    pub is_root: bool,
    pub library: Library,
    /// The hash of its content when it is already known ([`crate::Package::content`]).
    pub content: Option<&'a str>,
    pub deps: &'a [(String, usize)],
    pub root_module: Option<usize>,
    /// Per module: its path, the path of its file, and its text.
    pub modules: Vec<(&'a [String], &'a str, &'a str)>,
}

/// The libraries of a program, in the order they are checked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chain {
    /// Indexes of the packages the chain was made from.
    pub order: Vec<usize>,
    /// The key of each one, in the same order: its own content and the key before it.
    pub keys: Vec<String>,
    /// The hash of each one's own content: its name, dependencies, and modules.
    pub contents: Vec<String>,
}

/// The chain of `packages`. A package is in it when it is marked as a library and everything it depends on is. `std`
/// comes first, then the packages that come with the compiler, then the program's dependencies, each after the ones
/// it depends on and by name among those that could come next, so programs that use the same packages share them.
pub fn chain(packages: &[Described<'_>]) -> Chain {
    // Functions are told apart by their qualified names, so two packages of one name cannot both be libraries.
    let unique = |name: &str| packages.iter().filter(|p| p.name == name).count() == 1;
    let candidate = |p: &Described<'_>| p.library != Library::No && !p.is_root && unique(p.name);
    let mut order: Vec<usize> = Vec::new();
    loop {
        let next = (0..packages.len())
            .filter(|&i| candidate(&packages[i]) && !order.contains(&i))
            .filter(|&i| packages[i].deps.iter().all(|(_, d)| order.contains(d)))
            .min_by_key(|&i| (packages[i].name != "std", packages[i].library, packages[i].name));
        let Some(next) = next else { break };
        order.push(next);
    }
    let mut keys: Vec<String> = Vec::with_capacity(order.len());
    let contents: Vec<String> = (order.iter())
        .map(|&i| packages[i].content.map_or_else(|| content(&packages[i], packages), str::to_string))
        .collect();
    for content in &contents {
        let mut hasher = Sha256::new();
        match keys.last() {
            Some(previous) => hasher.update(previous.as_bytes()),
            None => {
                hasher.update(MAGIC);
                hasher.update(compiler_identity().as_bytes());
                hasher.update(carrot_tir::target::current().triple().as_bytes());
            }
        }
        hasher.update(content.as_bytes());
        keys.push(hasher.finish_hex());
    }
    Chain { order, keys, contents }
}

/// The format of the checked state in a library, part of every key.
const MAGIC: &[u8] = b"carrot-library-6\0";

/// The hash of what a package is: its name, dependencies, and modules.
fn content(package: &Described<'_>, packages: &[Described<'_>]) -> String {
    let mut hasher = Sha256::new();
    let mut text = |part: &str| {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    };
    text(package.name);
    text(&format!("{:?}", package.root_module));
    for (name, dep) in package.deps {
        text(name);
        text(packages[*dep].name);
    }
    for (path, file, source) in &package.modules {
        text(&path.join("."));
        // The official packages are wherever the compiler is installed; their libraries are not (CL19).
        text(&carrot_diag::portable_path(file));
        text(&source.len().to_string());
        // The embedded `<std>` sources are compiled into the executable, whose identity is in the key.
        if !file.starts_with("<std>") {
            text(source);
        }
    }
    hasher.finish_hex()
}

/// Where the compiler keeps `file_name`, a file made from checked libraries. `None` when `CARROT_NO_STD_CACHE` turns
/// the cache off.
pub fn library_file(file_name: &str) -> Option<PathBuf> {
    (!std_cache::is_disabled()).then(|| std_cache::find(&format!("libraries/{file_name}")))
}

/// Distribution candidate, if present, and an independent writable cache destination.
pub fn code_archive_paths(name: &str) -> Option<(Option<PathBuf>, PathBuf)> {
    if std_cache::is_disabled() {
        return None;
    }
    let file = format!("libraries/{name}");
    let packaged = std_cache::toolchain_dir().map(|dir| dir.join(&file)).filter(|p| p.is_file());
    Some((packaged, std_cache::writable(&file)))
}

/// The actual writable archive store, never the distribution lookup directory.
pub fn cache_root_for_maintenance() -> PathBuf {
    std_cache::writable("")
}

/// A compiler with caching switched off does not need a compilation lease.
pub fn writable_cache_root() -> Option<PathBuf> {
    (!std_cache::is_disabled()).then(cache_root_for_maintenance)
}

/// A release's bundled library directory, separate from the writable store.
pub fn distribution_cache_root() -> Option<PathBuf> {
    std_cache::toolchain_dir()
}

pub use std_cache::compiler_identity;

/// The file of the library `package` stored under `key`, when there is a whole one.
pub fn open(package: &str, key: &str) -> Option<LibraryFile> {
    let path = library_file(&format!("{}.ctlib", file_stem(package, key)))?;
    let file = LibraryFile::open(&path)?;
    mark_used(&path);
    Some(file)
}

/// How long after its last use a cache file is safe from [`prune`]: a build that is running may be about to link it.
const IN_USE: Duration = Duration::from_secs(60 * 60);

/// How old the noted use of a file may get before it is noted again. Well under [`IN_USE`], which relies on it.
const NOTED: Duration = Duration::from_secs(10 * 60);

/// Notes that the cache file at `path` was used, in its modification time, at most once every ten minutes. [`prune`]
/// reads it.
pub fn mark_used(path: &Path) {
    if std_cache::toolchain_dir().is_some_and(|install| path.starts_with(install)) {
        return;
    }
    let age = std::fs::metadata(path).and_then(|meta| meta.modified()).ok().and_then(|time| time.elapsed().ok());
    if age.is_some_and(|age| age > NOTED)
        && let Ok(file) = std::fs::File::options().append(true).open(path)
    {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// How many files of one package and kind the cache always keeps: enough for debug and release builds by two compilers.
/// Every rebuilt compiler has keys of its own, so a file it replaced is never read again.
const KEPT: usize = 4;

/// Removes the files like `stored`, of the same package and extension, that no build used for an hour, except the
/// [`KEPT`] used last. Another compiler, or another set of packages, would make them again.
pub(crate) fn prune(stored: &Path) {
    let kind = |path: &Path| {
        let (stem, extension) = path.file_name()?.to_str()?.rsplit_once('.')?;
        // `std-<key>.ctlib`, `std-<key>.code`, and `std-<key>.bstd`, but `std-<key>-<hash>.a`.
        let hashes = if matches!(extension, "ctlib" | "code" | "bstd") { 1 } else { 2 };
        Some((stem.rsplitn(hashes + 1, '-').nth(hashes)?.to_string(), extension.to_string()))
    };
    let Some(entries) = stored.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            (kind(&path).is_some() && kind(&path) == kind(stored)).then_some(())?;
            Some((entry.metadata().ok()?.modified().ok()?, path))
        })
        .collect();
    files.sort_by(|a, b| b.cmp(a));
    for (used, path) in files.into_iter().skip(KEPT) {
        if used.elapsed().is_ok_and(|age| age > IN_USE) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The name, without its extension, of a file made from `package` under `key`.
pub fn file_stem(package: &str, key: &str) -> String {
    format!("{package}-{}", &key[..16.min(key.len())])
}

/// What a library was built from, and what it links (CL9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// The hash of its content ([`Chain::contents`]).
    pub content: String,
    /// Its interface hash (CL6).
    pub interface: String,
    /// Each file an `embed` read, by the path it was read at, and the SHA-256 of its contents. The files of the
    /// libraries before it in the chain are included: its state holds theirs.
    pub embedded: Vec<(String, String)>,
    /// The native libraries of the package's `[link]` tables on this target.
    pub link_libs: Vec<String>,
}

carrot_ctlib::codec_struct!(Inputs { content, interface, embedded, link_libs });

impl Inputs {
    /// The inputs of the library `package` stored under `key`, when there is one.
    pub fn of(package: &str, key: &str) -> Option<Inputs> {
        Inputs::decode(&open(package, key)?.section(format::INPUTS)?)
    }

    fn decode(bytes: &[u8]) -> Option<Inputs> {
        Decoder::decode(bytes, FileId(0)).ok()
    }

    /// Whether every embedded file still has the contents the library was built from.
    fn current(&self) -> bool {
        self.embedded.iter().all(|(path, hash)| content_hash(path).as_ref() == Some(hash))
    }
}

/// The SHA-256 of the file at `path`, when it can be read. A portable name (CL19) is read where it is on this machine.
pub fn content_hash(path: &str) -> Option<String> {
    std::fs::read(carrot_diag::resolve_portable(path)).ok().map(|bytes| carrot_sha256::hex(&bytes))
}

/// Whether library caching is disabled (`CARROT_NO_STD_CACHE=1`).
pub fn is_disabled() -> bool {
    std_cache::is_disabled()
}

/// Returns a per-key mutex used to serialize cold-cache checking of a library layer across threads in the same
/// process, so concurrent compilations check and save each `(package, key)` once instead of racing (issue #2010).
pub(crate) fn lock_key(key: &str) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let table = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = table.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(map.entry(key.to_string()).or_insert_with(|| Arc::new(Mutex::new(()))))
}

/// The package sections of opened `.ctlib` files, shared across every database and thread in this process so
/// repeated front-end runs (such as doc tests) read and keep each library once (issue #2009).
fn packages() -> &'static RwLock<HashMap<String, carrot_ctlib::OwnedLibrary>> {
    static PACKAGES: OnceLock<RwLock<HashMap<String, carrot_ctlib::OwnedLibrary>>> = OnceLock::new();
    PACKAGES.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Opens the package sections of the library `package` stored under `key`, reusing the cached buffer across threads
/// and databases in this process. Returns `None` when the cache is disabled or the file is missing/unreadable.
pub fn open_package(package: &str, key: &str) -> Option<carrot_ctlib::OwnedLibrary> {
    if std_cache::is_disabled() {
        return None;
    }
    let stem = file_stem(package, key);
    if let Some(library) = packages().read().unwrap_or_else(|e| e.into_inner()).get(&stem).cloned() {
        return Some(library);
    }
    // One thread reads a file, and the others wait for that one alone.
    let reading = lock_key(&format!("package {stem}"));
    let _reading = reading.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(library) = packages().read().unwrap_or_else(|e| e.into_inner()).get(&stem).cloned() {
        return Some(library);
    }
    let library = open(package, key)?.package()?;
    packages().write().unwrap_or_else(|e| e.into_inner()).insert(stem, library.clone());
    Some(library)
}

/// What a state says of a layer it is on top of: the library whose file holds it, and what it must be (CL12).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LayerId {
    package: String,
    key: String,
    /// The length and checksum of its `ENTR` section.
    len: u64,
    checksum: u64,
}

carrot_ctlib::codec_struct!(LayerId { package, key, len, checksum });

impl LayerId {
    fn new(package: &str, key: &str, bytes: &[u8], checksum: u64) -> LayerId {
        LayerId { package: package.to_string(), key: key.to_string(), len: bytes.len() as u64, checksum }
    }

    /// The file that holds this very layer, when there is one.
    fn open(&self) -> Option<LibraryFile> {
        let file = open(&self.package, &self.key)?;
        let same = file.section_len(format::ENTRIES).map(|len| len as u64) == Some(self.len)
            && file.section_checksum(format::ENTRIES) == Some(self.checksum);
        same.then_some(file)
    }
}

/// The checked state after a library, as it is stored (CL12). It has no layer when the package does not check as a
/// library.
#[derive(Clone)]
pub(crate) struct State {
    /// The entries of its tables: what each round added, the last one's last.
    layers: Vec<(Arc<LayerId>, carrot_diag::SharedBytes)>,
    /// The rest, which refers to them.
    head: carrot_diag::SharedBytes,
}

impl Default for State {
    fn default() -> State {
        State { layers: Vec::new(), head: carrot_diag::SharedBytes::from_static(&[]) }
    }
}

impl State {
    pub(crate) fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub(crate) fn layers(&self) -> Vec<carrot_diag::SharedBytes> {
        self.layers.iter().map(|(_, entries)| entries.clone()).collect()
    }

    pub(crate) fn head(&self) -> &carrot_diag::SharedBytes {
        &self.head
    }

    /// The length of what its own round left: what dropping it frees while other states use the layers before.
    fn own_len(&self) -> usize {
        self.head.len() + self.layers.last().map_or(0, |(_, entries)| entries.len())
    }

    /// The state on top of this one whose own layer is `id`, with its `entries`, and whose rest is `head`.
    fn with(&self, id: LayerId, entries: carrot_diag::SharedBytes, head: carrot_diag::SharedBytes) -> State {
        State { layers: self.layers.iter().cloned().chain([(Arc::new(id), entries)]).collect(), head }
    }
}

/// The checked states read or written in this process.
#[derive(Default)]
struct Memo {
    states: HashMap<String, (State, Inputs)>,
    /// The states whose file holds them too, oldest first: the ones that may be dropped and read again.
    stored: VecDeque<String>,
}

/// How many bytes of stored states a process keeps, each counted without the layers it shares with others (issue
/// #2138).
const KEPT_STATES: usize = 1 << 30;

impl Memo {
    fn get(&self, key: &str) -> Option<&(State, Inputs)> {
        self.states.get(key)
    }

    /// Keeps `state`, which the file under `key` holds too when `stored`, and drops the oldest stored states while
    /// there are more than `limit` bytes of them. Whoever still uses a dropped one keeps it alive.
    fn insert(&mut self, key: &str, state: State, inputs: Inputs, stored: bool, limit: usize) {
        self.states.insert(key.to_string(), (state, inputs));
        self.stored.retain(|k| k != key);
        if !stored {
            return;
        }
        self.stored.push_back(key.to_string());
        let mut bytes: usize = self.stored.iter().map(|k| self.states[k].0.own_len()).sum();
        while bytes > limit && self.stored.len() > 1 {
            let oldest = self.stored.pop_front().expect("more than one state is stored");
            bytes -= self.states.remove(&oldest).map_or(0, |(state, _)| state.own_len());
        }
    }

    /// The layer `id` names, when a state kept here has it. The state it was written for is the first place to look;
    /// another that is on top of it has it too.
    fn layer(&self, id: &LayerId) -> Option<carrot_diag::SharedBytes> {
        let find = |(state, _): &(State, Inputs)| {
            state.layers.iter().rev().find(|(known, _)| **known == *id).map(|(_, bytes)| bytes.clone())
        };
        self.states.get(&id.key).and_then(find).or_else(|| self.states.values().find_map(find))
    }
}

/// The process's [`Memo`], shared across threads so parallel compilations (such as doc tests) load and retain each
/// library's `CHCK` section once instead of once per worker thread (issue #2009). A state that stands for "not a
/// library" is empty.
fn memo() -> &'static RwLock<Memo> {
    static MEMO: OnceLock<RwLock<Memo>> = OnceLock::new();
    MEMO.get_or_init(|| RwLock::new(Memo::default()))
}

/// The state the memo keeps under `key`, when it is `current`.
fn remembered(key: &str) -> Option<Option<State>> {
    let memo = memo().read().unwrap_or_else(|e| e.into_inner());
    memo.get(key).map(|(state, inputs)| inputs.current().then(|| state.clone()))
}

/// Whether the library `package` stored under `key` is known not to check as a library: its file holds an empty
/// state. Only the section table is read, so asking this of every library of a chain reads none of their states.
pub(crate) fn refused(package: &str, key: &str) -> bool {
    if std_cache::is_disabled() {
        return false;
    }
    if let Some(empty) = memo().read().unwrap_or_else(|e| e.into_inner()).get(key).map(|(state, _)| state.is_empty()) {
        return empty;
    }
    open(package, key).is_some_and(|file| file.section_len(format::CHECKED) == Some(0))
}

/// The checked state stored for `package` under `key`. It is empty when the package does not check as a library.
///
/// Its layers are read from the files of the libraries that wrote them. When one is gone, damaged, or not the one the
/// state is on top of, there is no state: the caller goes back to a library before it (CL12).
///
/// The states of a process share their layers, each a [`carrot_diag::SharedBytes`], in the process-wide memo.
pub(crate) fn load_state(package: &str, key: &str) -> Option<State> {
    if std_cache::is_disabled() {
        return None;
    }
    if let Some(known) = remembered(key) {
        return known;
    }
    // One thread reads a state, and the others wait for that one alone.
    let reading = lock_key(&format!("state {key}"));
    let _reading = reading.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = remembered(key) {
        return known;
    }
    let mut file = open(package, key)?;
    let inputs = Inputs::decode(&file.section(format::INPUTS)?)?;
    if !inputs.current() {
        return None;
    }
    let below: Vec<LayerId> = match file.section_len(format::BASE) {
        Some(_) => Decoder::decode(&file.section(format::BASE)?, FileId(0)).ok()?,
        None => Vec::new(),
    };
    // Every file is found and identified before the large sections are read.
    let mut places = Vec::with_capacity(below.len());
    for id in below {
        let kept = memo().read().unwrap_or_else(|e| e.into_inner()).layer(&id);
        let place = match kept {
            Some(bytes) => Ok(bytes),
            None => Err(id.open()?),
        };
        places.push((id, place));
    }
    let mut state = State::default();
    let head = file.section(format::CHECKED)?;
    if !head.is_empty() {
        for (id, place) in places {
            let entries = match place {
                Ok(entries) => entries,
                Err(mut file) => carrot_diag::SharedBytes::from_vec(file.section(format::ENTRIES)?),
            };
            state.layers.push((Arc::new(id), entries));
        }
        let checksum = file.section_checksum(format::ENTRIES)?;
        let entries = file.section(format::ENTRIES)?;
        let id = LayerId::new(package, key, &entries, checksum);
        let [entries, head] = [entries, head].map(carrot_diag::SharedBytes::from_vec);
        state = state.with(id, entries, head);
    }
    memo().write().unwrap_or_else(|e| e.into_inner()).insert(key, state.clone(), inputs, true, KEPT_STATES);
    Some(state)
}

/// Whether this run holds the checked state stored under `key`: it checked the library, or read its state.
pub(crate) fn in_memory(key: &str) -> bool {
    memo().read().unwrap_or_else(|e| e.into_inner()).get(key).is_some()
}

/// Whether a run can read the checked state of the library `package` stored under `key` without checking anything:
/// this run has it, or its file holds it. A library inside a bundle of the official packages (CL17) has its state
/// only in the bundle's last library.
pub fn has_state(package: &str, key: &str) -> bool {
    if std_cache::is_disabled() {
        return false;
    }
    memo().read().unwrap_or_else(|e| e.into_inner()).get(key).is_some()
        || open(package, key).is_some_and(|file| file.section_len(format::CHECKED).is_some_and(|len| len > 0))
}

/// Whether the library `package` stored under `key` is one of a bundle of the official packages that keeps no state
/// of its own (CL17), and this run does not hold it: having it would mean checking the chain up to it again.
pub fn state_only_in_bundle(package: &str, key: &str) -> bool {
    !std_cache::is_disabled()
        && !in_memory(key)
        && open(package, key).is_some_and(|file| file.section_len(format::CHECKED).is_none())
}

/// What a library round leaves for [`save`] to store.
pub(crate) enum Round {
    /// The package does not check as a library.
    Refused,
    /// The whole state, on its own.
    Whole(Encoded),
    /// What the round added to the state before it, on top of that state's layers.
    Added(Encoded, State),
}

/// Stores the library `package` of the chain under `key`: its modules, its hashes, its inputs, and `round`, what the
/// checker holds after it. Written to a temporary file and renamed into place, so a reader never sees half of it. A
/// failure is ignored; the next run checks the library again. Returns the state, kept for the rest of the run.
///
/// Without `keep_state` the file leaves the state out, and only this run has it: a library inside a bundle of the
/// official packages, whose last library holds the state of them all (CL17).
pub(crate) fn save(
    package: &crate::Package<'_>,
    key: &str,
    content: &str,
    sources: &SourceMap,
    embedded: &[String],
    round: Round,
    keep_state: bool,
) -> State {
    let (own, below) = match round {
        Round::Refused => (None, State::default()),
        Round::Whole(whole) => (Some(whole), State::default()),
        Round::Added(added, below) => (Some(added), below),
    };
    let base: Vec<&LayerId> = below.layers.iter().map(|(id, _)| &**id).collect();
    let base = (!base.is_empty()).then(|| {
        let mut e = Encoder::new(FileId(0));
        e.uint(base.len() as u128);
        base.iter().for_each(|id| (**id).encode(&mut e));
        e.buf
    });
    let state = own.map_or_else(State::default, |Encoded { entries, head }| {
        let id = LayerId::new(&package.name, key, &entries, format::hash64(&entries));
        below.with(id, carrot_diag::SharedBytes::from_vec(entries), carrot_diag::SharedBytes::from_vec(head))
    });
    let file_name = format!("{}.ctlib", file_stem(&package.name, key));
    let Some(path) = library_file(&file_name) else {
        // Cache is disabled: do not retain unreachable entries in `memo()` (issue #2010).
        return state;
    };
    let (data, inputs) = library_data(package, key, content, sources, embedded);
    let mut sections: Vec<([u8; 4], &[u8])> = Vec::new();
    if keep_state {
        sections.extend(base.as_deref().map(|base| (format::BASE, base)));
        sections.extend(state.layers.last().map(|(_, entries)| (format::ENTRIES, entries.as_slice())));
        sections.push((format::CHECKED, state.head.as_slice()));
    }
    let stored = store(&path, |staged| write_library(&data, &sections, staged)).is_ok() && keep_state;
    memo().write().unwrap_or_else(|e| e.into_inner()).insert(key, state.clone(), inputs, stored, KEPT_STATES);
    state
}

/// Writes the library `package` of the chain, whose key is `key`, to `path`: a copy of its stored file, or without one
/// (the cache is off, or a package before it does not check as a library) the package without a checked state
/// (`spec/library.md`, LB2). `embedded` are the files its `embed`s read.
pub fn export(
    package: &crate::Package<'_>,
    key: &str,
    content: &str,
    sources: &SourceMap,
    embedded: &[String],
    path: &Path,
) -> Result<(), String> {
    if !is_disabled()
        && open(&package.name, key).is_some()
        && let Some(stored) = library_file(&format!("{}.ctlib", file_stem(&package.name, key)))
    {
        return std::fs::copy(stored, path).map(|_| ()).map_err(|e| e.to_string());
    }
    let (data, _) = library_data(package, key, content, sources, embedded);
    write_library(&data, &[], path)
}

fn write_library(data: &LibraryData, sections: &[([u8; 4], &[u8])], path: &Path) -> Result<(), String> {
    std::fs::File::create(path)
        .and_then(|file| {
            let mut file = std::io::BufWriter::new(file);
            format::write_to(data, &mut file, sections)?;
            std::io::Write::flush(&mut file)
        })
        .map_err(|e| e.to_string())
}

/// What the file of the library `package` holds besides its checked state, and its inputs.
fn library_data(
    package: &crate::Package<'_>,
    key: &str,
    content: &str,
    sources: &SourceMap,
    embedded: &[String],
) -> (LibraryData, Inputs) {
    let mut modules = Vec::with_capacity(package.modules.len());
    for m in &package.modules {
        let file = sources.get(m.file);
        if file.path.starts_with("<std>") {
            // The compiler has `std`'s modules itself (CL10); the file only adds the state.
            continue;
        }
        let name = carrot_diag::portable_path(&file.path).into_owned();
        let mut module = carrot_ctlib::index_module(m.path.clone(), name, file.text.to_string());
        module.syntax = Some(carrot_ctlib::ast_codec::encode_file(m.file, m.ast));
        modules.push(module);
    }
    let (interface_hash, implementation_hash) = carrot_ctlib::package_hashes(&modules);
    let inputs = Inputs {
        content: content.to_string(),
        interface: carrot_sha256::to_hex(&interface_hash),
        embedded: embedded.iter().filter_map(|path| Some((path.clone(), content_hash(path)?))).collect(),
        link_libs: package.link_libs.clone(),
    };
    let data = LibraryData {
        name: package.name.clone(),
        root_module: package.root_module,
        key: key.to_string(),
        interface_hash,
        implementation_hash,
        modules,
        extra: vec![(format::INPUTS, Encoder::encode(FileId(0), &inputs))],
    };
    (data, inputs)
}

/// Writes a file beside `path` with `write` and renames it into place, so a reader never sees half of it, and two
/// builds that write the same file at once both leave a whole one.
pub fn store(path: &Path, write: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    store_or_raced(path, write).map(|_| ())
}

/// Like `store`, but distinguishes publishing the new bytes (true) from keeping
/// another writer's already-present file (false), so callers can verify that file.
pub fn store_or_raced(path: &Path, write: impl FnOnce(&Path) -> Result<(), String>) -> Result<bool, String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    let parent = path.parent().ok_or("the cache has no directory")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    // The tool that writes the file may read its extension, so it stays last.
    let staged = path.with_file_name(format!(".{}-{serial}.{name}", std::process::id()));
    let result = write(&staged).and_then(|()| std::fs::rename(&staged, path).map_err(|e| e.to_string()));
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
        // On Windows a file another process has open cannot be replaced; it is the one this build would write.
        return if path.is_file() { Ok(false) } else { result.map(|_| true) };
    }
    prune(path);
    Ok(true)
}

/// The official packages checked as one chain, so a program that uses any of them reads their libraries instead of
/// checking them (`spec/ctlib.md`, CL17): `std`, then every official package, each after the ones it depends on and
/// otherwise by name. A release ships the bundle; [`make_bundle`] says when a run makes one.
///
/// Its index is the file `official-<key>.bundle` beside the libraries, under the key of `std`, which covers the
/// compiler and the target. The libraries of the chain are ordinary `.ctlib` files, but only the last one holds a
/// checked state: the state of them all, whole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle {
    pub layers: Vec<BundleLayer>,
}

/// One library of a [`Bundle`], in the order of its chain: what a program that does not use the package needs to put
/// it in its own chain without reading it from disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundleLayer {
    pub name: String,
    /// The key of its `.ctlib` file.
    pub key: String,
    /// The hash of its content ([`Chain::contents`]).
    pub content: String,
    pub root_module: Option<usize>,
    /// Its dependencies: the name its `use` items write, and the package's name.
    pub deps: Vec<(String, String)>,
    pub link_libs: Vec<String>,
}

carrot_ctlib::codec_struct!(Bundle { layers });
carrot_ctlib::codec_struct!(BundleLayer { name, key, content, root_module, deps, link_libs });

/// Whether this run makes the bundle of the official packages (`CARROT_MAKE_BUNDLE=1`): a release does, by building a
/// program that uses every official package (`docs/releasing.md`).
pub fn make_bundle() -> bool {
    std::env::var_os("CARROT_MAKE_BUNDLE").is_some_and(|v| v == "1")
}

/// The name of the bundle's index for the chain whose first key, the key of `std`, is `std_key`.
fn bundle_file_name(std_key: &str) -> String {
    format!("official-{}.bundle", &std_key[..16.min(std_key.len())])
}

type BundleMap = HashMap<String, Option<Arc<Bundle>>>;

fn bundles() -> &'static RwLock<BundleMap> {
    static BUNDLES: OnceLock<RwLock<BundleMap>> = OnceLock::new();
    BUNDLES.get_or_init(|| RwLock::new(HashMap::new()))
}

/// The bundle of the official packages made by this compiler for the chain whose first key is `std_key`, when there
/// is one and the library holding its state is there.
pub fn bundle(std_key: &str) -> Option<Arc<Bundle>> {
    if std_cache::is_disabled() {
        return None;
    }
    if let Some(known) = bundles().read().unwrap_or_else(|e| e.into_inner()).get(std_key).cloned() {
        return known;
    }
    let read = || -> Option<Bundle> {
        let path = library_file(&bundle_file_name(std_key))?;
        let bundle: Bundle = Decoder::decode(&std::fs::read(&path).ok()?, FileId(0)).ok()?;
        let (first, last) = (bundle.layers.first()?, bundle.layers.last()?);
        (first.key == std_key && has_state(&last.name, &last.key)).then(|| {
            mark_used(&path);
            bundle
        })
    };
    let bundle = read().map(Arc::new);
    bundles().write().unwrap_or_else(|e| e.into_inner()).insert(std_key.to_string(), bundle.clone());
    bundle
}

/// How many of the first libraries of a chain over `packages`, in the chain's order, come with the compiler.
pub(crate) fn bundled_prefix(packages: &[crate::Package<'_>], count: usize) -> usize {
    packages.iter().take(count).take_while(|p| p.library == Library::Bundled).count()
}

/// Writes the index of the bundle whose chain is `chain` (a [`make_bundle`] run), over `packages` in the order of the
/// chain, of which the first `count` were checked. Its libraries are the ones that come with the compiler, which come
/// first in the chain; `std` is the first of them.
pub(crate) fn write_bundle(packages: &[crate::Package<'_>], chain: &Chain, count: usize) {
    let bundled = bundled_prefix(packages, count);
    let Some(std_key) = chain.keys.first() else { return };
    let layers = (chain.keys.iter().zip(&chain.contents).take(bundled).enumerate())
        .map(|(i, (key, content))| {
            let package = &packages[i];
            BundleLayer {
                name: package.name.clone(),
                key: key.clone(),
                content: content.clone(),
                root_module: package.root_module,
                deps: (package.deps.iter()).map(|(name, dep)| (name.clone(), packages[*dep].name.clone())).collect(),
                link_libs: package.link_libs.clone(),
            }
        })
        .collect();
    let Some(path) = library_file(&bundle_file_name(std_key)) else { return };
    let bytes = Encoder::encode(FileId(0), &Bundle { layers });
    let _ = store(&path, |staged| std::fs::write(staged, &bytes).map_err(|e| e.to_string()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_drops_old_files_and_keeps_the_ones_used_last() {
        let dir = std::env::temp_dir().join(format!("carrot-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, minutes: u64| {
            let path = dir.join(name);
            std::fs::write(&path, "x").unwrap();
            let file = std::fs::File::options().append(true).open(&path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(60 * minutes)).unwrap();
            path
        };
        let old: Vec<PathBuf> = (0..8).map(|i| file(&format!("std-{i:02}.ctlib"), 61 + i)).collect();
        let other = file("json-00.ctlib", 9000);
        let code = file("std-00.code", 9000);
        mark_used(&old[7]);
        store(&dir.join("std-new.ctlib"), |staged| std::fs::write(staged, "x").map_err(|e| e.to_string())).unwrap();

        let left: Vec<usize> = (0..8).filter(|&i| old[i].is_file()).collect();
        assert_eq!(left, [0, 1, 7], "with the new file: the one just used, and the two used last before them");
        assert!(other.is_file() && code.is_file(), "other packages and kinds are not counted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_cache_keeps_every_file_a_running_build_may_use() {
        let dir = std::env::temp_dir().join(format!("carrot-prune-recent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let recent: Vec<PathBuf> = (0..8).map(|i| dir.join(format!("std-{i:02}.bstd"))).collect();
        for (path, minutes) in recent.iter().zip(50..) {
            std::fs::write(path, "x").unwrap();
            let file = std::fs::File::options().append(true).open(path).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(60 * minutes)).unwrap();
        }
        prune(&recent[0]);
        assert!(recent.iter().all(|path| path.is_file()), "all were used in the last hour");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_memo_drops_the_oldest_stored_states_and_keeps_the_ones_no_file_has() {
        let mut memo = Memo::default();
        let state_of = |bytes: Vec<u8>| {
            let id = LayerId::new("p", "k", &bytes, 0);
            State::default().with(id, carrot_diag::SharedBytes::from_vec(bytes), State::default().head)
        };
        let state = |byte: u8| state_of(vec![byte; 10]);
        memo.insert("only here", state(0), Inputs::default(), false, 25);
        for (i, key) in ["a", "b", "c"].into_iter().enumerate() {
            memo.insert(key, state(i as u8), Inputs::default(), true, 25);
        }
        let held = |memo: &Memo| ["only here", "a", "b", "c"].map(|key| memo.get(key).is_some());
        assert_eq!(held(&memo), [true, false, true, true]);
        // One larger than the limit is still kept until the next one comes.
        memo.insert("a", state_of(vec![1; 99]), Inputs::default(), true, 25);
        assert_eq!(held(&memo), [true, true, false, false]);
    }

    #[test]
    fn memo_and_open_package_caches_are_shared_across_threads() {
        let key = format!("issue-2009-memo-{}", std::process::id());
        let bytes = carrot_diag::SharedBytes::from_static(b"shared-state");
        let inputs = Inputs {
            content: "c".to_string(),
            interface: "i".to_string(),
            embedded: Vec::new(),
            link_libs: Vec::new(),
        };
        let state = State::default().with(LayerId::new("p", &key, &bytes, 0), bytes.clone(), State::default().head);
        memo().write().unwrap_or_else(|e| e.into_inner()).insert(&key, state, inputs, false, KEPT_STATES);
        let ptr_from_other = std::thread::spawn({
            let key = key.clone();
            move || {
                let memo = memo().read().unwrap_or_else(|e| e.into_inner());
                memo.get(&key).map(|(state, _)| state.layers()[0].as_slice().as_ptr() as usize)
            }
        })
        .join()
        .unwrap();
        assert_eq!(ptr_from_other, Some(bytes.as_slice().as_ptr() as usize));
        memo().write().unwrap_or_else(|e| e.into_inner()).states.remove(&key);

        let lock_a = lock_key(&key);
        let lock_b = std::thread::spawn({
            let key = key.clone();
            move || lock_key(&key)
        })
        .join()
        .unwrap();
        assert!(Arc::ptr_eq(&lock_a, &lock_b));
    }
}
