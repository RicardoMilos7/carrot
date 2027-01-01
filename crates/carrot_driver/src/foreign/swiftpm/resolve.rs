//! Exact SwiftPM source graph. Git reads objects rather than checking out filters,
//! hooks, symlinks or submodules. Original manifests are only evaluated by the
//! fail-closed sandbox, then rewritten to pinned local paths for compilation.

use super::manifest::{self, Location, Manifest, Requirement};
use super::sandbox::{Toolchain, capture};
use super::{Artifact, Context, Dependency};
use carrot_pkg::source::{Replacement, SourceConfig};
use carrot_query::semver::Version;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const MAX_FILE: usize = 32 * 1024 * 1024;
const MAX_TREE: usize = 128 * 1024 * 1024;
const MAX_TOTAL: usize = 512 * 1024 * 1024;
const MAX_PACKAGES: usize = 128;
const MAX_STEPS: usize = 512;

#[derive(Clone, Debug)]
enum SourceKind {
    Git(String),
    Local(PathBuf),
}

#[derive(Clone, Debug)]
struct Source {
    key: String,
    kind: SourceKind,
}

#[derive(Clone, Debug)]
struct Constraint {
    source: Source,
    requirements: Vec<Requirement>,
}

#[derive(Clone, Debug)]
struct Candidate {
    label: String,
    version: Option<Version>,
    commit: Option<String>,
    reference: Option<String>,
}

impl Candidate {
    fn accepts(&self, requirement: &Requirement) -> bool {
        match requirement {
            Requirement::Branch(branch) => self.label == format!("branch:{branch}"),
            Requirement::Revision(rev) => self.commit.as_ref() == Some(rev),
            Requirement::Path => self.commit.is_none() && self.label == "path",
            version => self.version.as_ref().is_some_and(|v| version.version(v)),
        }
    }

    fn pin(&self) -> String {
        match &self.commit {
            Some(commit) => format!("{}@{commit}", self.label),
            None => self.label.clone(),
        }
    }

    fn pinned(pin: &str) -> Result<Self, String> {
        if pin == "path" {
            return Ok(Self { label: pin.into(), version: None, commit: None, reference: None });
        }
        let (label, commit) = pin.rsplit_once('@').ok_or("SwiftPM Git pin is missing its exact revision")?;
        let commit = manifest::revision(commit)?;
        let version = if label.starts_with("branch:") || label.starts_with("revision:") {
            None
        } else {
            Some(Version::parse(label)?)
        };
        Ok(Self { label: label.to_owned(), version, reference: Some(commit.clone()), commit: Some(commit) })
    }
}

#[derive(Clone)]
pub(super) struct Node {
    pub identity: String,
    pub source_key: String,
    candidate: Candidate,
    pub tree: PathBuf,
    pub hash: String,
    pub manifest: Manifest,
    pub manifest_hash: String,
}

pub(super) struct Graph {
    pub root: String,
    pub nodes: BTreeMap<String, Node>,
}

impl Graph {
    pub(super) fn inputs(&self) -> Result<Vec<PathBuf>, String> {
        fn visit(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
            for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
                let entry = entry.map_err(|e| e.to_string())?;
                let ty = entry.file_type().map_err(|e| e.to_string())?;
                if ty.is_dir() {
                    visit(&entry.path(), out)?;
                } else if ty.is_file() {
                    out.push(entry.path());
                    if out.len() > 65536 {
                        return Err("SwiftPM dependency input count exceeds limit".into());
                    }
                } else {
                    return Err("non-regular SwiftPM source while recording dependency inputs".into());
                }
            }
            Ok(())
        }
        let mut files = Vec::new();
        for node in self.nodes.values() {
            visit(&node.tree, &mut files)?;
        }
        files.sort();
        files.dedup();
        Ok(files)
    }

    pub(super) fn artifacts(&self) -> Vec<Artifact> {
        self.nodes
            .values()
            .map(|n| {
                let mut dependencies = n.manifest.dependencies.iter().map(|d| d.identity.clone()).collect::<Vec<_>>();
                dependencies.sort();
                Artifact {
                    package: n.identity.clone(),
                    version: format!("{}#{}", n.candidate.pin(), n.manifest_hash),
                    source: n.source_key.clone(),
                    sha256: n.hash.clone(),
                    dependencies,
                    nuget: None,
                }
            })
            .collect()
    }
}

pub(super) fn resolve(dep: &Dependency, cx: &Context<'_>, swift: &Toolchain) -> Result<Graph, String> {
    let identity = manifest::identity(&dep.package)?;
    let source = match (dep.text("url"), dep.text("path")) {
        (Some(url), None) => root_git(url, cx.project)?,
        (None, Some(path)) => {
            let relative = manifest::safe_relative(path)?;
            {
                let path = cx.project.join(&relative);
                verify_path(cx.project, &path, true)?;
                Source { key: format!("path:{relative}"), kind: SourceKind::Local(path) }
            }
        }
        _ => return Err("SwiftPM dependency requires exactly one url or path".into()),
    };
    let requirement = Requirement::parse_root(&dep.version, matches!(source.kind, SourceKind::Local(_)))?;
    let mut constraints = BTreeMap::new();
    constraints.insert(identity.clone(), Constraint { source, requirements: vec![requirement] });
    let config = SourceConfig::load(cx.project)?;
    let previous = cx.previous.iter().map(|a| (a.package.clone(), a)).collect::<BTreeMap<_, _>>();
    let mut solver = Solver { cx, swift, config, previous, steps: 0, bytes: 0, lists: BTreeMap::new() };
    let nodes = solver
        .solve(constraints, BTreeMap::new())?
        .ok_or("SwiftPM requirements conflict: no single verified revision for every package identity")?;
    let graph = Graph { root: identity, nodes };
    verify_acyclic(&graph)?;
    if !cx.previous.is_empty() && graph.artifacts() != cx.previous {
        return Err("SwiftPM resolved graph or source checksum differs from the locked graph".into());
    }
    Ok(graph)
}

fn git_url(value: &str) -> Result<String, String> {
    let rest = value.strip_prefix("https://").ok_or("SwiftPM remote Git packages require HTTPS")?;
    let (host, path) = rest.split_once('/').ok_or("SwiftPM Git URL needs a repository path")?;
    if host.is_empty()
        || host.contains(['@', ':', '\\', '?', '#'])
        || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        || path.is_empty()
        || path.contains(['\\', '?', '#', '%'])
        || path.split('/').any(|p| p.is_empty() || matches!(p, "." | ".."))
        || value.len() > 4096
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(format!("invalid or credential-bearing SwiftPM Git URL {value:?}"));
    }
    Ok(format!("https://{}/{path}", host.to_ascii_lowercase()))
}

fn root_git(url: &str, project: &Path) -> Result<Source, String> {
    if url.starts_with("https://") {
        let url = git_url(url)?;
        return Ok(Source { key: url.clone(), kind: SourceKind::Git(url) });
    }
    let relative = url.strip_prefix("file:").unwrap_or(url);
    let relative = manifest::safe_relative(relative)?;
    let original = project.join(&relative);
    verify_path(project, &original, true)?;
    let path = original.canonicalize().map_err(|e| format!("open local Swift Git repository: {e}"))?;
    let root = project.canonicalize().map_err(|e| e.to_string())?;
    if !path.starts_with(&root) || !path.is_dir() {
        return Err("local Swift Git repository is outside the declaring project".into());
    }
    Ok(Source { key: format!("git-file:{relative}"), kind: SourceKind::Git(path.to_string_lossy().into_owned()) })
}

fn dependency_source(parent: &Node, location: &Location) -> Result<Source, String> {
    match location {
        Location::Git(url) if url.starts_with("https://") => {
            let url = git_url(url)?;
            Ok(Source { key: url.clone(), kind: SourceKind::Git(url) })
        }
        Location::Git(_) => {
            Err("transitive Swift Git URLs must be HTTPS; use a configured local source mirror for offline fixtures"
                .into())
        }
        Location::Local(relative) => {
            let path = parent.tree.join(relative);
            verify_path(&parent.tree, &path, true)?;
            let digest = carrot_sha256::hex(parent.source_key.as_bytes());
            Ok(Source { key: format!("nested:{digest}/{relative}"), kind: SourceKind::Local(path) })
        }
    }
}

struct Solver<'a> {
    cx: &'a Context<'a>,
    swift: &'a Toolchain,
    config: SourceConfig,
    previous: BTreeMap<String, &'a Artifact>,
    steps: usize,
    bytes: usize,
    lists: BTreeMap<String, Vec<Candidate>>,
}

impl Solver<'_> {
    fn solve(
        &mut self,
        constraints: BTreeMap<String, Constraint>,
        selected: BTreeMap<String, Node>,
    ) -> Result<Option<BTreeMap<String, Node>>, String> {
        self.steps += 1;
        if self.steps > MAX_STEPS || constraints.len() > MAX_PACKAGES {
            return Err("SwiftPM dependency resolver exceeded its bounded search or graph limit".into());
        }
        for (id, req) in &constraints {
            if let Some(node) = selected.get(id)
                && (node.source_key != req.source.key || !req.requirements.iter().all(|r| node.candidate.accepts(r)))
            {
                return Ok(None);
            }
        }
        let Some((id, next)) = constraints.iter().find(|(id, _)| !selected.contains_key(*id)) else {
            return Ok(Some(selected));
        };
        let candidates = self.candidates(id, next)?;
        for candidate in candidates {
            let node = self.snapshot(id, &next.source, candidate)?;
            let mut fresh = constraints.clone();
            let mut conflict = false;
            for dep in &node.manifest.dependencies {
                let source = dependency_source(&node, &dep.location)?;
                let item = fresh
                    .entry(dep.identity.clone())
                    .or_insert_with(|| Constraint { source: source.clone(), requirements: Vec::new() });
                if item.source.key != source.key {
                    conflict = true;
                    break;
                }
                item.requirements.push(dep.requirement.clone());
            }
            if conflict {
                continue;
            }
            let mut assigned = selected.clone();
            assigned.insert(id.clone(), node);
            if let Some(solution) = self.solve(fresh, assigned)? {
                return Ok(Some(solution));
            }
        }
        Ok(None)
    }

    fn candidates(&mut self, id: &str, c: &Constraint) -> Result<Vec<Candidate>, String> {
        if !self.previous.is_empty() {
            let pin = self
                .previous
                .get(id)
                .ok_or_else(|| format!("SwiftPM package {id} is not present in the pinned graph"))?;
            if pin.source != c.source.key {
                return Err(format!("SwiftPM package {id} source changed from its pin"));
            }
            let candidate =
                Candidate::pinned(pin.version.split_once('#').ok_or("SwiftPM pin missing manifest checksum")?.0)?;
            if !c.requirements.iter().all(|r| candidate.accepts(r)) {
                return Err(format!("SwiftPM package {id} pinned revision does not satisfy its requirements"));
            }
            return Ok(vec![candidate]);
        }
        if matches!(c.source.kind, SourceKind::Local(_)) {
            return Ok(c
                .requirements
                .iter()
                .all(|r| matches!(r, Requirement::Path))
                .then(|| Candidate { label: "path".into(), version: None, commit: None, reference: None })
                .into_iter()
                .collect());
        }
        let actual = self.actual_git(&c.source)?;
        if let Some(Requirement::Revision(rev)) = c.requirements.iter().find(|r| matches!(r, Requirement::Revision(_)))
        {
            let candidate = Candidate {
                label: format!("revision:{rev}"),
                version: None,
                commit: Some(rev.clone()),
                reference: Some(rev.clone()),
            };
            return Ok(c.requirements.iter().all(|r| candidate.accepts(r)).then_some(candidate).into_iter().collect());
        }
        let candidates = if let Some(list) = self.lists.get(&c.source.key) {
            list.clone()
        } else {
            if self.cx.offline && !Path::new(&actual).is_dir() {
                return Err(format!(
                    "offline cache missing SwiftPM revisions for {}; lock or fetch it first",
                    c.source.key
                ));
            }
            let refs = git(&["ls-remote", "--heads", "--tags", "--", &actual], 4 * 1024 * 1024)?;
            let list = parse_refs(&refs)?;
            self.lists.insert(c.source.key.clone(), list.clone());
            list
        };
        Ok(candidates.into_iter().filter(|v| c.requirements.iter().all(|r| v.accepts(r))).collect())
    }

    fn actual_git(&self, source: &Source) -> Result<String, String> {
        let SourceKind::Git(original) = &source.kind else {
            return Err("expected Git source".into());
        };
        match self.config.resolve(&source.key)? {
            None => Ok(original.clone()),
            Some(Replacement::Git(mirror)) if mirror.starts_with("https://") => git_url(&mirror),
            Some(Replacement::Git(mirror)) => {
                let path = PathBuf::from(mirror);
                let path = if path.is_absolute() { path } else { self.cx.project.join(path) };
                let path = path.canonicalize().map_err(|e| format!("open configured Swift Git mirror: {e}"))?;
                if !path.is_dir() {
                    return Err("configured Swift Git mirror is not a directory".into());
                }
                Ok(path.to_string_lossy().into_owned())
            }
            Some(Replacement::Directory(_)) => {
                Err("SwiftPM directory replacement does not establish a Git commit; configure a Git mirror instead"
                    .into())
            }
            Some(Replacement::Registry(_)) => Err("a SwiftPM Git source cannot be replaced with a registry".into()),
        }
    }

    fn snapshot(&mut self, id: &str, source: &Source, candidate: Candidate) -> Result<Node, String> {
        let cache = super::super::cache_dir(self.cx.cache, Path::new("swift-sources"))?;
        let source_key = carrot_sha256::hex(source.key.as_bytes());
        let pool = super::super::cache_dir(&cache, Path::new(&source_key))?;
        let (tree, hash, bytes) = match &source.kind {
            SourceKind::Local(path) => {
                let temp = crate::TempDir::new().map_err(|e| format!("create Swift source snapshot: {e}"))?;
                let mut bytes = 0;
                copy_plain(path, &temp.path, &mut bytes)?;
                let hash = tree_hash(&temp.path)?;
                let tree = pool.join(&hash);
                publish_tree(&temp.path, &tree)?;
                (tree, hash, bytes)
            }
            SourceKind::Git(_) => {
                let commit = candidate.commit.as_ref().ok_or("missing SwiftPM Git revision")?;
                let tree = pool.join(commit);
                if !tree.is_dir() {
                    if fs::symlink_metadata(&tree).is_ok() {
                        return Err("SwiftPM cached Git tree is not a plain directory".into());
                    }
                    let actual = self.actual_git(source)?;
                    if self.cx.offline && !Path::new(&actual).is_dir() {
                        return Err(format!("offline SwiftPM cache missing {} at {commit}", source.key));
                    }
                    let temp = crate::TempDir::new().map_err(|e| format!("create Swift Git snapshot: {e}"))?;
                    let bytes =
                        export_git(&actual, commit, candidate.reference.as_deref().unwrap_or(commit), &temp.path)?;
                    publish_tree(&temp.path, &tree)?;
                    self.bytes = self.bytes.saturating_add(bytes);
                }
                let (hash, bytes) = checked_tree(&tree)?;
                (tree, hash, bytes)
            }
        };
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > MAX_TOTAL {
            return Err("SwiftPM source graph exceeds the bounded source budget".into());
        }
        if let Some(pin) = self.previous.get(id)
            && (pin.sha256 != hash || pin.version.split_once('#').map(|(pin, _)| pin) != Some(candidate.pin().as_str()))
        {
            return Err(format!(
                "SwiftPM source integrity or revision mismatch for {id}; cached source does not match the verified pin"
            ));
        }
        let json_path = pool.join(format!("manifest-{hash}-{}.json", self.swift.version()));
        let json = if let Some(pin) = self.previous.get(id)
            && let Ok(bytes) = super::super::read_bounded(&json_path, 8 * 1024 * 1024)
        {
            let expected = pin.version.split_once('#').ok_or("missing manifest checksum")?.1;
            if carrot_sha256::hex(&bytes) != expected {
                return Err("SwiftPM manifest cache integrity mismatch".into());
            }
            carrot_lsp::json::Json::parse_strict(
                std::str::from_utf8(&bytes).map_err(|_| "invalid cached Swift manifest UTF-8")?,
            )
            .map_err(|_| "invalid cached Swift manifest JSON")?
        } else {
            let output = self.swift.manifest(&tree)?;
            // The manifest is untrusted data and always goes through policy
            // validation before it can guide another package fetch or build.
            Manifest::parse(&output)?;
            super::super::atomic_write(&json_path, output.to_text().as_bytes())?;
            output
        };
        let manifest = Manifest::parse(&json)?;
        let manifest_hash = carrot_sha256::hex(json.to_text().as_bytes());
        Ok(Node { identity: id.into(), source_key: source.key.clone(), candidate, tree, hash, manifest, manifest_hash })
    }
}

fn verify_acyclic(graph: &Graph) -> Result<(), String> {
    fn check(id: &str, graph: &Graph, stack: &mut BTreeSet<String>, done: &mut BTreeSet<String>) -> Result<(), String> {
        if done.contains(id) {
            return Ok(());
        }
        if !stack.insert(id.into()) {
            return Err(format!("cyclic SwiftPM package dependency at {id}"));
        }
        let node = graph.nodes.get(id).ok_or("SwiftPM dependency graph missing package")?;
        for dep in &node.manifest.dependencies {
            check(&dep.identity, graph, stack, done)?;
        }
        stack.remove(id);
        done.insert(id.into());
        Ok(())
    }
    check(&graph.root, graph, &mut BTreeSet::new(), &mut BTreeSet::new())
}

fn git(args: &[&str], cap: usize) -> Result<Vec<u8>, String> {
    let isolated = crate::TempDir::new().map_err(|e| format!("create isolated Git command directory: {e}"))?;
    let mut command = Command::new("git");
    command.current_dir(&isolated.path);
    // Prevent ambient Git configuration from injecting remote helpers, filters,
    // credential programs or a checkout hook. No package is ever checked out.
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    // Preserve the explicitly configured network proxy and public TLS trust,
    // but no authentication tokens, SSH agent or user Git configuration.
    for name in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "NO_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    command
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "http.followRedirects=false",
            "-c",
            "credential.helper=",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args);
    capture(&mut command, Duration::from_secs(90), cap)
}

fn parse_refs(bytes: &[u8]) -> Result<Vec<Candidate>, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "Git refs are not UTF-8")?;
    let mut refs = BTreeMap::new();
    for line in text.lines() {
        let (commit, name) = line.split_once('\t').ok_or("invalid Git ref listing")?;
        refs.insert(name.to_owned(), manifest::revision(commit)?);
        if refs.len() > 16384 {
            return Err("SwiftPM repository has too many refs".into());
        }
    }
    let mut tags = BTreeMap::<Version, Candidate>::new();
    let mut branches = Vec::new();
    for (name, commit) in &refs {
        if let Some(tag) = name.strip_prefix("refs/tags/") {
            if tag.ends_with("^{}") {
                continue;
            }
            let raw = tag.strip_prefix('v').unwrap_or(tag);
            let Ok(version) = Version::parse(raw) else {
                continue;
            };
            let commit = refs.get(&format!("{name}^{{}}")).unwrap_or(commit).clone();
            let next = Candidate {
                label: version.to_string(),
                version: Some(version.clone()),
                commit: Some(commit.clone()),
                reference: Some(name.clone()),
            };
            if let Some(previous) = tags.get(&version)
                && previous.commit.as_deref() != Some(&commit)
            {
                return Err(format!("ambiguous SwiftPM version tag {version} names two commits"));
            }
            tags.insert(version, next);
        } else if let Some(branch) = name.strip_prefix("refs/heads/") {
            if manifest::branch_name(branch).is_ok() {
                branches.push(Candidate {
                    label: format!("branch:{branch}"),
                    version: None,
                    commit: Some(commit.clone()),
                    reference: Some(name.clone()),
                });
            }
        }
    }
    let mut result = tags.into_values().rev().collect::<Vec<_>>();
    result.extend(branches);
    Ok(result)
}

fn export_git(url: &str, commit: &str, reference: &str, out: &Path) -> Result<usize, String> {
    let temp = crate::TempDir::new().map_err(|e| format!("create Swift Git object cache: {e}"))?;
    let db = temp.path.to_str().ok_or("Swift Git scratch path is not UTF-8")?;
    git(&["init", "--bare", "--quiet", db], 64 * 1024)?;
    git(&["--git-dir", db, "fetch", "--quiet", "--depth=1", "--no-tags", "--", url, reference], 1024 * 1024)?;
    let head = git(&["--git-dir", db, "rev-parse", "--verify", "FETCH_HEAD^{commit}"], 64 * 1024)?;
    if std::str::from_utf8(&head).map_err(|_| "invalid Git HEAD")?.trim() != commit {
        return Err("SwiftPM Git reference moved while retrieving its pinned commit".into());
    }
    let tree = git(&["--git-dir", db, "ls-tree", "-r", "-z", commit], 16 * 1024 * 1024)?;
    let mut bytes = 0usize;
    for row in tree.split(|&b| b == 0).filter(|r| !r.is_empty()) {
        let row = std::str::from_utf8(row).map_err(|_| "non-UTF-8 Swift Git source path")?;
        let (metadata, path) = row.split_once('\t').ok_or("invalid Git tree entry")?;
        if path.split('/').any(|name| matches!(name, ".git" | ".build" | ".swiftpm" | "target" | "Package.resolved")) {
            continue;
        }
        let path = manifest::safe_relative(path)?;
        let parts = metadata.split_ascii_whitespace().collect::<Vec<_>>();
        let [mode, "blob", oid] = parts.as_slice() else {
            return Err(format!("refused Git submodule or special entry {path}"));
        };
        if !matches!(*mode, "100644" | "100755") {
            return Err(format!("refused Git symlink or special entry {path}"));
        }
        let oid = manifest::revision(oid)?;
        let data = git(&["--git-dir", db, "cat-file", "blob", &oid], MAX_FILE)?;
        bytes = bytes.saturating_add(data.len());
        if bytes > MAX_TREE {
            return Err("SwiftPM Git source exceeds per-package size limit".into());
        }
        let dest = out.join(path);
        fs::create_dir_all(dest.parent().ok_or("invalid source path")?).map_err(|e| e.to_string())?;
        fs::write(dest, data).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

fn verify_path(root: &Path, path: &Path, dir: bool) -> Result<(), String> {
    let relative = path.strip_prefix(root).map_err(|_| "source path escapes the verified package")?;
    let mut current = root.to_path_buf();
    if !fs::symlink_metadata(&current).is_ok_and(|m| m.is_dir()) {
        return Err("SwiftPM source root is not a plain directory".into());
    }
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err("unsafe source path".into());
        };
        current.push(name);
        let info = fs::symlink_metadata(&current).map_err(|e| e.to_string())?;
        if info.file_type().is_symlink() || (!info.is_file() && !info.is_dir()) {
            return Err("refused SwiftPM symlink or special source entry".into());
        }
    }
    if dir && !current.is_dir() {
        return Err("SwiftPM expected a plain source directory".into());
    }
    Ok(())
}

pub(super) fn copy_plain(source: &Path, dest: &Path, bytes: &mut usize) -> Result<(), String> {
    if !fs::symlink_metadata(source).is_ok_and(|m| m.is_dir()) {
        return Err(format!("SwiftPM source {} must be a plain directory", source.display()));
    }
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let file = entry.file_name();
        let name = file.to_str().ok_or("non-UTF-8 SwiftPM source name")?;
        if matches!(name, ".git" | ".build" | ".swiftpm" | "target" | "Package.resolved") {
            continue;
        }
        manifest::safe_relative(name)?;
        let path = entry.path();
        let info = entry.file_type().map_err(|e| e.to_string())?;
        if info.is_dir() {
            copy_plain(&path, &dest.join(file), bytes)?;
        } else if info.is_file() {
            let data = super::super::read_bounded(&path, MAX_FILE)?;
            *bytes = bytes.saturating_add(data.len());
            if *bytes > MAX_TREE {
                return Err("SwiftPM source exceeds per-package size limit".into());
            }
            fs::write(dest.join(file), data).map_err(|e| e.to_string())?;
        } else {
            return Err(format!("refused non-regular SwiftPM source {}", path.display()));
        }
    }
    Ok(())
}

fn checked_tree(path: &Path) -> Result<(String, usize), String> {
    fn collect(base: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
        let info = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
        if !info.is_dir() {
            return Err("invalid SwiftPM source tree".into());
        }
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let e = entry.map_err(|e| e.to_string())?;
            let ty = e.file_type().map_err(|e| e.to_string())?;
            let path = e.path();
            let relative = path
                .strip_prefix(base)
                .map_err(|_| "source escaped its root")?
                .to_str()
                .ok_or("source name is not UTF-8")?
                .replace('\\', "/");
            manifest::safe_relative(&relative)?;
            if ty.is_dir() {
                collect(base, &path, files)?;
            } else if ty.is_file() {
                files.push((relative, path));
                if files.len() > 32768 {
                    return Err("SwiftPM source tree contains too many files".into());
                }
            } else {
                return Err("refused SwiftPM special source file".into());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(path, path, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = carrot_sha256::Sha256::new();
    let mut total = 0usize;
    for (rel, file) in files {
        let data = super::super::read_bounded(&file, MAX_FILE)?;
        total = total.saturating_add(data.len());
        if total > MAX_TREE {
            return Err("SwiftPM source exceeds per-package size limit".into());
        }
        h.update(rel.as_bytes());
        h.update(&[0]);
        h.update(data.len().to_string().as_bytes());
        h.update(&[0]);
        h.update(&data);
    }
    Ok((h.finish_hex(), total))
}

fn tree_hash(path: &Path) -> Result<String, String> {
    checked_tree(path).map(|(hash, _)| hash)
}

fn publish_tree(source: &Path, dest: &Path) -> Result<(), String> {
    // TempDir may be on a different filesystem than the build cache. Copy to
    // a staged directory beside the final path, then publish by rename.
    if dest.exists() {
        if tree_hash(source)? != tree_hash(dest)? {
            return Err("SwiftPM source cache content is not the verified snapshot".into());
        }
        return Ok(());
    }
    let parent = dest.parent().ok_or("SwiftPM source cache has no parent")?;
    let stage = parent.join(format!(
        ".stage-{}-{}",
        std::process::id(),
        dest.file_name().unwrap_or_default().to_string_lossy()
    ));
    fs::create_dir(&stage).map_err(|e| format!("stage SwiftPM source snapshot: {e}"))?;
    let result = (|| {
        let mut bytes = 0;
        copy_plain(source, &stage, &mut bytes)?;
        if tree_hash(source)? != tree_hash(&stage)? {
            return Err("SwiftPM source changed while staging".into());
        }
        fs::rename(&stage, dest).map_err(|e| format!("publish SwiftPM source snapshot: {e}"))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_tags_and_peeled_refs_are_deterministic() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let refs =
            format!("{a}\trefs/tags/v1.0.0\n{b}\trefs/tags/v1.0.0^{{}}\n{a}\trefs/tags/2.0.0\n{b}\trefs/heads/main\n");
        let list = parse_refs(refs.as_bytes()).unwrap();
        assert_eq!(list[0].label, "2.0.0");
        assert_eq!(list[1].commit.as_deref(), Some(b.as_str()));
        assert_eq!(list[2].label, "branch:main");
    }

    #[test]
    fn remote_helpers_and_credentials_are_not_package_urls() {
        for bad in
            ["ssh://evil/pkg", "https://user:pass@evil/pkg", "ext::command", "file:///tmp/x", "https://evil/../pkg"]
        {
            assert!(git_url(bad).is_err());
        }
    }
}
