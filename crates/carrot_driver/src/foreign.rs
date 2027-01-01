//! Registry dependency preparation. Passive registry resolution supplies data and bindings, never build scripts.
//! Only explicit native builds, or an explicit add of the selected Rust crate, grant Cargo execution.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use carrot_lsp::json::Json;
use carrot_query::package::foreign::{Dependency, Kind, OptionValue};

// Each provider owns just its resolver and generator, while the driver owns the durable lock and index.
pub(crate) mod bundle;
mod crates;
pub(crate) mod edit;
mod file_uri;
pub(crate) use file_uri::{file_path_url, file_url_path};
mod maven;
mod npm;
mod nuget;
mod prepare_txn;
mod pypi;
mod swiftpm;
use prepare_txn::{Change, ProjectPlan, Refresh, read_optional};

#[derive(Clone, Copy)]
pub(super) struct Context<'a> {
    pub project: &'a Path,
    /// Stable content namespace for this declaration and target beneath the project cache.
    pub cache: &'a Path,
    pub target: &'a str,
    pub offline: bool,
    pub locked: bool,
    /// Pinned graph for this dependency and target. A nonempty graph may not silently change.
    pub previous: &'a [Artifact],
    /// Exact Rust toolchain from the authoritative manifest (including an uncommitted edit).
    pub rust_toolchain: Option<&'a str>,
    /// Permits native Rust documentation/proc macro/build-script execution for this specific crate.
    pub generate_rust: bool,
    pub generate_swift: bool,
    /// Permits native compilation of linkable adapters for an explicit build, not check/fetch/add.
    pub build: bool,
    pub release: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Artifact {
    pub package: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub dependencies: Vec<String>,
    pub nuget: Option<NugetPin>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct NugetPin {
    pub feed: String,
    pub sha512: String,
    pub reference_framework: String,
    pub runtime_framework: String,
    pub reference_assets: Vec<String>,
    pub runtime_assets: Vec<String>,
}

#[derive(Default)]
pub(super) struct Prepared {
    pub source: String,
    pub artifacts: Vec<Artifact>,
    pub origin: Option<String>,
    pub origins: Vec<Origin>,
    pub diagnostic_note: Option<String>,
    pub warning_note: Option<String>,
    pub inputs: Vec<PathBuf>,
    pub link_libs: Vec<String>,
    pub link_workspaces: Vec<crate::TempDir>,
    pub browser: Option<PathBuf>,
}

pub(super) struct Origin {
    pub item: String,
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
}

pub(super) fn digest(bytes: &[u8]) -> String {
    carrot_sha256::hex(bytes)
}

pub(super) fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let path_error = |error: std::io::Error| format!("reading {}: {error}", path.display());
    let info = fs::symlink_metadata(path).map_err(path_error)?;
    if !info.is_file() || info.len() > limit as u64 {
        return Err(format!("{} is not a regular file within the size limit", path.display()));
    }
    let mut data = Vec::new();
    File::open(path).map_err(path_error)?.take(limit as u64 + 1).read_to_end(&mut data).map_err(path_error)?;
    if data.len() > limit {
        return Err(format!("{} exceeds the size limit", path.display()));
    }
    Ok(data)
}

const LOCK: &str = "carrot.foreign.lock";
const SCHEMA: u32 = 1;
const CACHE: &str = "target/carrot/foreign/v1";
const LOCK_LIMIT: usize = 4 * 1024 * 1024;
const MANIFEST_LIMIT: usize = 2 * 1024 * 1024;
const INDEX_LIMIT: usize = 2 * 1024 * 1024;
const MAX_TRANSACTION_BYTES: usize = 64 * 1024 * 1024;
const SOURCE_LIMIT: usize = 4 * 1024 * 1024;
const TOTAL_SOURCE_LIMIT: usize = 32 * 1024 * 1024;
const MAX_GROUPS: usize = 4096;
const MAX_ARTIFACTS: usize = 8192;

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Key {
    target: String,
    kind: Kind,
    alias: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Pin {
    config: String,
    artifacts: Vec<Artifact>,
}

type Lock = BTreeMap<Key, Pin>;

#[derive(Clone, Copy)]
pub(super) struct Mode {
    pub offline: bool,
    pub locked: bool,
    pub build: bool,
    pub release: bool,
    pub sync_native: bool,
    pub immutable: bool,
}

#[derive(Default)]
pub(super) struct Outcome {
    pub inputs: Vec<String>,
    pub link_libs: Vec<String>,
    pub link_workspaces: Vec<crate::TempDir>,
    pub aliases: usize,
    notes: Vec<(PathBuf, usize, String)>,
}

impl Outcome {
    pub(super) fn extend(&mut self, other: Self) {
        push_unique(&mut self.inputs, other.inputs);
        push_unique(&mut self.link_libs, other.link_libs);
        self.link_workspaces.extend(other.link_workspaces);
        self.aliases += other.aliases;
        self.notes.extend(other.notes);
    }
}

fn push_unique<T: Ord + Clone>(into: &mut Vec<T>, from: impl IntoIterator<Item = T>) {
    let mut have: BTreeSet<T> = into.iter().cloned().collect();
    into.extend(from.into_iter().filter(|item| have.insert(item.clone())));
}

fn fingerprint(dep: &Dependency) -> String {
    let opts = dep
        .options
        .iter()
        .map(|(key, value)| {
            let value = match value {
                OptionValue::Text(s) => Json::from(s.as_str()),
                OptionValue::Flag(b) => Json::from(*b),
                OptionValue::List(items) => Json::Arr(items.iter().map(|s| Json::from(s.as_str())).collect()),
            };
            (key.clone(), value)
        })
        .collect();
    digest(
        Json::obj()
            .with("kind", dep.kind.name())
            .with("alias", dep.alias.as_str())
            .with("package", dep.package.as_str())
            .with("requirement", dep.version.as_str())
            .with("options", Json::Obj(opts))
            .to_text()
            .as_bytes(),
    )
}

fn locked_artifact(a: &Artifact) -> Json {
    let value = Json::obj()
        .with("package", a.package.as_str())
        .with("version", a.version.as_str())
        .with("source", a.source.as_str())
        .with("sha256", a.sha256.as_str())
        .with("dependencies", Json::Arr(a.dependencies.iter().map(|dep| Json::from(dep.as_str())).collect()));
    if let Some(n) = &a.nuget {
        value.with(
            "nuget",
            Json::obj()
                .with("feed", n.feed.as_str())
                .with("sha512", n.sha512.as_str())
                .with("reference_framework", n.reference_framework.as_str())
                .with("runtime_framework", n.runtime_framework.as_str())
                .with(
                    "reference_assets",
                    Json::Arr(n.reference_assets.iter().map(|s| Json::from(s.as_str())).collect()),
                )
                .with("runtime_assets", Json::Arr(n.runtime_assets.iter().map(|s| Json::from(s.as_str())).collect())),
        )
    } else {
        value
    }
}

fn lock_text(lock: &Lock) -> String {
    let groups = lock
        .iter()
        .map(|(key, pin)| {
            Json::obj()
                .with("target", key.target.as_str())
                .with("kind", key.kind.name())
                .with("alias", key.alias.as_str())
                .with("config_sha256", pin.config.as_str())
                .with("artifacts", Json::Arr(pin.artifacts.iter().map(locked_artifact).collect()))
        })
        .collect();
    format!("{}\n", Json::obj().with("schema", SCHEMA).with("groups", Json::Arr(groups)).to_pretty())
}

fn is_hex_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn json_text<'a>(j: &'a Json, field: &str) -> Result<&'a str, String> {
    j.get(field).as_str().filter(|s| !s.is_empty()).ok_or_else(|| format!("missing or invalid `{field}`"))
}

fn json_array<'a>(j: &'a Json, field: &str, limit: usize) -> Result<&'a [Json], String> {
    match j.get(field) {
        Json::Arr(a) if a.len() <= limit => Ok(a),
        _ => Err(format!("missing or oversized array `{field}`")),
    }
}

fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn canonical_graph(graph: &mut [Artifact]) -> Result<(), String> {
    if graph.is_empty() || graph.len() > MAX_ARTIFACTS {
        return Err("missing or oversized artifact graph".into());
    }
    let valid = |text: &str, max| !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control);
    let mut ids = BTreeSet::new();
    for a in graph.iter() {
        if !valid(&a.package, 2048)
            || !valid(&a.version, 256)
            || !valid(&a.source, 4096)
            || !is_hex_hash(&a.sha256)
            || !ids.insert(a.package.as_str())
        {
            return Err(format!("invalid or duplicate pinned artifact `{}`", a.package));
        }
    }
    let mut edges = 0usize;
    for a in graph.iter() {
        edges = edges.saturating_add(a.dependencies.len());
        if edges > 64 * 1024 {
            return Err("artifact graph has too many edges".into());
        }
        if let Some(dep) = a.dependencies.iter().find(|dep| !ids.contains(dep.as_str())) {
            return Err(format!("artifact `{}` has unpinned dependency `{dep}`", a.package));
        }
    }
    for a in graph.iter_mut() {
        a.dependencies.sort();
        a.dependencies.dedup();
    }
    graph.sort_unstable_by(|a, b| a.package.cmp(&b.package));
    Ok(())
}

fn read_lock(bytes: &[u8]) -> Result<Lock, String> {
    let lock = Json::parse_strict(std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8")?)?;
    if lock.get("schema").as_u32() != Some(SCHEMA) {
        return Err("unsupported foreign lockfile schema".into());
    }
    let mut result = Lock::new();
    for group in json_array(&lock, "groups", MAX_GROUPS)? {
        let target = json_text(group, "target")?;
        let alias = json_text(group, "alias")?;
        let kind = Kind::from_name(json_text(group, "kind")?).ok_or("unknown foreign registry")?;
        let config = json_text(group, "config_sha256")?;
        if !component(target) || !carrot_query::package::is_ident(alias) || !is_hex_hash(config) {
            return Err("invalid foreign lock group key".into());
        }
        let mut artifacts = Vec::new();
        for row in json_array(group, "artifacts", MAX_ARTIFACTS)? {
            let dependencies = json_array(row, "dependencies", MAX_ARTIFACTS)?
                .iter()
                .map(|d| d.as_str().map(str::to_string).ok_or("invalid artifact dependency"))
                .collect::<Result<Vec<_>, _>>()?;
            artifacts.push(Artifact {
                package: json_text(row, "package")?.to_owned(),
                version: json_text(row, "version")?.to_owned(),
                source: json_text(row, "source")?.to_owned(),
                sha256: json_text(row, "sha256")?.to_owned(),
                dependencies,
                nuget: if kind == Kind::Nuget { Some(nuget::parse_pin(row.get("nuget"))?) } else { None },
            });
        }
        canonical_graph(&mut artifacts)?;
        let key = Key { target: target.to_owned(), kind, alias: alias.to_owned() };
        if result.insert(key, Pin { config: config.to_owned(), artifacts }).is_some() {
            return Err(format!("duplicate lock group for `{alias}` on `{target}`"));
        }
    }
    Ok(result)
}

/// Creates precisely these plain subdirectories; existing symlinks and special files are never directories here.
fn cache_dir(base: &Path, relative: &Path) -> Result<PathBuf, String> {
    let mut path = base.to_owned();
    for part in relative.components() {
        let std::path::Component::Normal(part) = part else {
            return Err("expected a safe relative cache path".into());
        };
        path.push(part);
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("creating {}: {e}", path.display())),
        }
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is not a plain directory", path.display()));
        }
    }
    Ok(path)
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Unchanged reads don't perturb timestamps or trigger editor cache reloads.
    if read_bounded(path, data.len()).is_ok_and(|previous| previous == data) {
        return Ok(());
    }
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("creating {}: {e}", tmp.display()))?;
    let wrote = file.write_all(data);
    drop(file);
    let result = wrote.and_then(|()| fs::rename(&tmp, path));
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(format!("writing {}: {e}", path.display()));
    }
    Ok(())
}

fn preparation_guard(cache: &Path) -> Result<File, String> {
    let path = cache.join(".preparing");
    let file = match OpenOptions::new().read(true).write(true).create_new(true).open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                return Err(format!("{} is not a regular cache guard", path.display()));
            }
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path)
                .map_err(|e| format!("opening {}: {e}", path.display()))?
        }
        Err(e) => return Err(format!("opening {}: {e}", path.display())),
    };
    file.try_lock()
        .map_err(|e| format!("another carrot command is preparing foreign dependencies ({e}); retry shortly"))?;
    Ok(file)
}

/// A provider-produced path must be under the target directory and all components must be regular local paths.
fn local_file(path: &Path, target_cache: &Path, alias: &str) -> Result<(String, Vec<u8>), String> {
    let relative = path.strip_prefix(target_cache).map_err(|_| "generated file is outside the target cache")?;
    let mut components = relative.components();
    if components.next() != Some(std::path::Component::Normal(alias.as_ref())) {
        return Err("generated file is outside the declared binding's directory".into());
    }
    let mut current = target_cache.join(alias);
    let mut safe = vec![alias.to_owned()];
    let parts: Vec<_> = components.collect();
    if parts.is_empty() {
        return Err("generated file name is missing".into());
    }
    for (i, part) in parts.iter().enumerate() {
        let std::path::Component::Normal(part) = part else { return Err("unsafe generated file path".into()) };
        let text = part.to_str().ok_or("generated path is not UTF-8")?;
        if text.contains(['/', '\\', ':']) || text.chars().any(char::is_control) {
            return Err("unsafe generated file path".into());
        }
        if !fs::symlink_metadata(&current).is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is not a plain cache directory", current.display()));
        }
        safe.push(text.to_owned());
        current.push(part);
        if i + 1 == parts.len() {
            let data = read_bounded(&current, SOURCE_LIMIT)?;
            return Ok((safe.join("/"), data));
        }
    }
    unreachable!()
}

fn encode_origins(origins: Vec<Origin>, target_cache: &Path, alias: &str) -> Result<Vec<Json>, String> {
    if origins.len() > carrot_query::package::foreign_cache::MAX_ORIGINS {
        return Err("too many upstream binding locations".into());
    }
    let mut results = Vec::new();
    let mut locations = BTreeMap::<PathBuf, (String, String)>::new();
    let mut items = BTreeSet::new();
    for origin in origins {
        if origin.item.len() > 256
            || !origin.item.split('.').all(carrot_query::package::is_ident)
            || origin.line == 0
            || origin.column == 0
        {
            return Err("invalid upstream binding location".into());
        }
        if !items.insert(origin.item.clone()) {
            continue;
        }
        let (file, hash) = match locations.entry(origin.path) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let (relative, bytes) = local_file(entry.key(), target_cache, alias)?;
                entry.insert((relative, digest(&bytes)))
            }
        };
        results.push(
            Json::obj()
                .with("item", origin.item)
                .with("file", file.as_str())
                .with("sha256", hash.as_str())
                .with("line", origin.line)
                .with("column", origin.column),
        );
    }
    Ok(results)
}

fn resolve_provider(dep: &Dependency, context: &Context<'_>) -> Result<Prepared, String> {
    match dep.kind {
        Kind::Npm => npm::prepare(dep, context),
        Kind::Pypi => pypi::prepare(dep, context),
        Kind::Crates => crates::prepare(dep, context),
        Kind::Maven => maven::prepare(dep, context),
        Kind::SwiftPm => swiftpm::prepare(dep, context),
        Kind::Nuget => nuget::prepare(dep, context),
    }
}

pub(super) fn prepare_project(
    project: &Path,
    manifest: &carrot_query::package::Manifest,
    target: &str,
    mode: Mode,
) -> Result<Outcome, String> {
    prepare_with(project, manifest, target, mode, resolve_provider)
}

/// Prepare cached/local Swift and NuGet bindings without blocking the LSP request
/// worker. The callback never executes a registry Rust build script and never
/// links an application or shim. Swift manifest and module discovery are confined.
pub(super) fn prepare_foreign_editor(project: &Path, target: &str) -> Result<(), String> {
    let manifest = carrot_query::package::parse_manifest(&project.join("carrot.toml"))?;
    if target != carrot_tir::target::Target::host().triple()
        || !manifest.foreign.iter().any(|d| matches!(d.kind, Kind::SwiftPm | Kind::Nuget) && d.active_on(target))
    {
        return Err("no native SwiftPM or NuGet declaration for this editor target".into());
    }
    let mode =
        Mode { offline: true, locked: false, build: false, release: false, sync_native: false, immutable: false };
    let provider = |dep: &Dependency, cx: &Context<'_>| {
        if dep.kind == Kind::SwiftPm {
            let native = Context { generate_swift: true, ..*cx };
            return swiftpm::prepare(dep, &native);
        }
        resolve_provider(dep, cx)
    };
    let Some(plan) = stage_project(project, &manifest, target, mode, None, provider)? else {
        return Ok(());
    };
    let native = carrot_pkg::resolve::plan_sync(
        project,
        None,
        carrot_pkg::resolve::Mode { locked: false, offline: true, quiet: true },
    )?;
    prepare_txn::publish(vec![plan], Some(native)).map(|_| ())
}

#[derive(Clone, Copy)]
struct Edit<'a> {
    before: &'a [u8],
    after: &'a [u8],
    /// Grant generation only for the crate selected by an explicit native `carrot add --foreign crates`.
    trusted_rust_alias: Option<&'a str>,
    trusted_swift_alias: Option<&'a str>,
}

fn prepare_with(
    project: &Path,
    manifest: &carrot_query::package::Manifest,
    target: &str,
    mode: Mode,
    provider: impl FnMut(&Dependency, &Context<'_>) -> Result<Prepared, String>,
) -> Result<Outcome, String> {
    prepare_or_edit(project, manifest, target, mode, None, provider)
}

fn prepare_or_edit(
    project: &Path,
    manifest: &carrot_query::package::Manifest,
    target: &str,
    mode: Mode,
    edit: Option<Edit<'_>>,
    provider: impl FnMut(&Dependency, &Context<'_>) -> Result<Prepared, String>,
) -> Result<Outcome, String> {
    let Some(plan) = stage_project(project, manifest, target, mode, edit, provider)? else {
        return Ok(Outcome::default());
    };
    let native_plan = if mode.sync_native {
        let proposed = edit.map(|edit| std::str::from_utf8(edit.after).expect("parsed manifest UTF-8"));
        Some(carrot_pkg::resolve::plan_sync(
            project,
            proposed,
            carrot_pkg::resolve::Mode { locked: mode.locked, offline: mode.offline, quiet: false },
        )?)
    } else {
        None
    };
    prepare_txn::publish(vec![plan], native_plan)
}

fn stage_project(
    project: &Path,
    manifest: &carrot_query::package::Manifest,
    target: &str,
    mode: Mode,
    edit: Option<Edit<'_>>,
    mut provider: impl FnMut(&Dependency, &Context<'_>) -> Result<Prepared, String>,
) -> Result<Option<ProjectPlan>, String> {
    if let Some(dep) =
        manifest.foreign.iter().find(|dep| dep.matches_target(target) && !dep.kind.supports_target(target))
    {
        return Err(unsupported(&project.join("carrot.toml"), dep, target));
    }
    let declarations: Vec<&Dependency> = manifest.foreign.iter().filter(|dep| dep.matches_target(target)).collect();
    if declarations.is_empty()
        && edit.is_none()
        && matches!(
            fs::symlink_metadata(project.join(LOCK)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
    {
        return Ok(None);
    }
    if !component(target) || declarations.len() > 256 {
        return Err("invalid target or too many foreign dependencies (limit: 256)".into());
    }
    let project = fs::canonicalize(project).map_err(|e| format!("opening {}: {e}", project.display()))?;
    let path = project.join("carrot.toml");
    let cache = cache_dir(&project, Path::new(CACHE))?;
    let guard = preparation_guard(&cache)?;
    let target_cache = cache_dir(&cache, Path::new(target))?;
    let disk_manifest = read_bounded(&path, MANIFEST_LIMIT)?;
    if let Some(edit) = &edit
        && (edit.before != disk_manifest || edit.after.len() > MANIFEST_LIMIT)
    {
        return Err("carrot.toml changed during the edit or exceeds the size limit".into());
    }
    let manifest_bytes = edit.as_ref().map_or(disk_manifest.as_slice(), |edit| edit.after);
    let authoritative = carrot_query::package::parse_manifest_text(
        std::str::from_utf8(manifest_bytes).map_err(|_| "invalid manifest UTF-8")?,
        &path,
    )?;
    if authoritative.foreign != manifest.foreign {
        return Err("foreign dependency declarations changed during preparation; retry the command".into());
    }
    let lock_path = project.join(LOCK);
    let previous = read_optional(&lock_path, LOCK_LIMIT)?;
    let previous_bytes = previous.as_deref().unwrap_or_default();
    let before = previous
        .as_deref()
        .map(read_lock)
        .transpose()
        .map_err(|why| format!("{}: {why}", lock_path.display()))?
        .unwrap_or_default();
    let mut lock = before.clone();
    let mut configured = BTreeMap::new();
    for dep in &manifest.foreign {
        configured.insert((dep.kind, dep.alias.as_str()), fingerprint(dep));
    }
    lock.retain(|key, pin| configured.get(&(key.kind, key.alias.as_str())) == Some(&pin.config));
    if mode.locked && before != lock {
        let remedy = if mode.immutable {
            "ask the dependency maintainer to refresh and commit its foreign pins"
        } else {
            "prepare bindings without --locked"
        };
        return Err(format!("{} is out of sync with carrot.toml; {remedy}", lock_path.display()));
    }

    let mut requested = Vec::new();
    for dep in declarations {
        let key = Key { target: target.to_owned(), kind: dep.kind, alias: dep.alias.clone() };
        let config = &configured[&(dep.kind, dep.alias.as_str())];
        let pinned = lock.get(&key);
        if mode.immutable && pinned.is_none() {
            return Err(format!(
                "{}:{}: source-locked dependency must commit a verified pin for foreign dependency `{}` on `{}`; have the dependency maintainer run `carrot fetch` for that target and commit {LOCK}",
                path.display(),
                dep.line,
                dep.alias,
                target_name(target),
            ));
        }
        if mode.locked && pinned.is_none() {
            return Err(format!(
                "{}:{}: foreign dependency `{}` is not pinned for `{}`; run `carrot fetch` without --locked",
                path.display(),
                dep.line,
                dep.alias,
                target_name(target),
            ));
        }
        requested.push((dep, key, config));
    }

    let mut modules = Vec::new();
    let mut sources = 0usize;
    let mut outcome = Outcome::default();
    for (dep, key, config) in requested {
        let previous = lock.get(&key).map(|p| p.artifacts.as_slice()).unwrap_or_default();
        let scoped = Path::new(&dep.alias).join(config);
        let artifacts_cache = cache_dir(&target_cache, &scoped)?;
        let context = Context {
            project: &project,
            cache: &artifacts_cache,
            target,
            previous,
            offline: mode.offline,
            locked: mode.locked,
            rust_toolchain: authoritative.rust.toolchain.as_deref(),
            generate_rust: dep.kind == Kind::Crates
                && (mode.build || edit.is_some_and(|e| e.trusted_rust_alias == Some(dep.alias.as_str()))),
            generate_swift: dep.kind == Kind::SwiftPm
                && (mode.build || edit.is_some_and(|e| e.trusted_swift_alias == Some(dep.alias.as_str()))),
            build: mode.build,
            release: mode.release,
        };
        let prefix = |message| {
            format!(
                "{}:{}: foreign {} dependency `{}`: {message}",
                path.display(),
                dep.line,
                dep.kind.name(),
                dep.alias,
            )
        };
        let mut prepared = provider(dep, &context).map_err(prefix)?;
        canonical_graph(&mut prepared.artifacts).map_err(prefix)?;
        if !previous.is_empty() && previous != prepared.artifacts {
            return Err(prefix("resolved graph does not match the pinned lockfile graph".into()));
        }
        if prepared.source.is_empty()
            || prepared.source.len() > SOURCE_LIMIT
            || sources.saturating_add(prepared.source.len()) > TOTAL_SOURCE_LIMIT
        {
            return Err(prefix("missing or oversized binding source".into()));
        }
        sources += prepared.source.len();
        let source_hash = digest(prepared.source.as_bytes());
        let name = format!("binding-{source_hash}.ct");
        let binding = artifacts_cache.join(&name);
        atomic_write(&binding, prepared.source.as_bytes())?;
        let mut module = Json::obj()
            .with("alias", dep.alias.as_str())
            .with("file", format!("{}/{config}/{name}", dep.alias))
            .with("sha256", source_hash);
        if let Some(origin) = prepared.origin {
            module.set("origin", origin);
        }
        if let Some(note) = prepared.diagnostic_note {
            module.set("note", note.as_str());
            outcome.notes.push((path.clone(), dep.line, note));
        }
        if let Some(note) = prepared.warning_note {
            module.set("warning", note.as_str());
        }
        if !prepared.origins.is_empty() {
            let origins = encode_origins(prepared.origins, &target_cache, &dep.alias).map_err(prefix)?;
            let origins = Json::Arr(crate::rust_interop::bounded_origins(&dep.alias, origins, SOURCE_LIMIT));
            let text = origins.to_text();
            if text.len() <= 64 * 1024 {
                module.set("origins", origins);
            } else {
                // A large crate can have thousands of method locations. Keep the workspace index compact;
                // definition metadata has its own verified, immutable, bounded file in the alias directory.
                let hash = digest(text.as_bytes());
                let name = format!("origins-{hash}.json");
                atomic_write(&artifacts_cache.join(&name), text.as_bytes())?;
                module.set(
                    "origin_map",
                    Json::obj().with("file", format!("{}/{config}/{name}", dep.alias)).with("sha256", hash),
                );
            }
        }
        if let Some(browser) = prepared.browser {
            let (relative, bytes) = local_file(&browser, &target_cache, &dep.alias).map_err(prefix)?;
            module.set("browser", Json::obj().with("file", relative).with("sha256", digest(&bytes)));
            push_unique(&mut outcome.inputs, [carrot_query::package::source_path_text(&browser)]);
        }
        push_unique(
            &mut outcome.inputs,
            prepared.inputs.iter().map(|path| carrot_query::package::source_path_text(path)),
        );
        push_unique(&mut outcome.link_libs, prepared.link_libs);
        outcome.link_workspaces.extend(prepared.link_workspaces);
        outcome.aliases += 1;
        modules.push(module);
        lock.insert(key, Pin { config: config.clone(), artifacts: prepared.artifacts });
    }

    let lock_bytes = if mode.locked { previous_bytes.to_vec() } else { lock_text(&lock).into_bytes() };
    if lock_bytes.len() > LOCK_LIMIT {
        return Err(format!("{} exceeds the size limit", lock_path.display()));
    }
    // Generated modules use content-addressed paths, so the prior index and lock survive a failed/partial prepare.
    let manifest_sha256 = digest(manifest_bytes);
    let lock_sha256 = digest(&lock_bytes);
    let index = Json::obj()
        .with("schema", SCHEMA)
        .with("manifest_sha256", manifest_sha256.as_str())
        .with("lock_sha256", lock_sha256.as_str())
        .with("modules", Json::Arr(modules))
        .to_text();
    if index.len() > INDEX_LIMIT {
        return Err("foreign dependency binding index exceeds the size limit".into());
    }
    let index_path = target_cache.join("index.json");
    let refresh = Refresh {
        cache,
        targets: unchanged_targets(target, &before, &lock),
        manifest_sha256,
        previous_sha256: digest(previous_bytes),
        current_sha256: lock_sha256,
    };
    push_unique(&mut outcome.inputs, [carrot_query::package::source_path_text(&lock_path)]);
    // Publish the derivative index before the durable metadata, so a failed cache write never commits an edit.
    // The old index is restored if a later metadata write fails.
    Ok(Some(ProjectPlan {
        _guard: guard,
        files: [
            Change {
                before: read_optional(&index_path, INDEX_LIMIT)?,
                path: index_path,
                after: Some(index.into_bytes()),
                bound: INDEX_LIMIT,
            },
            Change {
                path,
                before: Some(disk_manifest),
                after: edit.map(|edit| edit.after.to_vec()),
                bound: MANIFEST_LIMIT,
            },
            Change {
                path: lock_path,
                before: previous,
                after: (!mode.locked).then_some(lock_bytes),
                bound: LOCK_LIMIT,
            },
        ],
        refresh,
        outcome,
    }))
}

fn unchanged_targets(current: &str, before: &Lock, after: &Lock) -> Vec<String> {
    if before == after {
        return Vec::new();
    }
    let targets: BTreeSet<&str> = before.keys().map(|key| key.target.as_str()).filter(|t| *t != current).collect();
    targets
        .into_iter()
        .filter(|target| {
            let old = before.iter().filter(|(key, _)| key.target == *target);
            let new = after.iter().filter(|(key, _)| key.target == *target);
            old.eq(new)
        })
        .map(str::to_owned)
        .collect()
}

/// Preparing a new target updates the single lockfile. A still-valid binding snapshot of an unrelated,
/// unchanged target need not be re-generated just because the lockfile grew.
fn refresh_unchanged_indexes(
    cache: &Path,
    targets: &[String],
    manifest_digest: &str,
    previous_digest: &str,
    new_digest: &str,
) {
    for target in targets {
        let dir = cache.join(target);
        if !fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.is_dir()) {
            continue;
        }
        let path = dir.join("index.json");
        let Ok(raw) = read_bounded(&path, MANIFEST_LIMIT) else { continue };
        let Ok(text) = std::str::from_utf8(&raw) else { continue };
        let Ok(mut index) = Json::parse_strict(text) else { continue };
        if index.get("schema").as_u32() != Some(SCHEMA)
            || index.get("manifest_sha256").as_str() != Some(manifest_digest)
            || index.get("lock_sha256").as_str() != Some(previous_digest)
        {
            continue;
        }
        index.set("lock_sha256", new_digest);
        // This is a cache-only repair. A failed write just requires an ordinary re-fetch for that other target.
        let _ = atomic_write(&path, index.to_text().as_bytes());
    }
}

fn target_name(triple: &str) -> &str {
    if triple == "wasm32-unknown-unknown" { "wasm32-browser" } else { triple }
}

fn unsupported(path: &Path, dependency: &Dependency, target: &str) -> String {
    let target = target_name(target);
    format!(
        "{}:{}: foreign {} dependency `{}` is not supported on target `{target}`",
        path.display(),
        dependency.line,
        dependency.kind.name(),
        dependency.alias
    )
}

/// Resolve/build every declaring package. Native code from a Carrot dependency needs the same entry grant
/// as a build script; check mode always resolves statically, even for granted dependencies.
pub(super) fn prepare_workspace(
    workspace: &carrot_query::package::Workspace,
    options: &crate::CompileOptions,
) -> Result<Outcome, crate::build::Failure> {
    use carrot_diag::Code;
    if workspace.foreign.aliases.is_empty() {
        return Ok(Outcome::default());
    }
    let target = carrot_tir::target::current().triple();
    let entry = &workspace.packages[workspace.entry_package];
    let may_build = options.run_build_scripts && !options.check_only;
    let configs = workspace
        .packages
        .iter()
        .enumerate()
        .filter_map(|(i, pkg)| {
            let dir = pkg.dir.as_deref()?;
            workspace.foreign.aliases.contains_key(dir).then_some((i, pkg, dir))
        })
        .map(|(i, pkg, dir)| {
            let path = dir.join("carrot.toml");
            let manifest = carrot_query::package::parse_manifest(&path)
                .map_err(|why| crate::build::Failure::new(Code::BUILD_CONFIG, why))?;
            if let Some(dep) =
                manifest.foreign.iter().find(|dep| dep.matches_target(target) && !dep.kind.supports_target(target))
            {
                return Err(crate::build::Failure::new(Code::FOREIGN_DEPENDENCY, unsupported(&path, dep, target))
                    .with_manifest(path, dep.line, "target does not support this foreign dependency"));
            }
            if may_build
                && i != workspace.entry_package
                && !entry.build_allow.contains(&pkg.name)
                && let Some(dep) = manifest.foreign.iter().find(|dep| dep.kind == Kind::Crates && dep.active_on(target))
            {
                return Err(crate::build::Failure::new(
                    Code::BUILD_CONFIG,
                    format!(
                        "native Rust crates of Carrot dependency `{}` are not trusted by the entry package",
                        pkg.name
                    ),
                )
                .with_manifest(path, dep.line, "native Rust build requested here")
                .with_note(format!(
                    "name `{}` in the entry package's [build] allow to grant native compilation",
                    pkg.name
                )));
            }
            if may_build
                && i != workspace.entry_package
                && !entry.build_allow.contains(&pkg.name)
                && let Some(dep) =
                    manifest.foreign.iter().find(|dep| dep.kind == Kind::SwiftPm && dep.active_on(target))
            {
                return Err(crate::build::Failure::new(
                    Code::BUILD_CONFIG,
                    format!(
                        "native SwiftPM dependencies of Carrot dependency `{}` are not trusted by the entry package",
                        pkg.name
                    ),
                )
                .with_manifest(path, dep.line, "native SwiftPM build requested here")
                .with_note(format!(
                    "name `{}` in the entry package's [build] allow to grant native compilation",
                    pkg.name
                )));
            }
            Ok((dir, path, manifest))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut outcome = Outcome::default();
    for (dir, path, manifest) in configs.into_iter().rev() {
        let immutable = workspace.foreign.immutable.contains(dir);
        let mode = Mode {
            offline: crate::effective_offline(options.offline, dir),
            locked: options.locked || immutable,
            build: may_build,
            release: options.profile.opt_level != crate::profile::OptLevel::None,
            sync_native: false,
            immutable,
        };
        let first = manifest.foreign.first().map_or(1, |dep| dep.line);
        let prepared = prepare_project(dir, &manifest, target, mode).map_err(|why| {
            let path_text = format!("{}:", path.display());
            let line = why
                .strip_prefix(&path_text)
                .and_then(|tail| tail.split_once(':'))
                .and_then(|(raw, _)| raw.parse::<usize>().ok())
                .unwrap_or(first);
            crate::build::Failure::new(Code::FOREIGN_DEPENDENCY, why).with_manifest(
                path,
                line,
                "foreign dependency declared here",
            )
        })?;
        if options.check_only
            && let Some((path, line, note)) = prepared.notes.first()
        {
            return Err(crate::build::Failure::new(Code::FOREIGN_DEPENDENCY, note.clone()).with_manifest(
                path.clone(),
                *line,
                "foreign binding is not ready to check",
            ));
        }
        outcome.extend(prepared);
    }
    Ok(outcome)
}

/// Rechecks link sidecars against the immutable generated index. The editor never reads or runs this JS.
pub(super) fn browser_modules(workspace: &carrot_query::package::Workspace) -> Result<Vec<PathBuf>, String> {
    if !crate::platform::browser() {
        return Ok(Vec::new());
    }
    let target = carrot_tir::target::current().triple();
    let mut sidecars = Vec::new();
    for (project, aliases) in &workspace.foreign.aliases {
        let target_cache = project.join(CACHE).join(target);
        let manifest = carrot_query::package::parse_manifest(&project.join("carrot.toml"))?;
        if !manifest.foreign.iter().any(|dep| dep.active_on(target)) {
            continue;
        }
        let bytes = read_bounded(&target_cache.join("index.json"), MANIFEST_LIMIT)?;
        let index =
            Json::parse_strict(std::str::from_utf8(&bytes).map_err(|_| "invalid foreign dependency index encoding")?)?;
        let verified = index.get("schema").as_u32() == Some(SCHEMA)
            && index.get("manifest_sha256").as_str()
                == Some(&digest(&read_bounded(&project.join("carrot.toml"), MANIFEST_LIMIT)?))
            && index.get("lock_sha256").as_str() == Some(&digest(&read_bounded(&project.join(LOCK), LOCK_LIMIT)?));
        if !verified {
            return Err("foreign dependency index is stale; run `carrot fetch --target wasm32-browser`".into());
        }
        for module in json_array(&index, "modules", 256)? {
            let browser = module.get("browser");
            if browser.is_null() {
                continue;
            }
            let alias = json_text(module, "alias")?;
            if !aliases.contains(alias) {
                continue;
            }
            let relative = Path::new(json_text(browser, "file")?);
            let path = target_cache.join(relative);
            let (_, bytes) = local_file(&path, &target_cache, alias)?;
            if json_text(browser, "sha256")? != digest(&bytes) {
                return Err(format!("invalid browser adapter checksum for `{alias}`; run `carrot fetch` again"));
            }
            sidecars.push(path);
        }
    }
    Ok(sidecars)
}

fn fetch_selected(
    dir: &Path,
    target: &str,
    mode: Mode,
    whole_workspace: bool,
    mut provider: impl FnMut(&Dependency, &Context<'_>) -> Result<Prepared, String>,
) -> Result<Outcome, String> {
    let dir = dir.canonicalize().map_err(|why| format!("opening {}: {why}", dir.display()))?;
    let layout = carrot_query::workspace::layout_of(&dir)?;
    if whole_workspace && layout.is_none() {
        return Err("`carrot fetch --workspace` needs a Carrot workspace".into());
    }
    let members = layout.filter(|layout| whole_workspace || layout.root == dir);
    let native_dir = members.as_ref().map_or_else(|| dir.clone(), |layout| layout.root.clone());
    let root_manifest = native_dir.join("carrot.toml");
    let before_root = read_bounded(&root_manifest, MANIFEST_LIMIT)?;
    let mut projects: Vec<PathBuf> = members
        .map_or_else(|| vec![dir.clone()], |layout| layout.members.into_iter().map(|member| member.dir).collect());
    // Acquire project guards in a stable order even if the workspace's manifest lists its members differently.
    projects.sort_unstable();
    projects.dedup();
    if projects.len() > 256 {
        return Err("cannot prepare more than 256 workspace members at once; run `carrot fetch` in a member".into());
    }
    let mut plans = Vec::new();
    let mut retained = 0usize;
    for project in projects {
        let manifest = carrot_query::package::parse_manifest(&project.join("carrot.toml"))?;
        let member_mode =
            Mode { offline: crate::effective_offline(mode.offline, &project), sync_native: false, ..mode };
        if let Some(plan) = stage_project(&project, &manifest, target, member_mode, None, &mut provider)? {
            retained = retained.saturating_add(plan.byte_len());
            if retained > MAX_TRANSACTION_BYTES {
                return Err(
                    "workspace foreign metadata exceeds the transaction size limit; fetch members individually".into(),
                );
            }
            plans.push(plan);
        }
    }
    if plans.is_empty() {
        return Ok(Outcome::default());
    }
    let native = if mode.sync_native {
        Some(carrot_pkg::resolve::plan_sync(
            &native_dir,
            None,
            carrot_pkg::resolve::Mode {
                locked: mode.locked,
                offline: crate::effective_offline(mode.offline, &native_dir),
                quiet: false,
            },
        )?)
    } else {
        None
    };
    if read_bounded(&root_manifest, MANIFEST_LIMIT)? != before_root {
        return Err("workspace manifest changed during foreign dependency preparation; retry the command".into());
    }
    prepare_txn::publish(plans, native)
}

struct FetchArgs {
    dir: PathBuf,
    target: carrot_tir::target::Target,
    mode: Mode,
    whole_workspace: bool,
}

pub(super) fn run_fetch(argv: &[String]) -> std::process::ExitCode {
    use std::process::ExitCode;
    let parsed = || -> Result<Option<FetchArgs>, String> {
        let mut dir = None;
        let mut target = None;
        let mut locked = false;
        let mut offline = false;
        let mut whole_workspace = false;
        let mut args = argv.iter();
        while let Some(arg) = args.next() {
            let (opt, inline) = arg.split_once('=').map_or((arg.as_str(), None), |(key, value)| (key, Some(value)));
            match opt {
                "-h" | "--help" if inline.is_none() => return Ok(None),
                "--offline" if inline.is_none() => offline = true,
                "--workspace" if inline.is_none() => whole_workspace = true,
                "--locked" if inline.is_none() => locked = true,
                "--target" => {
                    let triple = inline.or_else(|| args.next().map(String::as_str)).ok_or("--target needs a triple")?;
                    if target.is_some() {
                        return Err("only one target may be requested".into());
                    }
                    target = Some(carrot_tir::target::Target::parse(triple)?);
                }
                _ if opt.starts_with('-') => return Err(format!("unknown option `{arg}`")),
                _ if dir.is_some() => return Err(format!("unexpected argument `{arg}`")),
                _ => dir = Some(PathBuf::from(arg)),
            }
        }
        let dir = dir.unwrap_or_else(|| PathBuf::from("."));
        let target = target.unwrap_or_else(carrot_tir::target::Target::host);
        let mode = Mode {
            offline: crate::effective_offline(offline, &dir),
            locked,
            build: false,
            release: false,
            sync_native: true,
            immutable: false,
        };
        Ok(Some(FetchArgs { dir, target, mode, whole_workspace }))
    };
    let FetchArgs { dir, target, mode, whole_workspace } = match parsed() {
        Ok(Some(options)) => options,
        Ok(None) => {
            crate::cli::print_help("fetch");
            return ExitCode::SUCCESS;
        }
        Err(why) => return crate::cli::usage_error("fetch", &why),
    };
    let result = fetch_selected(&dir, target.triple(), mode, whole_workspace, resolve_provider);
    match result {
        Ok(outcome) if outcome.aliases > 0 => {
            println!("Prepared {} foreign dependencies for {}", outcome.aliases, target_name(target.triple()));
            if let Some((_, _, note)) = outcome.notes.first() {
                eprintln!("note: {note}");
            }
            ExitCode::SUCCESS
        }
        Ok(_) => {
            println!("No foreign dependencies for {}", target_name(target.triple()));
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("error[{}]: {why}", carrot_diag::Code::FOREIGN_DEPENDENCY.0);
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_query::package::{foreign_cache, parse_manifest};

    const LINUX: &str = "x86_64-unknown-linux-gnu";
    const BROWSER: &str = "wasm32-unknown-unknown";
    const MODE: Mode =
        Mode { offline: false, locked: false, build: false, release: false, sync_native: false, immutable: false };

    fn project(deps: &str) -> (crate::TempDir, carrot_query::package::Manifest) {
        let project = crate::TempDir::new().unwrap();
        fs::write(project.path.join("carrot.toml"), format!("[package]\nname = \"app\"\n{deps}")).unwrap();
        let manifest = parse_manifest(&project.path.join("carrot.toml")).unwrap();
        (project, manifest)
    }

    fn asset(package: &str, dependencies: &[&str]) -> Artifact {
        Artifact {
            package: package.into(),
            version: "1.2.3".into(),
            source: format!("https://example.invalid/{package}.tgz"),
            sha256: digest(package.as_bytes()),
            dependencies: dependencies.iter().map(|name| (*name).into()).collect(),
            nuget: None,
        }
    }

    fn mock(dep: &Dependency, context: &Context<'_>) -> Result<Prepared, String> {
        assert!(!context.build);
        Ok(Prepared {
            source: format!("pub fn {}_version() -> i32 {{ return 1 }}\n", dep.alias),
            artifacts: vec![asset("lib", &["child", "child"]), asset("child", &[])],
            ..Prepared::default()
        })
    }

    #[test]
    fn frozen_lock_distinguishes_targets_and_rejects_missing_graph_before_provider() {
        let (p, manifest) = project("[foreign.npm]\nthing = \"^1\"");
        let locked = Mode { locked: true, ..MODE };
        let missing = prepare_with(&p.path, &manifest, LINUX, locked, |_, _| unreachable!());
        assert!(missing.err().unwrap().contains("not pinned"));
        assert!(!p.path.join(LOCK).exists());
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        let bytes = fs::read(p.path.join(LOCK)).unwrap();
        let pinned = read_lock(&bytes).unwrap();
        assert_eq!(lock_text(&pinned).as_bytes(), bytes);
        let got = prepare_with(&p.path, &manifest, LINUX, Mode { offline: true, ..locked }, |dep, cx| {
            assert!(cx.locked && cx.offline);
            assert_eq!(cx.previous[0].package, "child");
            assert_eq!(cx.previous[1].dependencies, ["child"]);
            mock(dep, cx)
        })
        .unwrap();
        assert_eq!(got.aliases, 1);
        assert_eq!(fs::read(p.path.join(LOCK)).unwrap(), bytes);
        assert!(prepare_with(&p.path, &manifest, BROWSER, locked, |_, _| unreachable!()).is_err());
    }

    #[test]
    fn ambiguous_pins_are_refused_instead_of_selecting_the_last_field() {
        let refuse = read_lock(br#"{"schema":0,"schema":1,"groups":[]}"#).err().unwrap();
        assert!(refuse.contains("duplicate JSON object key"));
    }

    #[test]
    fn a_present_truncated_lock_cannot_silently_repin() {
        let (p, manifest) = project("[foreign.npm]\nkit = \"1\"");
        let lock = p.path.join(LOCK);
        fs::write(&lock, b"").unwrap();
        let result = prepare_with(&p.path, &manifest, LINUX, MODE, |_, _| unreachable!());
        assert!(result.err().unwrap().contains(LOCK));
        assert!(fs::read(lock).unwrap().is_empty());
    }

    #[test]
    fn frozen_fetch_rejects_stale_pins_after_the_final_declaration_is_removed() {
        let (p, manifest) = project("[foreign.npm]\nkit = \"1\"");
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        let path = p.path.join("carrot.toml");
        fs::write(&path, "[package]\nname = \"app\"\n").unwrap();
        let updated = parse_manifest(&path).unwrap();
        let frozen = Mode { locked: true, ..MODE };
        let result = prepare_with(&p.path, &updated, LINUX, frozen, |_, _| unreachable!());
        assert!(result.err().unwrap().contains("out of sync"));
        prepare_with(&p.path, &updated, LINUX, MODE, |_, _| unreachable!()).unwrap();
        assert!(read_lock(&fs::read(p.path.join(LOCK)).unwrap()).unwrap().is_empty());
    }

    #[test]
    fn target_addition_does_not_invalidate_the_other_targets_index() {
        let (p, manifest) = project("[foreign.npm]\nthing = \"^1\"");
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        prepare_with(&p.path, &manifest, BROWSER, MODE, mock).unwrap();
        for target in [LINUX, BROWSER] {
            let cache = foreign_cache::load(&p.path, &manifest, target);
            assert!(cache.issues.is_empty(), "{}", cache.issues.first().map_or("", |e| e.message.as_str()));
            assert_eq!(cache.bindings[0].alias, "thing");
        }
        let lock = read_lock(&fs::read(p.path.join(LOCK)).unwrap()).unwrap();
        assert_eq!(lock.len(), 2);
    }

    #[test]
    fn provider_failure_does_not_publish_partial_lock_or_index() {
        let (p, manifest) = project("[foreign.npm]\nalpha = \"1\"\nbeta = \"1\"");
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        let path = foreign_cache::index_path(&p.path, LINUX);
        let old_index = fs::read(&path).unwrap();
        let old_lock = fs::read(p.path.join(LOCK)).unwrap();
        let result = prepare_with(&p.path, &manifest, LINUX, MODE, |dep, cx| {
            if dep.alias == "beta" {
                return Err("unavailable artifact".into());
            }
            let mut good = mock(dep, cx)?;
            good.source.push_str("// replacement");
            Ok(good)
        });
        assert!(result.err().unwrap().contains("unavailable artifact"));
        assert_eq!(fs::read(&path).unwrap(), old_index);
        assert_eq!(fs::read(p.path.join(LOCK)).unwrap(), old_lock);
        let loaded = foreign_cache::load(&p.path, &manifest, LINUX);
        assert_eq!(loaded.bindings.len(), 2);
        assert!(!loaded.bindings[0].source.contains("replacement"));
    }

    #[test]
    fn checksum_repinning_and_undeclared_edges_fail_closed() {
        let (p, manifest) = project("[foreign.npm]\nthing = \"~1.2.0\"");
        let invalid = prepare_with(&p.path, &manifest, LINUX, MODE, |dep, cx| {
            let mut result = mock(dep, cx)?;
            result.artifacts[0].dependencies.push("missing".into());
            Ok(result)
        });
        assert!(invalid.err().unwrap().contains("unpinned dependency"));
        assert!(!p.path.join(LOCK).exists());
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        let pinned = fs::read(p.path.join(LOCK)).unwrap();
        let changed = prepare_with(&p.path, &manifest, LINUX, MODE, |dep, cx| {
            let mut result = mock(dep, cx)?;
            result.artifacts[0].sha256 = digest(b"tampered tar");
            Ok(result)
        });
        assert!(changed.err().unwrap().contains("does not match the pinned"));
        assert_eq!(fs::read(p.path.join(LOCK)).unwrap(), pinned);
    }

    #[test]
    fn manifest_options_change_pins_but_comments_do_not() {
        let (p, manifest) = project("[foreign.npm]\nthing = { version = \"1\", export = \"other\" }");
        let path = p.path.join("carrot.toml");
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        let lock = fs::read(p.path.join(LOCK)).unwrap();
        let existing = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("# unrelated comment\n{existing}")).unwrap();
        let fresh = parse_manifest(&path).unwrap();
        let frozen = Mode { locked: true, ..MODE };
        prepare_with(&p.path, &fresh, LINUX, frozen, mock).unwrap();
        assert_eq!(fs::read(p.path.join(LOCK)).unwrap(), lock);
        fs::write(&path, existing.replace("\"other\"", "\"after\"")).unwrap();
        let changed = parse_manifest(&path).unwrap();
        assert!(prepare_with(&p.path, &changed, LINUX, frozen, |_, _| unreachable!()).is_err());
        assert_eq!(fs::read(p.path.join(LOCK)).unwrap(), lock);
    }

    #[test]
    fn foreign_cache_uses_plain_bounded_files_and_an_exclusive_guard() {
        let (p, _) = project("");
        let cache = cache_dir(&p.path, Path::new(CACHE)).unwrap();
        let first = preparation_guard(&cache).unwrap();
        assert!(preparation_guard(&cache).is_err());
        drop(first);
        assert!(preparation_guard(&cache).is_ok());

        let foo = cache.join("bounded");
        fs::write(&foo, b"abcd").unwrap();
        assert!(read_bounded(&foo, 3).is_err());
        assert_eq!(read_bounded(&foo, 4).unwrap(), b"abcd");
        assert!(cache_dir(&p.path, Path::new("safe/../unsafe")).is_err());
        assert!(read_bounded(&cache, 64).is_err());
        #[cfg(unix)]
        {
            let link = cache.join("symlink");
            std::os::unix::fs::symlink(&foo, &link).unwrap();
            assert!(read_bounded(&link, 8).is_err());
            assert!(cache_dir(&cache, Path::new("symlink/escape")).is_err());
        }
    }

    #[test]
    fn editing_with_an_invalid_provider_leaves_both_project_files_unchanged() {
        let (p, _) = project("");
        let path = p.path.join("carrot.toml");
        let before = fs::read(&path).unwrap();
        let proposed = format!("{}\n[foreign.npm]\nkit = \"1\"\n", std::str::from_utf8(&before).unwrap());
        let next = carrot_query::package::parse_manifest_text(&proposed, &path).unwrap();
        let edit = || {
            Some(Edit {
                before: &before,
                after: proposed.as_bytes(),
                trusted_rust_alias: None,
                trusted_swift_alias: None,
            })
        };
        let result = prepare_or_edit(&p.path, &next, LINUX, MODE, edit(), |_, _| Err("integrity mismatch".into()));
        assert!(result.err().unwrap().contains("integrity mismatch"));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(!p.path.join(LOCK).exists());
        prepare_or_edit(&p.path, &next, LINUX, MODE, edit(), mock).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), proposed);
        assert!(p.path.join(LOCK).is_file());

        let removed = carrot_query::package::parse_manifest_text(std::str::from_utf8(&before).unwrap(), &path).unwrap();
        let remove = Some(Edit {
            before: proposed.as_bytes(),
            after: &before,
            trusted_rust_alias: None,
            trusted_swift_alias: None,
        });
        prepare_or_edit(&p.path, &removed, LINUX, MODE, remove, |_, _| unreachable!()).unwrap();
        assert_eq!(fs::read(path).unwrap(), before);
        assert!(read_lock(&fs::read(p.path.join(LOCK)).unwrap()).unwrap().is_empty());
    }

    #[test]
    fn editing_with_a_failed_ordinary_graph_keeps_both_locks_and_manifest_untouched() {
        let (p, _) = project("");
        let path = p.path.join("carrot.toml");
        let before = fs::read(&path).unwrap();
        let proposed = format!(
            "{}\n[foreign.npm]\nkit = \"1\"\n[dependencies]\nmissing = {{path = \"no-such-package\"}}\n",
            std::str::from_utf8(&before).unwrap()
        );
        let next = carrot_query::package::parse_manifest_text(&proposed, &path).unwrap();
        let edit = Some(Edit {
            before: &before,
            after: proposed.as_bytes(),
            trusted_rust_alias: None,
            trusted_swift_alias: None,
        });
        let result = prepare_or_edit(&p.path, &next, LINUX, Mode { sync_native: true, ..MODE }, edit, mock);
        assert!(result.err().unwrap().contains("no-such-package"));
        assert_eq!(fs::read(path).unwrap(), before);
        assert!(!p.path.join(LOCK).exists());
        assert!(!p.path.join("carrot.lock").exists());
    }

    #[test]
    fn explicit_native_rust_add_grants_generation_only_for_the_selected_alias_and_is_transactional() {
        let (p, manifest) = project("[rust]\ntoolchain = \"1.100.0\"\n[foreign.crates]\nother = \"1\"");
        let target = carrot_tir::target::Target::host().triple();
        prepare_with(&p.path, &manifest, target, MODE, |dep, cx| {
            assert!(!cx.generate_rust);
            assert_eq!(cx.rust_toolchain, Some("1.100.0"));
            mock(dep, cx)
        })
        .unwrap();
        let path = p.path.join("carrot.toml");
        let before = fs::read(&path).unwrap();
        let lock_before = fs::read(p.path.join(LOCK)).unwrap();
        let index = p.path.join(CACHE).join(target).join("index.json");
        let index_before = fs::read(&index).unwrap();
        let after = format!("{}\nnew_crate = \"2\"\n", std::str::from_utf8(&before).unwrap());
        let next = carrot_query::package::parse_manifest_text(&after, &path).unwrap();
        let edit = || {
            Some(Edit {
                before: &before,
                after: after.as_bytes(),
                trusted_rust_alias: Some("new_crate"),
                trusted_swift_alias: None,
            })
        };
        let result = prepare_or_edit(&p.path, &next, target, MODE, edit(), |dep, cx| {
            assert!(!cx.build);
            assert_eq!(cx.generate_rust, dep.alias == "new_crate");
            if cx.generate_rust {
                return Err("rustdoc generation failed".into());
            }
            mock(dep, cx)
        });
        assert!(result.err().unwrap().contains("rustdoc generation failed"));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read(p.path.join(LOCK)).unwrap(), lock_before);
        assert_eq!(fs::read(&index).unwrap(), index_before);

        prepare_or_edit(&p.path, &next, target, MODE, edit(), |dep, cx| {
            assert!(!cx.build);
            assert_eq!(cx.generate_rust, dep.alias == "new_crate");
            mock(dep, cx)
        })
        .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), after);
        assert_ne!(fs::read(p.path.join(LOCK)).unwrap(), lock_before);
    }

    #[test]
    fn wasm_runtime_refusals_do_not_call_registry_providers() {
        let (p, manifest) = project("[foreign.npm]\nthing = \"^1\"");
        let error = prepare_with(&p.path, &manifest, "wasm32-wasi", MODE, |_, _| unreachable!()).err().unwrap();
        assert!(error.contains("carrot.toml:4") && error.contains("wasm32-wasi"));
        assert!(!p.path.join(LOCK).exists());
        let (p, manifest) = project("[foreign.maven]\nktor = { package = \"g:a\", version = \"1\" }");
        let error = prepare_with(&p.path, &manifest, BROWSER, MODE, |_, _| unreachable!()).err().unwrap();
        assert!(error.contains("carrot.toml:4") && error.contains("wasm32-browser"));
    }

    #[test]
    fn workspace_preflight_publishes_neither_members_lock_on_a_late_failure() {
        let p = crate::TempDir::new().unwrap();
        fs::write(p.path.join("carrot.toml"), "[workspace]\nmembers = [\"alpha\", \"beta\"]\n").unwrap();
        let indices: Vec<_> = ["alpha", "beta"]
            .iter()
            .map(|name| {
                let member = p.path.join(name);
                fs::create_dir(&member).unwrap();
                fs::write(
                    member.join("carrot.toml"),
                    format!("[package]\nname = \"{name}\"\n[foreign.npm]\nkit = \"1\"\n"),
                )
                .unwrap();
                (member.join(LOCK), foreign_cache::index_path(&member, LINUX))
            })
            .collect();

        let result = fetch_selected(&p.path, LINUX, MODE, false, |dep, cx| {
            if cx.project.file_name().unwrap() == "beta" {
                return Err("unavailable package for beta".into());
            }
            mock(dep, cx)
        });
        assert!(result.err().unwrap().contains("unavailable package for beta"));
        assert!(indices.iter().all(|(lock, index)| !lock.exists() && !index.exists()));
        let resolved = fetch_selected(&p.path, LINUX, MODE, false, mock).unwrap();
        assert_eq!(resolved.aliases, 2);
        assert!(indices.iter().all(|(lock, index)| lock.is_file() && index.is_file()));
        let frozen = Mode { offline: true, locked: true, ..MODE };
        assert_eq!(fetch_selected(&p.path.join("alpha"), LINUX, frozen, false, mock).unwrap().aliases, 1);
        assert_eq!(fetch_selected(&p.path.join("alpha"), LINUX, frozen, true, mock).unwrap().aliases, 2);
    }

    #[test]
    fn late_ordinary_lock_conflict_restores_previous_binding_snapshot() {
        let (p, manifest) = project("[foreign.npm]\nkit = \"1\"");
        prepare_with(&p.path, &manifest, LINUX, MODE, mock).unwrap();
        let lock = p.path.join(LOCK);
        let index = foreign_cache::index_path(&p.path, LINUX);
        let before_lock = fs::read(&lock).unwrap();
        let before_index = fs::read(&index).unwrap();
        let staged = stage_project(&p.path, &manifest, LINUX, MODE, None, |dep, cx| {
            let mut good = mock(dep, cx)?;
            good.source.push_str("// generated during the conflicted command");
            Ok(good)
        })
        .unwrap()
        .unwrap();
        let ordinary = carrot_pkg::resolve::plan_sync(&p.path, None, carrot_pkg::resolve::Mode::default()).unwrap();
        let ordinary_path = p.path.join("carrot.lock");
        fs::write(&ordinary_path, b"another command changed the native lock").unwrap();
        assert!(prepare_txn::publish(vec![staged], Some(ordinary)).is_err());
        assert_eq!(fs::read(index).unwrap(), before_index);
        assert_eq!(fs::read(lock).unwrap(), before_lock);
        assert_eq!(fs::read(ordinary_path).unwrap(), b"another command changed the native lock");
    }

    #[test]
    fn large_member_maps_are_content_addressed_and_optional_for_module_loading() {
        let (p, manifest) = project("[foreign.npm]\nthing = \"1\"");
        prepare_with(&p.path, &manifest, LINUX, MODE, |dep, cx| {
            let mut got = mock(dep, cx)?;
            let path = cx.cache.join("source.d.ts");
            fs::write(&path, "export class Counter {}\n").unwrap();
            for n in 0..640 {
                got.origins.push(Origin {
                    item: format!("Counter.method_{n}"),
                    path: path.clone(),
                    line: 1,
                    column: 14,
                });
            }
            Ok(got)
        })
        .unwrap();
        let index = foreign_cache::index_path(&p.path, LINUX);
        let doc = Json::parse_strict(&fs::read_to_string(&index).unwrap()).unwrap();
        let entry = &doc.get("modules").as_array()[0];
        let map = entry.at(&["origin_map", "file"]).as_str().expect("large map is external");
        let snapshot = foreign_cache::load(&p.path, &manifest, LINUX);
        assert_eq!(snapshot.bindings[0].origins.len(), 640);
        assert!(snapshot.bindings[0].origins["Counter.method_639"].location().is_some());
        // A modified map is ignored; the independent module checksum still verifies.
        fs::write(index.parent().unwrap().join(map), "[]").unwrap();
        let snapshot = foreign_cache::load(&p.path, &manifest, LINUX);
        assert_eq!(snapshot.bindings.len(), 1);
        assert!(snapshot.bindings[0].origins.is_empty());
    }

    #[test]
    fn generated_map_locations_are_bound_to_actual_upstream_files() {
        let (p, manifest) = project("[foreign.npm]\nthing = \"1\"");
        prepare_with(&p.path, &manifest, LINUX, MODE, |dep, cx| {
            let mut got = mock(dep, cx)?;
            let path = cx.cache.join("source.d.ts");
            fs::write(&path, "export function thing_version(): number;\n").unwrap();
            got.origins.push(Origin { item: "thing_version".into(), path, line: 1, column: 17 });
            Ok(got)
        })
        .unwrap();
        let snapshot = foreign_cache::load(&p.path, &manifest, LINUX);
        let origin = &snapshot.bindings[0].origins["thing_version"];
        let (path, body, offset) = origin.location().unwrap();
        assert_eq!(&body[offset as usize..offset as usize + 13], "thing_version");
        fs::write(path, "export function not_a_match(): number;\n").unwrap();
        assert!(origin.location().is_none());
    }
}
