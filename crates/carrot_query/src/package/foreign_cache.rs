//! Shared disk interface for bindings prepared by the CLI. This reader is offline and never spawns a process.
//! Checksums bind local snapshots to their manifest and lock, but do not grant trust to downloaded code.

use super::Manifest;
use carrot_json::json::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const LOCK: &str = "carrot.foreign.lock";
pub const INDEX: &str = "index.json";
pub const SCHEMA: u32 = 1;
const ROOT: &str = "target/carrot/foreign/v1";
const INDEX_LIMIT: usize = 2 * 1024 * 1024;
const FILE_LIMIT: usize = 4 * 1024 * 1024;
const SOURCE_BUDGET: usize = 32 * 1024 * 1024;
const MODULE_LIMIT: usize = 256;
/// Maximum optional verified upstream definition links per generated module, independent of the package count.
pub const MAX_ORIGINS: usize = 8192;
const MANIFEST_LIMIT: usize = INDEX_LIMIT;
const LOCK_LIMIT: usize = FILE_LIMIT;

#[derive(Default)]
pub struct Snapshot {
    pub bindings: Vec<Binding>,
    pub issues: Vec<Issue>,
}

/// Editor-facing cache metadata. Source text stays in the corresponding ModuleFile.
#[derive(Default)]
pub struct Metadata {
    /// Verified registry Rust bindings, distinguished from incidental files under the build directory.
    /// The documentation command can publish these imported modules without scanning the cache.
    pub rust_binding_files: BTreeSet<PathBuf>,
    pub modules: BTreeMap<String, BTreeMap<String, Origin>>,
    pub aliases: BTreeMap<PathBuf, BTreeSet<String>>,
    /// Exact path-binding inputs, including not-yet-produced artifacts and custom target directories.
    pub rust_inputs: BTreeSet<PathBuf>,
    /// A source-locked package checkout may cache generated artifacts but may not change its foreign lock.
    pub immutable: BTreeSet<PathBuf>,
    pub issues: Vec<Issue>,
}

pub struct Binding {
    pub alias: String,
    pub path: PathBuf,
    pub source: String,
    pub origins: BTreeMap<String, Origin>,
}

pub struct Issue {
    pub manifest: PathBuf,
    /// The one-based line of the dependency declaration.
    pub line: usize,
    pub alias: String,
    pub code: &'static str,
    pub message: String,
}

/// A possible upstream definition. Read and verify it only when requested, not on completion or package load.
pub struct Origin {
    base: PathBuf,
    file: PathBuf,
    sha256: String,
    line: u32,
    column: u32,
}

impl Origin {
    /// An upstream location in the manifest-declared crate. Keep the path lexical and bounded at lookup.
    pub(super) fn path_crate(base: &Path, file: PathBuf, sha256: &str, line: u32, column: u32) -> Self {
        Self { base: base.to_path_buf(), file, sha256: sha256.to_owned(), line, column }
    }

    /// Returns the staged path and byte position, verified against the source map's UTF-16 line/column and digest.
    pub fn location(&self) -> Option<(PathBuf, String, u32)> {
        let data = checked_file(&self.base, &self.file, &self.sha256, FILE_LIMIT).ok()?;
        let source = String::from_utf8(data).ok()?;
        let line = self.line.checked_sub(1)? as usize;
        let column = self.column.checked_sub(1)?;
        let mut start = 0;
        let mut lines = source.split_inclusive('\n');
        for _ in 0..line {
            start += lines.next()?.len();
        }
        let text = lines.next()?;
        let text = text.trim_end_matches(['\r', '\n']);
        let (mut width, mut offset) = (0, 0);
        for ch in text.chars() {
            if width == column {
                break;
            }
            width += ch.len_utf16() as u32;
            offset += ch.len_utf8();
        }
        (width == column).then(|| (self.base.join(&self.file), source, (start + offset) as u32))
    }
}

/// The index is intentionally project-local for the CLI and editor even with an out-of-tree build directory.
pub fn index_path(dir: &Path, target: &str) -> PathBuf {
    dir.join(ROOT).join(target).join(INDEX)
}

/// The package directory that owns this reserved cache directory.
pub fn cache_owner(path: &Path) -> Option<&Path> {
    if !path.ends_with(Path::new(ROOT)) {
        return None;
    }
    path.ancestors().nth(Path::new(ROOT).components().count())
}

/// The owning project of a watched generated file (including the index itself).
pub fn project_for_artifact(path: &Path) -> Option<&Path> {
    path.ancestors().skip(1).find_map(cache_owner)
}

/// Reads the cache for one resolved manifest and canonical target triple. A missing/stale/corrupt cache keeps the
/// workspace loadable: good modules stay available and the caller can surface actionable diagnostics.
pub fn load(dir: &Path, manifest: &Manifest, target: &str) -> Snapshot {
    let mut snapshot = Snapshot::default();
    if manifest.foreign.is_empty() {
        return snapshot;
    }
    let manifest_path = dir.join("carrot.toml");
    for dependency in manifest.foreign.iter().filter(|d| d.matches_target(target) && !d.kind.supports_target(target)) {
        snapshot.issues.push(Issue {
            manifest: manifest_path.clone(),
            line: dependency.line,
            alias: dependency.alias.clone(),
            code: carrot_diag::Code::FOREIGN_DEPENDENCY.0,
            message: format!(
                "Foreign {} dependency `{}` does not support target `{target}`.",
                dependency.kind.name(),
                dependency.alias
            ),
        });
    }
    let requested: BTreeMap<&str, usize> =
        manifest.foreign.iter().filter(|d| d.active_on(target)).map(|d| (d.alias.as_str(), d.line)).collect();
    if requested.is_empty() {
        return snapshot;
    }
    let fetch = if target == carrot_tir::target::Target::host().triple() {
        "carrot fetch".to_string()
    } else {
        let spelling = if target == "wasm32-unknown-unknown" { "wasm32-browser" } else { target };
        format!("carrot fetch --target {spelling}")
    };
    let report = |alias: &str, message: &str| Issue {
        manifest: manifest_path.clone(),
        line: requested.get(alias).copied().unwrap_or(1),
        alias: alias.to_string(),
        code: "foreign-cache",
        message: format!(
            "Foreign dependency `{alias}`: {message} for `{target}`. Prepare bindings with `{fetch}` from this project."
        ),
    };
    let Some(target_dir) = relative(target).filter(|path| path.components().count() == 1) else {
        return snapshot;
    };
    let cache_dir = Path::new(ROOT).join(target_dir);
    let index = || {
        let index = bounded_read(dir, &cache_dir.join(INDEX), INDEX_LIMIT).map_err(|_| "no readable binding index")?;
        let text = std::str::from_utf8(&index).map_err(|_| "invalid binding index encoding")?;
        let index = Json::parse_strict(text).map_err(|_| "invalid binding index JSON")?;
        if index.get("schema").as_u32() != Some(SCHEMA) {
            return Err("unsupported binding index schema");
        }
        let manifest_bytes =
            bounded_read(dir, Path::new("carrot.toml"), MANIFEST_LIMIT).map_err(|_| "cannot verify the manifest")?;
        let lock = bounded_read(dir, Path::new(LOCK), LOCK_LIMIT).map_err(|_| "cannot verify the foreign lockfile")?;
        if !matches_digest(index.get("manifest_sha256"), &manifest_bytes)
            || !matches_digest(index.get("lock_sha256"), &lock)
        {
            return Err("bindings are stale after a manifest or lockfile change");
        }
        match index.get("modules") {
            Json::Arr(modules) if modules.len() <= MODULE_LIMIT => Ok(modules.clone()),
            _ => Err("invalid or oversized module list"),
        }
    };
    let modules = match index() {
        Ok(modules) => modules,
        Err(message) => {
            snapshot.issues.extend(requested.keys().map(|alias| report(alias, message)));
            return snapshot;
        }
    };
    let mut seen = BTreeSet::new();
    let mut entries = BTreeMap::new();
    for entry in &modules {
        if let Some(alias) = entry.get("alias").as_str().filter(|alias| requested.contains_key(alias)) {
            if seen.insert(alias) {
                entries.insert(alias, entry);
            } else {
                entries.remove(alias);
            }
        }
    }
    let mut budget = SOURCE_BUDGET;
    let mut origin_budget = SOURCE_BUDGET;
    for alias in requested.keys().copied() {
        let Some(entry) = entries.get(alias) else {
            snapshot.issues.push(report(alias, "no verified binding module"));
            continue;
        };
        let Some(binding) = read_binding(dir, &cache_dir, alias, entry, budget.min(FILE_LIMIT), &mut origin_budget)
        else {
            snapshot.issues.push(report(alias, "no verified binding module"));
            continue;
        };
        // A provider can publish a verified stub before a trusted native build emits its declarations.
        if let Some(note) =
            entry.get("note").as_str().filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        {
            snapshot.issues.push(Issue {
                manifest: manifest_path.clone(),
                alias: alias.to_string(),
                line: requested[alias],
                code: "foreign-deferred",
                message: note.to_owned(),
            });
        }
        if let Some(note) = entry
            .get("warning")
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        {
            snapshot.issues.push(Issue {
                manifest: manifest_path.clone(),
                alias: alias.to_string(),
                line: requested[alias],
                code: "foreign-note",
                message: note.to_owned(),
            });
        }
        budget -= binding.source.len();
        snapshot.bindings.push(binding);
    }
    snapshot
}

fn read_binding(
    base: &Path,
    cache: &Path,
    alias: &str,
    entry: &Json,
    max_len: usize,
    origin_budget: &mut usize,
) -> Option<Binding> {
    let file = cache.join(in_module(alias, entry.get("file"))?);
    if file.extension()?.to_str()? != "ct" {
        return None;
    }
    let path = base.join(&file);
    let data = checked_file(base, &file, entry.get("sha256").as_str()?, max_len).ok()?;
    let source = String::from_utf8(data).ok()?;
    let mut origins = BTreeMap::new();
    let external = (|| {
        let pointer = entry.get("origin_map");
        let path = cache.join(in_module(alias, pointer.get("file"))?);
        if path.extension()?.to_str()? != "json" {
            return None;
        }
        let bytes =
            checked_file(base, &path, pointer.get("sha256").as_str()?, (*origin_budget).min(FILE_LIMIT)).ok()?;
        *origin_budget -= bytes.len();
        Json::parse_strict(std::str::from_utf8(&bytes).ok()?).ok()
    })();
    let rows = if entry.get("origin_map").is_null() {
        entry.get("origins").as_array()
    } else {
        external.as_ref().map(Json::as_array).unwrap_or_default()
    };
    for info in rows.iter().take(MAX_ORIGINS) {
        if let Some((item, origin)) = origin(base, cache, alias, info) {
            origins.entry(item).or_insert(origin);
        }
    }
    Some(Binding { alias: alias.to_string(), path, source, origins })
}

fn origin(base: &Path, cache: &Path, alias: &str, info: &Json) -> Option<(String, Origin)> {
    let file = cache.join(in_module(alias, info.get("file"))?);
    let line = info.get("line").as_u32().filter(|n| *n > 0)?;
    let column = info.get("column").as_u32().filter(|n| *n > 0)?;
    let sha256 = info.get("sha256").as_str()?;
    let item = info.get("item").as_str().filter(|s| !s.is_empty())?;
    Some((item.to_string(), Origin { base: base.to_path_buf(), file, sha256: sha256.to_string(), line, column }))
}

pub(super) fn matches_digest(value: &Json, data: &[u8]) -> bool {
    value.as_str().is_some_and(|expected| valid_digest(expected) && expected == carrot_sha256::hex(data))
}

pub(super) fn valid_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn checked_file(base: &Path, file: &Path, sha256: &str, limit: usize) -> Result<Vec<u8>, ()> {
    if !valid_digest(sha256) {
        return Err(());
    }
    let data = bounded_read(base, file, limit)?;
    (sha256 == carrot_sha256::hex(&data)).then_some(data).ok_or(())
}

fn in_module(alias: &str, value: &Json) -> Option<PathBuf> {
    let path = value.as_str()?;
    let (parent, _) = path.split_once('/')?;
    if parent != alias {
        return None;
    }
    relative(path)
}

/// Reject paths that mean different things on Windows/Unix, rather than normalizing traversal.
pub(super) fn relative(path: &str) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for name in path.split('/') {
        if name.is_empty()
            || name.ends_with(['.', ' '])
            || name.contains(['\\', ':'])
            || name.chars().any(char::is_control)
        {
            return None;
        }
        result.push(name);
    }
    Some(result)
}

pub(super) fn bounded_read(base: &Path, file: &Path, limit: usize) -> Result<Vec<u8>, ()> {
    // All callers supply a normalized relative path. Refuse symlinks, special files, and paths outside this cache.
    let mut resolved = base.to_path_buf();
    for part in file.components() {
        resolved.push(part.as_os_str());
        if resolved.symlink_metadata().map_err(|_| ())?.file_type().is_symlink() {
            return Err(());
        }
    }
    let resolved = resolved.canonicalize().map_err(|_| ())?;
    if !resolved.starts_with(base.canonicalize().map_err(|_| ())?) {
        return Err(());
    }
    let meta = resolved.metadata().map_err(|_| ())?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(());
    }
    let mut data = Vec::new();
    fs::File::open(&resolved).map_err(|_| ())?.take(limit as u64 + 1).read_to_end(&mut data).map_err(|_| ())?;
    (data.len() <= limit).then_some(data).ok_or(())
}
