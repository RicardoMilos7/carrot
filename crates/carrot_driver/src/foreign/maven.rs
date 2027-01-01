//! Static Maven resolution and JVM bindgen (#1976).
//! Maven/Gradle and artifact-provided build logic are never run.

#[path = "maven/bind.rs"]
mod bind;
#[cfg(test)]
#[path = "maven/tests.rs"]
mod tests;
#[path = "maven/xml.rs"]
mod xml;

use super::{Artifact, Context, Dependency, OptionValue, Prepared};
use carrot_lsp::json::Json;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

const CENTRAL: &str = "https://repo.maven.apache.org/maven2";
const METADATA_LIMIT: u64 = 2 * 1024 * 1024;
const JAR_LIMIT: u64 = 64 * 1024 * 1024;
const MAX_MODELS: usize = 512;
const MAX_EDGES: usize = 4096;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Coordinate {
    group: String,
    name: String,
    version: String,
    classifier: String,
}

type Identity = (String, String, String);
type Exclusion = (String, String);
type ModuleEdges = (Vec<Edge>, Option<String>);

fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

impl Coordinate {
    fn new(group: &str, name: &str, version: &str, classifier: &str) -> Result<Self, String> {
        if group.split('.').any(|p| !component(p))
            || !component(name)
            || (!classifier.is_empty() && !component(classifier))
        {
            return Err(format!("invalid Maven coordinate {group}:{name}:{classifier}"));
        }
        let upper = version.to_ascii_uppercase();
        if !component(version) || ["LATEST", "RELEASE"].contains(&upper.as_str()) || upper.ends_with("-SNAPSHOT") {
            return Err(format!("Maven dependency {group}:{name} needs an exact release version, not {version:?}"));
        }
        Ok(Self { group: group.into(), name: name.into(), version: version.into(), classifier: classifier.into() })
    }

    fn key(&self) -> Identity {
        (self.group.clone(), self.name.clone(), self.classifier.clone())
    }

    fn package(&self, extension: &str) -> String {
        if extension != "jar" || self.classifier.is_empty() {
            format!("{}:{}:{}@{extension}", self.group, self.name, self.version)
        } else {
            format!("{}:{}:{}:{}@{extension}", self.group, self.name, self.classifier, self.version)
        }
    }

    fn file(&self, extension: &str) -> String {
        let suffix = if extension != "jar" || self.classifier.is_empty() {
            String::new()
        } else {
            format!("-{}", self.classifier)
        };
        format!(
            "{}/{}/{}/{}-{}{suffix}.{extension}",
            self.group.replace('.', "/"),
            self.name,
            self.version,
            self.name,
            self.version,
        )
    }

    fn metadata(&self) -> Self {
        Self { classifier: String::new(), ..self.clone() }
    }

    fn display(&self) -> String {
        format!("{}:{}:{}", self.group, self.name, self.version)
    }
}

fn option<'a>(dep: &'a Dependency, name: &str) -> Result<Option<&'a str>, String> {
    match dep.options.get(name) {
        None => Ok(None),
        Some(OptionValue::Text(text)) => Ok(Some(text)),
        Some(_) => Err(format!("Maven option {name:?} must be a string")),
    }
}

fn options<'a>(dep: &'a Dependency, name: &str) -> Result<&'a [String], String> {
    match dep.options.get(name) {
        None => Ok(&[]),
        Some(OptionValue::List(list)) => Ok(list),
        Some(_) => Err(format!("Maven option {name:?} must be an array of strings")),
    }
}

fn exclusions(entries: &[String]) -> Result<BTreeSet<Exclusion>, String> {
    entries
        .iter()
        .map(|pair| {
            let (g, a) = pair.split_once(':').ok_or_else(|| format!("invalid Maven exclusion {pair:?}"))?;
            exclusion(g, a)
        })
        .collect()
}

fn exclusion(g: &str, a: &str) -> Result<Exclusion, String> {
    if (!component(g) && g != "*") || (!component(a) && a != "*") {
        return Err(format!("invalid Maven exclusion {g}:{a}"));
    }
    Ok((g.into(), a.into()))
}

fn excluded(set: &BTreeSet<Exclusion>, coord: &Coordinate) -> bool {
    set.iter().any(|(g, a)| (g == "*" || g == &coord.group) && (a == "*" || a == &coord.name))
}

#[derive(Clone)]
enum Repository {
    Local { directory: PathBuf, url: String },
    Https(String),
}

impl Repository {
    fn parse(value: &str, project: &Path) -> Result<Self, String> {
        if let Some(tail) = value.strip_prefix("https://") {
            let authority = tail.split('/').next().unwrap_or("");
            if authority.is_empty()
                || authority.contains('@')
                || !authority.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
                || value.chars().any(|c| c.is_control() || matches!(c, '?' | '#' | '\\' | ' ' | '%'))
                || tail.split('/').any(|s| matches!(s, "." | ".."))
            {
                return Err("invalid HTTPS Maven repository URL".into());
            }
            return Ok(Self::Https(value.trim_end_matches('/').into()));
        }
        let path = if value.starts_with("file:") {
            super::file_url_path(value)?
        } else if value.contains("://") {
            return Err("Maven repository must be HTTPS or an explicit local directory".into());
        } else {
            PathBuf::from(value)
        };
        let canonical = project.join(path).canonicalize().map_err(|e| format!("Maven repository {value}: {e}"))?;
        if !canonical.is_dir() {
            return Err(format!("Maven repository {} is not a directory", canonical.display()));
        }
        let url = super::file_path_url(&canonical)?;
        Ok(Self::Local { directory: canonical, url })
    }

    fn source(&self, relative: &str) -> String {
        match self {
            Self::Local { url, .. } => format!("{}/{relative}", url.trim_end_matches('/')),
            Self::Https(url) => format!("{url}/{relative}"),
        }
    }

    fn read(&self, relative: &str, limit: u64, offline: bool) -> Result<Option<Vec<u8>>, String> {
        let location = self.source(relative);
        match self {
            Self::Local { directory: base, .. } => {
                let path = match base.join(relative).canonicalize() {
                    Ok(path) => path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(error) => return Err(format!("cannot resolve {location}: {error}")),
                };
                if !path.starts_with(base) || !path.is_file() {
                    return Err(format!("Maven artifact escapes its repository or is not a regular file: {location}"));
                }
                read_file(&path, limit).map(Some)
            }
            Self::Https(_) if offline => Err(format!("Maven cache is missing {location} in offline mode")),
            Self::Https(_) => {
                // -q must be first: never honor user curl config, implicit redirects, or protocols.
                let mut child = Command::new("curl")
                    .args(["-q", "--proto", "=https", "--silent", "--show-error", "--max-time", "25"])
                    .args(["--max-filesize", &limit.to_string(), "--write-out", "%{http_code}", "--", &location])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()
                    .map_err(|e| format!("cannot start HTTPS Maven fetch for {location}: {e}"))?;
                let mut bytes = Vec::new();
                let result = child.stdout.take().unwrap().take(limit + 4).read_to_end(&mut bytes);
                if result.is_err() || bytes.len() as u64 > limit + 3 {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Maven artifact exceeds {limit} bytes or could not be read: {location}"));
                }
                let status = child.wait().map_err(|e| format!("cannot wait for Maven fetch: {e}"))?;
                if !status.success() || bytes.len() < 3 {
                    return Err(format!("HTTPS Maven fetch failed ({status}): {location}"));
                }
                let code = bytes.split_off(bytes.len() - 3);
                match code.as_slice() {
                    b"200" => Ok(Some(bytes)),
                    b"404" => Ok(None),
                    _ => Err(format!("HTTPS Maven fetch {}: {location}", String::from_utf8_lossy(&code))),
                }
            }
        }
    }
}

fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let info = fs::symlink_metadata(path).map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    if !info.is_file() || info.len() > limit {
        return Err(format!("{} is not a regular Maven file within its size limit ({limit} bytes)", path.display()));
    }
    let file = File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{} exceeds the Maven artifact size limit {limit}", path.display()));
    }
    Ok(bytes)
}

fn sha256_valid(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit())
}

fn reviewed_checksums(entries: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut checksums = BTreeMap::new();
    for entry in entries {
        let (relative, hash) = entry.split_once('=').ok_or("Maven checksums require repository/path.ext=sha256")?;
        if relative.len() > 1024
            || !relative.contains('/')
            || !relative.split('/').all(component)
            || ![".pom", ".module", ".jar"].iter().any(|extension| relative.ends_with(extension))
            || !sha256_valid(hash)
        {
            return Err(format!("invalid reviewed Maven checksum entry {entry:?}"));
        }
        if checksums.insert(relative.into(), hash.to_ascii_lowercase()).is_some() {
            return Err(format!("duplicate reviewed Maven checksum for {relative}"));
        }
    }
    Ok(checksums)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().ok_or("Maven cache path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create Maven cache {}: {e}", parent.display()))?;
    let tmp = parent.join(format!(".jvm-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let result = (|| {
        let mut file = OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        file.write_all(bytes)?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(|e| format!("cannot publish Maven cache file {}: {e}", path.display()))
}

#[derive(Clone)]
struct Edge {
    coord: Coordinate,
    exclusions: BTreeSet<Exclusion>,
}

#[derive(Default, Clone)]
struct Model {
    properties: BTreeMap<String, String>,
    managed: BTreeMap<Identity, (String, BTreeSet<Exclusion>)>,
    dependencies: Vec<Edge>,
    pom_only: bool,
}

struct Resolve<'a, 'cx> {
    cx: &'a Context<'cx>,
    repository: Repository,
    cache: PathBuf,
    artifacts: BTreeMap<String, Artifact>,
    inputs: BTreeSet<PathBuf>,
    models: BTreeMap<Coordinate, Model>,
    stack: BTreeSet<Coordinate>,
    cached_paths: BTreeMap<String, PathBuf>,
    reviewed: BTreeMap<String, String>,
}

impl Resolve<'_, '_> {
    fn get(
        &mut self,
        coord: &Coordinate,
        kind: &str,
        missing_ok: bool,
        expected: Option<&str>,
    ) -> Result<Option<Vec<u8>>, String> {
        let package = coord.package(kind);
        let relative = coord.file(kind);
        let source = self.repository.source(&relative);
        let limit = if kind == "jar" { JAR_LIMIT } else { METADATA_LIMIT };
        let pinned = self
            .cx
            .previous
            .iter()
            .find(|row| row.package == package && row.version == coord.version && row.source == source);
        let reviewed = self.reviewed.get(&relative);
        let mut digest = pinned
            .map(|row| row.sha256.to_ascii_lowercase())
            .or_else(|| reviewed.cloned())
            .or_else(|| expected.map(str::to_ascii_lowercase));
        if let Some(already) = self.artifacts.get(&source) {
            if digest.is_some_and(|pinned| pinned != already.sha256) {
                return Err(format!("conflicting Maven SHA-256 values for {source}"));
            }
            return read_file(&self.cached_paths[&source], limit).map(Some);
        }
        if let Some(value) = digest.as_deref() {
            if !sha256_valid(value) {
                return Err(format!("invalid SHA-256 lock value for {source}"));
            }
            if reviewed.is_some_and(|reviewed| value != reviewed) {
                return Err(format!("locked SHA-256 differs from reviewed Maven checksum for {source}"));
            }
            if expected.is_some_and(|expected| !value.eq_ignore_ascii_case(expected)) {
                return Err(format!("locked SHA-256 differs from Maven module metadata for {source}"));
            }
        }
        if pinned.is_none() && self.cx.locked {
            return if missing_ok {
                Ok(None)
            } else {
                Err(format!("Maven lock is missing {source}; run carrot build without --locked to resolve"))
            };
        }
        let hit = digest.as_ref().map(|hash| self.cache.join(format!("{hash}.{kind}")));
        let bytes = if let Some(path) = hit.as_ref().filter(|path| path.exists()) {
            read_file(path, limit)?
        } else {
            let Some(data) = self.repository.read(&relative, limit, self.cx.offline)? else {
                return if missing_ok && pinned.is_none() {
                    Ok(None)
                } else {
                    Err(format!("Maven artifact not found: {source}"))
                };
            };
            if digest.is_none() {
                let sidecar = self
                    .repository
                    .read(&format!("{relative}.sha256"), 1024, self.cx.offline)?
                    .ok_or_else(|| format!("Maven SHA-256 sidecar missing for {source}; use a verified mirror or declare a reviewed digest in checksums"))?;
                let text =
                    std::str::from_utf8(&sidecar).map_err(|_| format!("invalid SHA-256 sidecar for {source}"))?;
                let value = text
                    .split_whitespace()
                    .next()
                    .filter(|v| sha256_valid(v))
                    .ok_or_else(|| format!("invalid SHA-256 sidecar for {source}"))?;
                digest = Some(value.to_ascii_lowercase());
            }
            data
        };
        let actual = carrot_sha256::hex(&bytes);
        let digest = digest.unwrap();
        if actual != digest.to_ascii_lowercase() {
            return Err(format!("Maven SHA-256 mismatch for {source}: expected {digest}, got {actual}"));
        }
        let path = self.cache.join(format!("{actual}.{kind}"));
        if !path.exists() {
            atomic_write(&path, &bytes)?;
        }
        self.inputs.insert(path.clone());
        self.cached_paths.insert(source.clone(), path);
        self.artifacts.insert(
            source.clone(),
            Artifact {
                package,
                version: coord.version.clone(),
                source,
                sha256: actual,
                dependencies: Vec::new(),
                nuget: None,
            },
        );
        Ok(Some(bytes))
    }

    fn deps_for(&mut self, coord: &Coordinate, kind: &str, deps: Vec<String>) {
        if let Some(item) = self.artifacts.get_mut(&self.repository.source(&coord.file(kind))) {
            item.dependencies.extend(deps);
            item.dependencies.sort();
            item.dependencies.dedup();
        }
    }

    fn model(&mut self, coord: &Coordinate) -> Result<Model, String> {
        let coord = coord.metadata();
        if let Some(cached) = self.models.get(&coord) {
            return Ok(cached.clone());
        }
        if self.models.len() + self.stack.len() >= MAX_MODELS || self.stack.len() >= 32 {
            return Err("Maven parent/BOM graph exceeds its supported size or depth".into());
        }
        if !self.stack.insert(coord.clone()) {
            return Err(format!("cyclic Maven parent or BOM: {}", coord.display()));
        }
        let model = self.parse_model(&coord).map_err(|e| format!("{} POM: {e}", coord.display()))?;
        self.stack.remove(&coord);
        self.models.insert(coord, model.clone());
        Ok(model)
    }

    fn parse_model(&mut self, coord: &Coordinate) -> Result<Model, String> {
        let root = xml::project(&self.get(coord, "pom", false, None)?.unwrap())?;
        let mut lineage = Vec::new();
        let mut model = Model::default();
        let mut parent_model = Vec::new();
        if let Some(parent) = root.child("parent") {
            let parent = Coordinate::new(
                required(parent, "groupId")?,
                required(parent, "artifactId")?,
                required(parent, "version")?,
                "",
            )?;
            model = self.model(&parent)?;
            parent_model = std::mem::take(&mut model.dependencies);
            model.properties.insert("project.parent.groupId".into(), parent.group.clone());
            model.properties.insert("project.parent.version".into(), parent.version.clone());
            model.properties.insert("project.parent.artifactId".into(), parent.name.clone());
            lineage.push(parent.package("pom"));
        }
        for (key, value) in [("groupId", &coord.group), ("artifactId", &coord.name), ("version", &coord.version)] {
            if let Some(declared) = root.get(key)
                && !declared.contains("${")
                && declared != value
            {
                return Err(format!("Maven POM {key} {declared:?} does not match expected {value:?}"));
            }
            model.properties.insert(format!("project.{key}"), value.clone());
            model.properties.insert(format!("pom.{key}"), value.clone());
        }
        if let Some(props) = root.child("properties") {
            for property in props.all() {
                if matches!(
                    property.name.as_str(),
                    "project.groupId"
                        | "project.artifactId"
                        | "project.version"
                        | "project.parent.groupId"
                        | "project.parent.artifactId"
                        | "project.parent.version"
                        | "pom.groupId"
                        | "pom.artifactId"
                        | "pom.version"
                ) {
                    return Err(format!("Maven property {} would override protected project metadata", property.name));
                }
                model.properties.insert(property.name.clone(), property.text().to_string());
            }
        }
        let managed = root.child("dependencyManagement").and_then(|dm| dm.child("dependencies"));
        // Local declarations override imported BOMs. First import wins when BOMs disagree.
        let mut imported = BTreeMap::new();
        if let Some(managed) = managed {
            for node in managed.children("dependency") {
                if node.get("scope") != Some("import") {
                    continue;
                }
                if node.get("type") != Some("pom") {
                    return Err("scope=import requires a Maven BOM with type=pom".into());
                }
                let edge = pom_edge(node, &model, true)?;
                let bom = self.model(&edge.coord)?;
                lineage.push(edge.coord.package("pom"));
                for (id, value) in bom.managed {
                    imported.entry(id).or_insert(value);
                }
            }
            model.managed.extend(imported);
            for node in managed.children("dependency").filter(|n| n.get("scope") != Some("import")) {
                let edge = pom_edge(node, &model, true)?;
                model.managed.insert(edge.coord.key(), (edge.coord.version.clone(), edge.exclusions));
            }
        }
        let mut overridden = BTreeSet::new();
        if let Some(deps) = root.child("dependencies") {
            for node in deps.children("dependency") {
                let scope = resolved(node.get("scope").unwrap_or("compile"), &model.properties)?;
                let optional = resolved(node.get("optional").unwrap_or("false"), &model.properties)?;
                if !matches!(optional.as_str(), "true" | "false") {
                    return Err(format!("invalid Maven optional flag {optional:?}"));
                }
                if matches!(scope.as_str(), "test" | "system" | "provided" | "import") || optional == "true" {
                    continue;
                }
                if !matches!(scope.as_str(), "compile" | "runtime") {
                    return Err(format!("unsupported Maven dependency scope {scope:?}"));
                }
                let typ = resolved(node.get("type").unwrap_or("jar"), &model.properties)?;
                if typ != "jar" && typ != "bundle" {
                    return Err(format!("unsupported Maven runtime dependency packaging {typ:?}"));
                }
                let edge = pom_edge(node, &model, false)?;
                if !overridden.insert(edge.coord.key()) {
                    return Err(format!("duplicate Maven dependency {}", edge.coord.display()));
                }
                model.dependencies.push(edge);
            }
        }
        model.dependencies.extend(parent_model.into_iter().filter(|edge| !overridden.contains(&edge.coord.key())));
        model.pom_only = root.get("packaging") == Some("pom");
        self.deps_for(coord, "pom", lineage);
        Ok(model)
    }

    fn module_edges(&mut self, coord: &Coordinate, variant: Option<&str>) -> Result<Option<ModuleEdges>, String> {
        let location = self.repository.source(&coord.file("module"));
        let known = self.cx.previous.iter().any(|row| row.source == location);
        // When offline without a lock, an absent optional file can only be inspected in a local repository.
        if self.cx.offline && !known && matches!(self.repository, Repository::Https(_)) {
            return if variant.is_some() {
                Err(format!("Maven variant requires a cached module file: {location}"))
            } else {
                Ok(None)
            };
        }
        let Some(bytes) = self.get(coord, "module", true, None)? else {
            return if variant.is_some() {
                Err(format!("Maven variant metadata missing: {location}"))
            } else {
                Ok(None)
            };
        };
        let metadata = Json::parse(std::str::from_utf8(&bytes).map_err(|_| "Maven module metadata is not UTF-8")?)
            .map_err(|e| format!("invalid Maven module {location}: {e}"))?;
        if metadata.get("formatVersion").as_str() != Some("1.1") {
            return Err(format!("unsupported Maven module metadata format: {location}"));
        }
        // Gradle multiplatform coordinates may expose only metadata or external JVM variants.
        // Don't silently pick JS, Native, or an available-at artifact. Users can select the published -jvm coordinate.
        let candidates: Vec<_> = metadata
            .get("variants")
            .as_array()
            .iter()
            .filter(|entry| {
                let attrs = entry.get("attributes");
                let platform = attrs.get("org.jetbrains.kotlin.platform.type").as_str();
                let usage = attrs.get("org.gradle.usage").as_str();
                let library = attrs.get("org.gradle.category").as_str();
                if let Some(name) = variant
                    && entry.get("name").as_str() != Some(name)
                {
                    return false;
                }
                matches!(platform, None | Some("jvm"))
                    && usage == Some("java-runtime")
                    && matches!(library, None | Some("library"))
                    && entry.get("files").as_array().iter().any(|file| {
                        file.get("name").as_str().is_some_and(|name| coord.file("jar").ends_with(&format!("/{name}")))
                    })
            })
            .collect();
        if candidates.is_empty() {
            return if variant.is_some() {
                Err(format!("unsupported or unpublished JVM runtime variant in {location}"))
            } else {
                Ok(None)
            };
        }
        if candidates.len() != 1 {
            return Err(format!("ambiguous runtime variants in {location}; specify a Maven variant"));
        }
        let explicit = variant.is_some();
        let variant = candidates[0];
        let files = variant.get("files").as_array();
        let expected = files
            .iter()
            .find(|file| file.get("name").as_str().is_some_and(|name| coord.file("jar").ends_with(&format!("/{name}"))))
            .and_then(|file| file.get("sha256").as_str())
            .map(str::to_string);
        // Preserve Maven POM resolution by default; only the explicitly selected Gradle variant
        // controls dependency selection. Use module file hashes for either mode where possible.
        let mut dependencies = Vec::new();
        if !explicit {
            return Ok(Some((dependencies, expected)));
        }
        if !variant.get("dependencyConstraints").as_array().is_empty() {
            return Err(format!(
                "Maven Gradle runtime variant dependency constraints are not supported: {location}; use the POM"
            ));
        }
        for dependency in variant.get("dependencies").as_array() {
            let version = dependency.get("version");
            let pin =
                version.get("strictly").as_str().or_else(|| version.get("requires").as_str()).ok_or_else(|| {
                    format!("Maven Gradle variant has a dependency without an exact version: {location}")
                })?;
            let group = dependency.get("group").as_str().ok_or("Maven variant dependency missing group")?;
            let name = dependency.get("module").as_str().ok_or("Maven variant dependency missing module")?;
            let mut excluded = BTreeSet::new();
            for entry in dependency.get("excludes").as_array() {
                excluded.insert(exclusion(
                    entry.get("group").as_str().unwrap_or("*"),
                    entry.get("module").as_str().unwrap_or("*"),
                )?);
            }
            dependencies.push(Edge { coord: Coordinate::new(group, name, pin, "")?, exclusions: excluded });
        }
        Ok(Some((dependencies, expected)))
    }

    fn graph(
        &mut self,
        root: Coordinate,
        variant: Option<&str>,
        root_exclusions: BTreeSet<Exclusion>,
    ) -> Result<Vec<PathBuf>, String> {
        let mut pending = VecDeque::from([(root.clone(), root_exclusions, None)]);
        let mut selected: BTreeMap<Identity, Coordinate> = BTreeMap::new();
        let mut visited = BTreeSet::new();
        let mut paths = Vec::new();
        let mut edges = 0;
        while let Some((request, excluded_set, from)) = pending.pop_front() {
            edges += 1;
            if edges > MAX_EDGES {
                return Err("Maven transitive graph exceeds its supported edge count".into());
            }
            let key = request.key();
            let fresh = !selected.contains_key(&key);
            let chosen = selected.entry(key).or_insert(request).clone();
            let model = self.model(&chosen)?;
            if model.pom_only {
                return Err(format!("{} is a POM-only artifact, not a JVM runtime JAR", chosen.display()));
            }
            if fresh {
                let module = self.module_edges(&chosen, if chosen == root { variant } else { None })?;
                let expected = module.as_ref().and_then(|(_, digest)| digest.as_deref());
                self.get(&chosen, "jar", false, expected)?;
                let source = self.repository.source(&chosen.file("jar"));
                paths.push(self.cached_paths[&source].clone());
                let mut dependencies = vec![chosen.package("pom")];
                if self.artifacts.contains_key(&self.repository.source(&chosen.file("module"))) {
                    dependencies.push(chosen.package("module"));
                }
                self.deps_for(&chosen, "jar", dependencies);
            }
            if let Some(parent) = from {
                self.deps_for(&parent, "jar", vec![chosen.package("jar")]);
            }
            if !visited.insert((chosen.clone(), excluded_set.clone())) {
                continue;
            }
            let dependencies = if let Some(variant) = variant.filter(|_| chosen == root) {
                self.module_edges(&chosen, Some(variant))?.unwrap().0
            } else {
                model.dependencies
            };
            for edge in dependencies {
                if !excluded(&excluded_set, &edge.coord) {
                    let next = excluded_set.union(&edge.exclusions).cloned().collect();
                    pending.push_back((edge.coord, next, Some(chosen.clone())));
                }
            }
        }
        Ok(paths)
    }
}

fn required<'a>(node: &'a xml::Node, key: &str) -> Result<&'a str, String> {
    node.get(key).ok_or_else(|| format!("Maven {} requires {key}", node.name))
}

fn resolved(value: &str, props: &BTreeMap<String, String>) -> Result<String, String> {
    let mut value = value.to_string();
    for _ in 0..32 {
        let Some((pre, rest)) = value.split_once("${") else { return Ok(value) };
        let (key, tail) = rest.split_once('}').ok_or("unterminated Maven property substitution")?;
        let replacement = props.get(key).ok_or_else(|| format!("unresolved Maven property ${{{key}}}"))?;
        if pre.len() + replacement.len() + tail.len() > 4096 {
            return Err("Maven property expansion exceeds 4096 bytes".into());
        }
        value = format!("{pre}{replacement}{tail}");
    }
    Err("cyclic or over-deep Maven property expansion".into())
}

fn pom_edge(node: &xml::Node, model: &Model, managed: bool) -> Result<Edge, String> {
    let p = &model.properties;
    let group = resolved(required(node, "groupId")?, p)?;
    let name = resolved(required(node, "artifactId")?, p)?;
    let classifier = resolved(node.get("classifier").unwrap_or(""), p)?;
    let identity = (group.clone(), name.clone(), classifier.clone());
    let rule = model.managed.get(&identity);
    let pin = node
        .get("version")
        .or_else(|| rule.map(|x| x.0.as_str()))
        .ok_or_else(|| format!("missing managed Maven version for {group}:{name}"))?;
    let version = resolved(pin, p)?;
    let mut excluded = if managed { BTreeSet::new() } else { rule.map(|rule| rule.1.clone()).unwrap_or_default() };
    if let Some(list) = node.child("exclusions") {
        for entry in list.children("exclusion") {
            excluded.insert(exclusion(
                &resolved(required(entry, "groupId")?, p)?,
                &resolved(required(entry, "artifactId")?, p)?,
            )?);
        }
    }
    Ok(Edge { coord: Coordinate::new(&group, &name, &version, &classifier)?, exclusions: excluded })
}

pub(super) fn prepare(dep: &Dependency, cx: &Context<'_>) -> Result<Prepared, String> {
    if cx.target.contains("-android") {
        return Err("Maven JVM adapters are not supported on Android".into());
    }
    let allowed =
        ["repository", "classifier", "variant", "exclusions", "classes", "objects", "beans", "jdk", "checksums"];
    if let Some(key) = dep.options.keys().find(|name| !allowed.contains(&name.as_str())) {
        return Err(format!("unknown Maven dependency option {key:?}"));
    }
    let (group, name) = dep.package.split_once(':').ok_or("Maven package must be group:artifact")?;
    let root = Coordinate::new(group, name, &dep.version, option(dep, "classifier")?.unwrap_or(""))?;
    let repository = Repository::parse(option(dep, "repository")?.unwrap_or(CENTRAL), cx.project)?;
    let mut resolver = Resolve {
        cx,
        repository,
        cache: cx.project.join("target/carrot/foreign/v1/artifacts/maven"),
        artifacts: BTreeMap::new(),
        cached_paths: BTreeMap::new(),
        inputs: BTreeSet::new(),
        models: BTreeMap::new(),
        stack: BTreeSet::new(),
        reviewed: reviewed_checksums(options(dep, "checksums")?)?,
    };
    let jars = resolver.graph(root, option(dep, "variant")?, exclusions(options(dep, "exclusions")?)?)?;
    let out = bind::generate(
        dep,
        cx,
        &jars,
        options(dep, "classes")?,
        options(dep, "objects")?,
        options(dep, "beans")?,
        option(dep, "jdk")?,
    )?;
    resolver.inputs.extend(out.inputs);
    Ok(Prepared {
        source: out.source,
        artifacts: resolver.artifacts.into_values().collect(),
        origin: out.origin,
        inputs: resolver.inputs.into_iter().collect(),
        ..Prepared::default()
    })
}
