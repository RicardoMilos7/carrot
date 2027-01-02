//! The packages a session analyzes (`spec/lsp.md`, LS4): one query database per package root, the analysis of each,
//! and the syntax index of each file. A file is *owned* by the package whose `carrot.toml` is the nearest one above
//! it (or by itself, for a file outside every package); its diagnostics come from its owner. A dependency's files are
//! also part of every package that depends on it, so an edit reaches every database that reads the file.

use crate::builtins;
use crate::index::{FileIndex, Item};
use carrot_diag::{Diagnostics, FileId};
use carrot_query::EntryMode;
use carrot_query::lockfile::{self, GitSource, Lockfile};
use carrot_query::{Analysis, Cancelled, Db, ModuleInfo, Options, PackageInfo, Parsed};
use carrot_query::{package, workspace};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Immutable syntax indexes shared by every package in a server session (`<std>/*.ct` and `<std>/builtins.ct`).
pub type SharedIndexes = Rc<RefCell<HashMap<String, Rc<FileIndex>>>>;

/// A stretch of a file, as the server passes it around: the path as the database spells it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Loc {
    pub path: String,
    pub lo: u32,
    pub hi: u32,
}

impl Loc {
    pub fn new(path: &str, lo: u32, hi: u32) -> Loc {
        Loc { path: path.to_string(), lo, hi }
    }

    pub fn contains(&self, other: &Loc) -> bool {
        self.path == other.path && self.lo <= other.lo && other.hi <= self.hi
    }
}

impl From<&carrot_query::Location> for Loc {
    fn from(l: &carrot_query::Location) -> Loc {
        Loc { path: l.path.clone(), lo: l.lo, hi: l.hi }
    }
}

/// The text of each file of a package, by path, as an analysis saw them.
pub type Texts = HashMap<String, Arc<str>>;

const FOREIGN_PROBE_INTERVAL: Duration = Duration::from_millis(250);
const FOREIGN_PROBE_BATCH: usize = 32;

#[derive(PartialEq, Eq)]
struct FileStamp {
    size: u64,
    modified: Option<SystemTime>,
    is_dir: bool,
    // Atomic replacements with the same size and timestamp aren't the same file.
    #[cfg(unix)]
    identity: (u64, u64),
}

impl FileStamp {
    fn read(path: &Path) -> Option<FileStamp> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let metadata = path.symlink_metadata().ok()?;
        let is_dir = metadata.is_dir();
        if !metadata.is_file() && !is_dir {
            return None;
        }
        Some(FileStamp {
            size: metadata.len(),
            modified: metadata.modified().ok(),
            is_dir,
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        })
    }
}

/// A cheap fallback for clients that do not send file watching events, or filter out `target/`.
/// Only explicit editor requests probe file metadata. Reload still verifies the normal index and digests.
type ProbeInputs = Vec<(PathBuf, Option<FileStamp>)>;

struct ForeignProbe {
    checked: Instant,
    next: usize,
    /// Recheck the entry manifest, lock and index first. A terminal add to a large graph must not wait for
    /// thousands of unrelated path-crate source probes, and a concurrent publication cannot be missed.
    entry: ProbeInputs,
    inputs: ProbeInputs,
}

impl ForeignProbe {
    /// Capture entry and configuration stamps *before loading* any graph. An add command publishes the manifest, lock
    /// and index separately; taking every timestamp after an incomplete read could permanently miss the
    /// publication when the client filters out target/ watcher events.
    fn entry_inputs(root: &Path) -> ProbeInputs {
        use package::foreign_cache::{self, LOCK};
        if !root.is_dir() {
            return Vec::new();
        }
        let target = carrot_tir::target::current().triple();
        [root.join("carrot.toml"), root.join(LOCK), foreign_cache::index_path(root, target)]
            .into_iter()
            .chain(project_config_paths(root))
            .map(|path| {
                let stamp = FileStamp::read(&path);
                (path, stamp)
            })
            .collect()
    }

    fn new(
        entry: ProbeInputs,
        packages: &[PackageInfo],
        foreign: &package::foreign_cache::Metadata,
        generated: &std::collections::BTreeSet<PathBuf>,
    ) -> ForeignProbe {
        use package::foreign_cache::{self, LOCK};
        let target = carrot_tir::target::current().triple();
        let mut paths = Vec::new();
        paths.extend(generated.iter().cloned());
        // A path dependency which previously had no foreign imports can gain its first one while its
        // parent graph is open. Do not depend on existing foreign aliases to track its manifest.
        for package in packages {
            if let Some(dir) = &package.dir
                && !package.embedded
            {
                paths.push(dir.join("carrot.toml"));
            }
        }
        for project in foreign.aliases.keys() {
            paths.push(project.join(LOCK));
            paths.push(foreign_cache::index_path(project, target));
        }
        paths.extend(foreign.rust_inputs.iter().cloned());
        paths.extend(foreign.modules.keys().map(PathBuf::from));
        paths.retain(|p| !entry.iter().any(|(path, _)| path == p));
        paths.sort();
        paths.dedup();
        let inputs = paths
            .into_iter()
            .map(|path| {
                let stamp = FileStamp::read(&path);
                (path, stamp)
            })
            .collect();
        ForeignProbe { checked: Instant::now(), next: 0, entry, inputs }
    }

    fn changed(&mut self) -> bool {
        if self.checked.elapsed() < FOREIGN_PROBE_INTERVAL {
            return false;
        }
        self.checked = Instant::now();
        if self.entry.iter().any(|(path, stamp)| FileStamp::read(path) != *stamp) {
            return true;
        }
        for _ in 0..self.inputs.len().min(FOREIGN_PROBE_BATCH) {
            let (path, stamp) = &self.inputs[self.next];
            self.next = (self.next + 1) % self.inputs.len();
            if FileStamp::read(path) != *stamp {
                return true;
            }
        }
        false
    }
}

/// What a package graph takes from `carrot.lock`: for each of its packages the lockfile pins, the name, the git source
/// and commit, and whether it is official. The loader reads nothing else, so a lockfile with the same pins gives the
/// same graph, whatever its formatting, versions, checksums, and records of other packages.
type Pins = Vec<(String, Option<GitSource>, bool)>;

/// The lockfile the graph of the package at `root` is loaded with: its workspace's, or its own (WS14). A file outside
/// every package has none.
fn read_lock(root: &Path) -> Result<Option<Lockfile>, String> {
    if !root.is_dir() {
        return Ok(None);
    }
    lockfile::read(&workspace::lock_dir(root)?)
}

fn pins(lock: Option<&Lockfile>, packages: &[PackageInfo]) -> Pins {
    lock.iter()
        .flat_map(|lock| &lock.packages)
        .filter(|pin| pin.git.is_some() || pin.official)
        .filter(|pin| packages.iter().any(|p| p.name == pin.name))
        .map(|pin| (pin.name.clone(), pin.git.clone(), pin.official))
        .collect()
}

/// One package root and its database.
pub struct Package {
    /// The package directory, or the file itself for a file outside every package.
    pub root: PathBuf,
    /// Effective client and checked-in project settings for this package.
    pub config: crate::server::Config,
    pub name: String,
    pub db: Db,
    /// The latest analysis, `None` before the first.
    pub analysis: Option<Analysis>,
    /// The latest analysis that produced a program, with the text of every file at that time (completion and
    /// signature help read it while the current text has a syntax error).
    pub last_good: Option<(Rc<Analysis>, Texts)>,
    /// The inputs changed since the latest analysis.
    pub dirty: bool,
    pub modules: Vec<ModuleInfo>,
    pub packages: Vec<PackageInfo>,
    pub foreign: package::foreign_cache::Metadata,
    /// Build-script output modules attached from the latest valid `<out>/src` (BS4).
    pub build_output: package::build_output::Attached,
    foreign_probe: ForeignProbe,
    /// The lockfile pins the package graph was loaded with.
    pins: Pins,
    /// The `[lint]` table of the entry package's manifest.
    pub lint: Vec<(String, String, usize)>,
    /// The files of the entry package whose diagnostics were published non-empty last time.
    pub published: Vec<String>,
    pub analyses: u64,
    /// The linter's findings for one analysis revision.
    pub lint_cache: Option<(u64, Vec<carrot_diag::Diagnostic>)>,
    /// The texts the latest analysis with a program was computed on.
    good_texts: Texts,
    indexes: HashMap<String, (Rc<Parsed>, Rc<FileIndex>)>,
    /// Shared `<std>/*.ct` and `<std>/builtins.ct` indexes owned by the server session.
    shared_indexes: SharedIndexes,
    /// Cached result of [`Package::all_items`], invalidated when a file's text changes.
    all_items_cache: Option<Rc<Vec<(String, Item)>>>,
    /// Monotonic tick of the last request or edit that touched this package, for LRU eviction.
    pub last_used: u64,
}

impl Package {
    /// Loads a package directory or a single file. `texts` are the open documents, by path, which replace the text
    /// on disk.
    pub fn load(
        root: &Path,
        texts: &HashMap<String, String>,
        read_config: impl FnOnce() -> crate::server::Config,
        shared_indexes: SharedIndexes,
    ) -> Result<Package, String> {
        // Snapshot config and foreign inputs before reading any of them, so even clients without watchers
        // detect a concurrent publication during configuration or graph loading on the next probe.
        let mut entry_inputs = ForeignProbe::entry_inputs(root);
        let config = read_config();
        let features = config.feature_request();
        // The open documents are the texts an editor shows, so the loader finds the official packages they import
        // even before the file is saved (`spec/packages.md`, PKG15).
        // Feature selection applies to package directories only; standalone files outside any package use defaults.
        let default_features = package::FeatureRequest::default();
        let request = if root.is_dir() { &features } else { &default_features };
        // Read before the graph is: a lockfile replaced in between then differs from these pins, and its change
        // notification loads the package again.
        let lock = read_lock(root)?;
        let mut workspace = package::load_for_tests_with_texts_and_features(root, texts, request)?;
        // Some clients do not send watched-file notifications. The normal bounded disk probe
        // tracks member manifests; add a root only if it supplies an imported constant (PKG65).
        for p in &workspace.packages {
            if p.uses_manifest_version()
                && let Some(dir) = &p.dir
                && workspace::inherits_version(dir)?
                && let Some(root) = workspace::root_of(dir)?
            {
                let path = root.join(workspace::MANIFEST);
                if !entry_inputs.iter().any(|(existing, _)| existing == &path) {
                    let stamp = FileStamp::read(&path);
                    // A concurrent edit between initial graph discovery and this stamp also forces
                    // a refresh. At the next poll an existing root cannot match a missing stamp.
                    let same =
                        package::parse_manifest(&dir.join(workspace::MANIFEST)).is_ok_and(|m| m.version == p.version);
                    entry_inputs.push((path, if same { stamp } else { None }));
                }
            }
        }
        package::rust_cache::attach(&mut workspace);
        let build_output = package::build_output::attach(&mut workspace);
        let mut overrides: HashMap<PathBuf, String> = HashMap::new();
        for p in &workspace.packages {
            for m in &p.modules {
                let path = package::source_path_text(&m.file);
                if !workspace.foreign.modules.contains_key(&path)
                    && !build_output.modules.contains(&path)
                    && let Some(text) = texts.get(&path)
                {
                    overrides.insert(m.file.clone(), text.clone());
                }
            }
        }
        let name = workspace.packages[workspace.entry_package].name.clone();
        let lint = workspace.packages[workspace.entry_package].lint.clone();
        let mut db =
            Db::from_workspace(&workspace, &overrides, Options { mode: EntryMode::Lint, ..Options::default() })?;
        // Never send unsaved text to the daemon or substitute a disk result for an open buffer.
        // Query validates text before reusing syntax, and the complete mode/graph before bodies.
        if let Some(path) = crate::SEED.with(|slot| slot.get()).and_then(|lookup| lookup(root))
            && db.seed_if_cold(&path)
            && std::env::var("CARROT_TRACE_DAEMON").as_deref() == Ok("1")
        {
            eprintln!("daemon: seeded language server from a resident checkpoint");
        }
        let mut package =
            Package::new(root, name, db, lint, shared_indexes, workspace.foreign, build_output, entry_inputs);
        package.config = config;
        package.pins = pins(lock.as_ref(), &package.packages);
        Ok(package)
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        root: &Path,
        name: String,
        db: Db,
        lint: Vec<(String, String, usize)>,
        shared_indexes: SharedIndexes,
        foreign: package::foreign_cache::Metadata,
        build_output: package::build_output::Attached,
        entry_inputs: ProbeInputs,
    ) -> Package {
        let modules = db.modules();
        let packages = db.packages();
        let foreign_probe = ForeignProbe::new(entry_inputs, &packages, &foreign, &build_output.inputs);
        Package {
            root: root.to_path_buf(),
            config: crate::server::Config::default(),
            name,
            db,
            analysis: None,
            last_good: None,
            dirty: true,
            modules,
            packages,
            foreign,
            build_output,
            foreign_probe,
            pins: Pins::new(),
            lint,
            published: Vec::new(),
            analyses: 0,
            lint_cache: None,
            good_texts: HashMap::new(),
            indexes: HashMap::new(),
            shared_indexes,
            all_items_cache: None,
            last_used: 0,
        }
    }

    pub fn foreign_inputs_changed(&mut self) -> bool {
        self.foreign_probe.changed()
    }

    /// Whether `carrot.lock` now pins this package's graph differently, or cannot be read.
    pub fn pins_changed(&self) -> bool {
        read_lock(&self.root).map_or(true, |lock| pins(lock.as_ref(), &self.packages) != self.pins)
    }

    pub fn has_file(&self, path: &str) -> bool {
        self.db.file_id(path).is_some()
    }

    /// The files of the entry package (the ones this package publishes diagnostics for), without the modules a
    /// build script generated under `target`.
    pub fn own_files(&self) -> Vec<String> {
        let entry = self.packages.iter().position(|p| p.is_entry).unwrap_or(0);
        let generated = self.packages[entry].dir.as_ref().map(|d| package::source_path_text(&d.join("target")));
        self.modules
            .iter()
            .filter(|m| {
                m.package == entry
                    && !self.foreign.modules.contains_key(&m.path)
                    && !self.build_output.modules.contains(&m.path)
                    && !generated.as_ref().is_some_and(|g| m.path.starts_with(g.as_str()))
            })
            .map(|m| m.path.clone())
            .collect()
    }

    /// Whether `path` is a build-script input or generated module this package reads.
    pub fn owns_build_output(&self, path: &str) -> bool {
        self.build_output.owns(path)
    }

    /// Whether `path` is one of the build-script modules attached to this package.
    pub fn is_build_generated(&self, path: &str) -> bool {
        self.build_output.modules.contains(path)
    }

    /// The files of every package except the embedded standard library.
    pub fn user_files(&self) -> Vec<String> {
        self.modules.iter().filter(|m| !self.packages[m.package].embedded).map(|m| m.path.clone()).collect()
    }

    pub fn module(&self, path: &str) -> Option<&ModuleInfo> {
        self.modules.iter().find(|m| m.path == path)
    }

    /// Sets a file's text. Returns whether it changed.
    pub fn set_text(&mut self, path: &str, text: &str) -> bool {
        if self.has_file(path) && !self.foreign.modules.contains_key(path) && self.db.set_file(path, text) {
            self.dirty = true;
            self.all_items_cache = None;
            return true;
        }
        false
    }

    /// Releases the stale fallback analysis kept for syntax-error recovery while editing.
    pub fn drop_stale(&mut self) {
        self.last_good = None;
        self.good_texts.clear();
    }

    /// Whether the current text of `path` imports an official package the database's layout does not have. A
    /// database opens with a fixed package set, so the server reloads when this is true: a new `use json` in an open
    /// file must load `json` (`spec/packages.md`, PKG15). A dependency's open file counts too. Only the file whose
    /// text changed is read: the others were current when the database opened, so reading every module of every
    /// package on each keystroke or open would make opening a large package quadratic.
    pub fn missing_official_import(&self, path: &str) -> bool {
        let Some(changed) = self.modules.iter().find(|m| m.path == path) else { return false };
        let index = changed.package;
        let package = &self.packages[index];
        if package.embedded {
            return false;
        }
        let Some(text) = self.db.file_text(path) else { return false };
        let wanted = package::implicit_uses(text);
        if wanted.is_empty() {
            return false;
        }
        let local: std::collections::BTreeSet<&str> = self
            .modules
            .iter()
            .filter(|m| m.package == index)
            .filter_map(|m| m.module.first().map(String::as_str))
            .collect();
        let foreign = package.dir.as_ref().and_then(|dir| self.foreign.aliases.get(dir));
        wanted.into_iter().any(|name| {
            name != package.name
                && !local.contains(name.as_str())
                && !foreign.is_some_and(|aliases| aliases.contains(&name))
                && !package.deps.iter().any(|(dep, _)| dep == &name)
        })
    }

    /// Analyzes the package if its inputs changed since the last analysis.
    pub fn analyze(&mut self) -> Result<&Analysis, Cancelled> {
        if self.dirty || self.analysis.is_none() {
            let analysis = self.db.analyze()?;
            self.analyses += 1;
            self.dirty = false;
            if analysis.program.is_some() {
                // The good analysis is kept separately only while the latest one has no program.
                self.last_good = None;
                self.good_texts = self.snapshot_texts();
            } else if let Some(previous) = self.analysis.take().filter(|a| a.program.is_some()) {
                self.last_good = Some((Rc::new(previous), std::mem::take(&mut self.good_texts)));
            }
            self.analysis = Some(analysis);
        }
        Ok(self.analysis.as_ref().expect("analyzed above"))
    }

    /// The current text of every file outside the standard library.
    fn snapshot_texts(&self) -> Texts {
        self.user_files()
            .into_iter()
            .filter_map(|p| {
                let text = self.db.file_text_rc(&p)?;
                Some((p, text))
            })
            .collect()
    }

    /// The analysis to answer from: the latest when it has a typed program (a partial one beside a syntax error is
    /// current for every statement the parser kept), else the last good one, with the texts it was computed on
    /// (`None` for the latest, whose texts are current).
    pub fn program_analysis(&self) -> Option<(&Analysis, Option<&Texts>)> {
        match &self.analysis {
            Some(a) if a.has_types() => Some((a, None)),
            _ => self.last_good.as_ref().map(|(a, texts)| (&**a, Some(texts))),
        }
    }

    /// The last good analysis, when the latest one is partial: it still knows what a statement the parser dropped
    /// (the one being typed) said, for the answers that map across the edit.
    pub fn older_analysis(&self) -> Option<(&Analysis, &Texts)> {
        match (&self.analysis, &self.last_good) {
            (Some(a), Some((old, texts))) if a.is_partial() => Some((&**old, texts)),
            _ => None,
        }
    }

    /// The analysis of the current texts with a program, if the latest one is current.
    pub fn current(&self) -> Option<&Analysis> {
        self.analysis.as_ref().filter(|a| a.program.is_some() && !self.dirty)
    }

    /// The analysis of the current texts that answers position queries (types, resolution, locals): like
    /// [`Package::current`], but a partial program beside a syntax error counts (`spec/lsp.md`, LS21).
    pub fn current_typed(&self) -> Option<&Analysis> {
        self.analysis.as_ref().filter(|a| a.has_types() && !self.dirty)
    }

    pub fn text(&self, path: &str) -> Option<&str> {
        if path == builtins::PATH {
            return Some(&builtins::get().text);
        }
        self.db.file_text(path)
    }

    /// The syntax index of a file at its current text.
    pub fn index(&mut self, path: &str) -> Option<Rc<FileIndex>> {
        if path == builtins::PATH {
            if let Some(ix) = self.shared_indexes.borrow().get(path) {
                return Some(ix.clone());
            }
            let ix = Rc::new(builtins::get().index.clone());
            self.shared_indexes.borrow_mut().insert(path.to_string(), ix.clone());
            return Some(ix);
        }
        if path.starts_with("<std>/") {
            if let Some(ix) = self.shared_indexes.borrow().get(path) {
                return Some(ix.clone());
            }
            let text = self.db.file_text(path)?;
            let mut diags = Diagnostics::default();
            let ast = carrot_syntax::parse(FileId(0), text, &mut diags);
            let mut ix = FileIndex::new(&ast, text);
            if path == builtins::ITER_PATH {
                ix.add_iterator_methods();
            }
            let ix = Rc::new(ix);
            self.shared_indexes.borrow_mut().insert(path.to_string(), ix.clone());
            return Some(ix);
        }
        let parsed = self.db.syntax(path)?;
        if let Some((p, index)) = self.indexes.get(path)
            && Rc::ptr_eq(p, &parsed)
        {
            return Some(index.clone());
        }
        let index = Rc::new(FileIndex::new(&parsed.ast, &parsed.text));
        self.indexes.insert(path.to_string(), (parsed, index.clone()));
        Some(index)
    }

    /// Every item of every file of the package, the standard library's and the built-ins' included.
    /// Cached until a file's text changes, so repeated requests share the list without cloning.
    pub fn all_items(&mut self) -> Rc<Vec<(String, Item)>> {
        if let Some(all) = &self.all_items_cache {
            return all.clone();
        }
        let mut paths: Vec<String> = self.modules.iter().map(|m| m.path.clone()).collect();
        paths.push(builtins::PATH.to_string());
        let mut out = Vec::new();
        for path in paths {
            if let Some(ix) = self.index(&path) {
                out.extend(ix.items.iter().map(|i| (path.clone(), i.clone())));
            }
        }
        let all = Rc::new(out);
        self.all_items_cache = Some(all.clone());
        all
    }

    /// The parsed tree of a file at its current text.
    pub fn parsed(&mut self, path: &str) -> Option<Rc<Parsed>> {
        self.db.syntax(path)
    }

    /// The package a file belongs to (an index into [`Package::packages`]).
    pub fn package_of(&self, path: &str) -> Option<usize> {
        self.module(path).map(|m| m.package)
    }

    /// Includes declared aliases whose verified sources have not been prepared yet.
    pub fn foreign_aliases(&self, from: usize) -> Option<&std::collections::BTreeSet<String>> {
        self.packages.get(from)?.dir.as_ref().and_then(|dir| self.foreign.aliases.get(dir))
    }

    /// The file of module `segments` reached from a file of package `from`: a module of the same package, or a
    /// module of a dependency named by the first segment (the dependency's root module when nothing follows).
    pub fn module_file(&self, from: usize, segments: &[String]) -> Option<String> {
        if segments.is_empty() {
            return None;
        }
        if let Some(m) = self.modules.iter().find(|m| m.package == from && m.module == segments) {
            return Some(m.path.clone());
        }
        let (dep, rest) = segments.split_first()?;
        let &(_, target) = self.packages.get(from)?.deps.iter().find(|(name, _)| name == dep)?;
        if rest.is_empty() {
            return self.packages[target].root_file.clone();
        }
        self.modules.iter().find(|m| m.package == target && m.module == rest).map(|m| m.path.clone())
    }

    /// Every module file reachable from package `from` with the path that names it: its own modules and its
    /// dependencies' (as `dep.module`, and `dep` for a root module).
    pub fn visible_modules(&self, from: usize) -> Vec<(Vec<String>, String)> {
        let mut out: Vec<(Vec<String>, String)> = Vec::new();
        for m in self.modules.iter().filter(|m| m.package == from && !m.module.is_empty()) {
            out.push((m.module.clone(), m.path.clone()));
        }
        if let Some(p) = self.packages.get(from) {
            for (name, target) in &p.deps {
                if let Some(root) = &self.packages[*target].root_file {
                    out.push((vec![name.clone()], root.clone()));
                }
                // The dependency's root module is the dependency's own name, not a module below it.
                let root = self.packages[*target].root_file.as_deref();
                for m in self.modules.iter().filter(|m| m.package == *target && Some(m.path.as_str()) != root) {
                    let mut path = vec![name.clone()];
                    path.extend(m.module.iter().cloned());
                    if !out.iter().any(|(p, _)| *p == path) {
                        out.push((path, m.path.clone()));
                    }
                }
            }
            // An official package is available to `use` without a manifest entry, so completion offers every one
            // that is not already loaded and does not collide with a module of this package (PKG15).
            let package_name = self.packages[from].name.clone();
            let deps = self.packages[from].deps.clone();
            for name in package::official_names() {
                let taken = name == package_name
                    || self.foreign_aliases(from).is_some_and(|aliases| aliases.contains(&name))
                    || deps.iter().any(|(dep, _)| dep == &name)
                    || self.modules.iter().any(|m| m.package == from && m.module.first() == Some(&name))
                    || out.iter().any(|(path, _)| path.len() == 1 && path[0] == name);
                if !taken {
                    out.push((vec![name], String::new()));
                }
            }
        }
        out
    }
}

/// The path of a file as the databases spell it: canonical when it exists, without Windows' verbatim prefix.
pub fn path_key(path: &Path) -> String {
    package::source_path_text(&canonical_or_nearest(path))
}

/// The canonical path, or, for a path that does not exist yet (the target of a rename), the canonical form of its
/// nearest existing ancestor with the missing names appended, so it spells the same as the paths of the files beside it.
fn canonical_or_nearest(path: &Path) -> PathBuf {
    if let Ok(found) = path.canonicalize() {
        return found;
    }
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut missing = Vec::new();
    let mut ancestor = path.as_path();
    while let (Some(parent), Some(name)) = (ancestor.parent(), ancestor.file_name()) {
        missing.push(name.to_os_string());
        if let Ok(found) = parent.canonicalize() {
            return missing.iter().rev().fold(found, |dir, name| dir.join(name));
        }
        ancestor = parent;
    }
    path
}

/// Project configuration layers, in precedence order: workspace first, then the member.
/// Standalone source files have no checked-in package configuration.
pub fn project_config_paths(root: &Path) -> Vec<PathBuf> {
    if !root.is_dir() {
        return Vec::new();
    }
    let mut paths = Vec::new();
    if let Ok(Some(workspace)) = workspace::root_of(root)
        && workspace != root
    {
        paths.push(workspace.join("carrot-lsp.json"));
    }
    paths.push(root.join("carrot-lsp.json"));
    paths
}

/// The root a file belongs to: the nearest directory above it with a `carrot.toml`, or the file itself.
pub fn root_of(path: &Path) -> PathBuf {
    match package::manifest_dir(path) {
        Some(dir) => dir.canonicalize().unwrap_or(dir),
        None => path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
    }
}

/// The package directories under a workspace folder: the folder itself when it has a `carrot.toml`, and every
/// directory below it that has one, skipping `target`, hidden directories, and `node_modules`.
pub fn discover(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(folder, 0, &mut out);
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    // A virtual workspace root has no package of its own (WS18): its members are found below it.
    if dir.join("carrot.toml").is_file() && !carrot_query::package::is_virtual_root(dir) {
        out.push(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
    }
    if depth >= 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !name.starts_with('.') && name != "target" && name != "node_modules"
        })
        .collect();
    dirs.sort();
    for d in dirs {
        walk(&d, depth + 1, out);
    }
}

/// Where the embedded standard library's files are written so an editor can open them: `<temp>/carrot-lsp-std-<v>`.
pub fn std_dir() -> PathBuf {
    std::env::temp_dir().join(format!("carrot-lsp-std-{}", env!("CARGO_PKG_VERSION")))
}

/// The installed standard-library sources of the toolchain this server runs from: `<toolchain>/lib/std/src`, which
/// the `std-src` component installs. The toolchain proxy names the toolchain in `CARROT_TOOLCHAIN_DIR`
/// (`spec/toolchain.md` TC10).
pub fn toolchain_std_dir() -> Option<PathBuf> {
    toolchain_std_dir_in(std::env::var_os("CARROT_TOOLCHAIN_DIR").map(PathBuf::from).as_deref())
}

fn toolchain_std_dir_in(toolchain: Option<&Path>) -> Option<PathBuf> {
    toolchain.map(|dir| dir.join("lib").join("std").join("src")).filter(|dir| dir.is_dir())
}

/// The file on disk that shows `<std>/name.ct`: the toolchain's installed source when it has exactly this text,
/// otherwise a file under [`std_dir`], written when it is missing or out of date.
pub fn std_file(path: &str, text: &str) -> Option<PathBuf> {
    let name = path.strip_prefix("<std>/")?;
    if let Some(installed) = toolchain_std_dir().map(|dir| dir.join(name))
        && std::fs::read_to_string(&installed).ok().as_deref() == Some(text)
    {
        return Some(installed);
    }
    let dir = std_dir();
    let file = dir.join(name);
    if std::fs::read_to_string(&file).ok().as_deref() != Some(text) {
        std::fs::create_dir_all(&dir).ok()?;
        let tmp = dir.join(format!(".{name}.{}", std::process::id()));
        std::fs::write(&tmp, text).ok()?;
        std::fs::rename(&tmp, &file).ok()?;
    }
    Some(file)
}

/// The `<std>/name.ct` path a file returned by [`std_file`] stands for.
pub fn std_path_of(path: &Path) -> Option<String> {
    std_path_in(path, &[Some(std_dir()), toolchain_std_dir()])
}

fn std_path_in(path: &Path, dirs: &[Option<PathBuf>]) -> Option<String> {
    let parent = path.parent()?;
    let parent = parent.canonicalize().unwrap_or_else(|_| parent.to_path_buf());
    let known = dirs.iter().flatten().any(|dir| dir.canonicalize().unwrap_or_else(|_| dir.clone()) == parent);
    if !known {
        return None;
    }
    Some(format!("<std>/{}", path.file_name()?.to_str()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_publication_during_graph_load_cannot_hide_behind_fresh_probe_stamps() {
        let root = std::env::temp_dir().join(format!("carrot-lsp-probe-load-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let stamps = ForeignProbe::entry_inputs(&root);
        // Model graph construction interleaved with a successful terminal add. The files are published
        // after their old snapshot was read but before the Package builds its polling state.
        let index = package::foreign_cache::index_path(&root, carrot_tir::target::current().triple());
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        for path in [root.join("carrot.toml"), root.join(package::foreign_cache::LOCK), index] {
            std::fs::write(path, "published").unwrap();
        }
        let mut probe =
            ForeignProbe::new(stamps, &[], &package::foreign_cache::Metadata::default(), &Default::default());
        probe.checked -= FOREIGN_PROBE_INTERVAL;
        assert!(probe.changed());
        let mut current =
            ForeignProbe::new(ForeignProbe::entry_inputs(&root), &[], &Default::default(), &Default::default());
        current.checked -= FOREIGN_PROBE_INTERVAL;
        assert!(!current.changed(), "an unchanged snapshot must not reload the graph");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn project_configuration_written_during_load_is_not_hidden_by_fresh_stamps() {
        let root = std::env::temp_dir().join(format!("carrot-lsp-config-probe-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("carrot.toml"), "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n").unwrap();
        std::fs::write(root.join("src/main.ct"), "fn main() {}\n").unwrap();
        let mut package = Package::load(
            &root,
            &HashMap::new(),
            || {
                std::fs::write(root.join("carrot-lsp.json"), r#"{"codeLens":{"enabled":false}}"#).unwrap();
                crate::server::Config::default()
            },
            SharedIndexes::default(),
        )
        .unwrap();
        package.foreign_probe.checked -= FOREIGN_PROBE_INTERVAL;
        assert!(package.foreign_inputs_changed(), "a config file appearing during load must be observed");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn folder_discovery_skips_a_virtual_root() {
        // WS18: a folder is one package per member, and a virtual root is not a package.
        let folder = std::env::temp_dir().join(format!("carrot-lsp-discovery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for (dir, manifest) in [("app", "[package]\nname = \"app\"\n"), ("lib", "[package]\nname = \"lib\"\n")] {
            std::fs::create_dir_all(folder.join(dir).join("src")).unwrap();
            std::fs::write(folder.join(dir).join("carrot.toml"), manifest).unwrap();
        }
        std::fs::write(folder.join("carrot.toml"), "[workspace]\nmembers = [\"app\", \"lib\"]\n").unwrap();
        let found = discover(&folder);
        let root = folder.canonicalize().unwrap();
        assert_eq!(found, vec![root.join("app"), root.join("lib")]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_toolchain_with_std_src_supplies_the_std_files() {
        let toolchain = std::env::temp_dir().join(format!("carrot-lsp-toolchain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&toolchain);
        assert_eq!(toolchain_std_dir_in(Some(&toolchain)), None);
        assert_eq!(toolchain_std_dir_in(None), None);
        let src = toolchain.join("lib").join("std").join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("list.ct"), "// std\n").unwrap();
        assert_eq!(toolchain_std_dir_in(Some(&toolchain)), Some(src.clone()));
        let dirs = [Some(std_dir()), Some(src.clone())];
        assert_eq!(std_path_in(&src.join("list.ct"), &dirs).as_deref(), Some("<std>/list.ct"));
        assert_eq!(std_path_in(&toolchain.join("list.ct"), &dirs), None);
        std::fs::remove_dir_all(&toolchain).unwrap();
    }
}
