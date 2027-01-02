//! PyPI resolution and wheel staging. Nothing in a wheel is executed at prepare/check time.
mod binding;
mod spec;
mod wheel;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use carrot_lsp::json::Json;

use super::{Artifact, Context, Dependency, OptionValue, Prepared, atomic_write, cache_dir, digest, read_bounded};
use spec::{Constraint, Requirement, Target};
use wheel::Wheel;

const INDEX_LIMIT: usize = 16 * 1024 * 1024;
const MAX_PACKAGES: usize = 128;
const MAX_STEPS: usize = 2048;
const MAX_ARTIFACT_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Candidate {
    version: String,
    release: Vec<u32>,
    tag_rank: usize,
    source: String,
    hash: String,
}

struct Index {
    base: String,
    project: PathBuf,
    authority: String,
    local: bool,
}

impl Index {
    fn new(raw: &str, project: &Path) -> Result<Self, String> {
        let base = raw.trim_end_matches('/').to_owned();
        if base.starts_with("https://") {
            let authority = authority(&base)?.into();
            Ok(Self { base, authority, project: project.into(), local: false })
        } else {
            let base = base.strip_prefix("./").unwrap_or(&base).to_owned();
            wheel::safe_path(&base).map_err(|_| "pypi index must use HTTPS or a project-relative directory")?;
            Ok(Self { base, authority: String::new(), project: project.into(), local: true })
        }
    }

    fn entries(&self, name: &str, target: &Target, offline: bool) -> Result<Vec<Candidate>, String> {
        let path =
            if self.local { format!("file:{}/{name}/index.json", self.base) } else { format!("{}/{name}/", self.base) };
        let bytes = self.read(&path, INDEX_LIMIT, offline)?;
        let parsed = Json::parse(std::str::from_utf8(&bytes).map_err(|_| "PyPI index response is not UTF-8")?)?;
        if parsed.at(&["meta", "api-version"]).as_str().is_none_or(|v| !v.starts_with("1.")) {
            return Err("PyPI index does not advertise Simple JSON API version 1.x".into());
        }
        let Json::Arr(files) = parsed.get("files") else { return Err("PyPI index is missing its files array".into()) };
        let mut results = Vec::new();
        for row in files {
            if !matches!(row.get("yanked"), Json::Null | Json::Bool(false)) {
                continue;
            }
            let Some(filename) = row.get("filename").as_str() else { continue };
            if wheel::safe_path(filename).is_err()
                || !filename.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                continue;
            }
            let Some((release, tag_rank)) = target.wheel(name, filename) else { continue };
            if let Some(python) = row.get("requires-python").as_str() {
                let Ok(needs) = Constraint::parse_all(python) else { continue };
                if !needs.iter().all(|c| c.matches(&spec::version(&target.python).unwrap())) {
                    continue;
                }
            }
            let hash = row.at(&["hashes", "sha256"]).as_str().ok_or("PyPI wheel is missing a SHA-256 digest")?;
            let url = row.get("url").as_str().ok_or("PyPI wheel is missing its download URL")?;
            let source = if self.local {
                // Local test/private mirrors publish wheel files at paths relative to their mirror root.
                wheel::safe_path(url)?;
                format!("file:{}/{url}", self.base)
            } else if url.starts_with("https://") {
                url.to_owned()
            } else {
                wheel::safe_path(url)?;
                format!("{}/{name}/{url}", self.base)
            };
            self.allow(&source)?;
            if filename_of(&source)? != filename || !valid_hash(hash) {
                return Err("PyPI wheel download name or SHA-256 does not match index metadata".into());
            }
            results.push(Candidate {
                version: filename.split('-').nth(1).unwrap().to_owned(),
                release,
                tag_rank,
                source,
                hash: hash.into(),
            });
            if results.len() > 4096 {
                return Err(format!("too many supported wheel releases for {name}"));
            }
        }
        results.sort_by(|a, b| {
            spec::compare(&b.release, &a.release).then(a.tag_rank.cmp(&b.tag_rank)).then(a.source.cmp(&b.source))
        });
        results.dedup_by(|a, b| a.source == b.source && a.hash == b.hash);
        for pair in results.windows(2) {
            if pair[0].source == pair[1].source && pair[0].hash != pair[1].hash {
                return Err(format!("PyPI wheel URL for {name} has conflicting digests"));
            }
        }
        Ok(results)
    }

    fn allow(&self, source: &str) -> Result<(), String> {
        if self.local {
            let relative = source.strip_prefix("file:").ok_or("local PyPI mirror cannot fetch network sources")?;
            wheel::safe_path(relative)?;
            if !relative.starts_with(&format!("{}/", self.base)) {
                return Err("PyPI wheel is outside the configured project-relative mirror".into());
            }
        } else {
            let host = authority(source)?;
            if host != self.authority && !(self.authority == "pypi.org" && host == "files.pythonhosted.org") {
                return Err(format!("PyPI artifact host {host:?} is outside the configured registry"));
            }
        }
        Ok(())
    }

    fn read(&self, source: &str, limit: usize, offline: bool) -> Result<Vec<u8>, String> {
        self.allow(source)?;
        if let Some(relative) = source.strip_prefix("file:") {
            let mut path = self.project.clone();
            for component in Path::new(relative).components() {
                if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                    return Err(format!("{} is not a plain PyPI mirror directory", path.display()));
                }
                path.push(component);
            }
            return read_bounded(&path, limit);
        }
        if offline {
            return Err(format!("offline cache missing PyPI artifact {source}; fetch it first"));
        }
        let accept = if source.ends_with(".whl") {
            "Accept: application/octet-stream"
        } else {
            "Accept: application/vnd.pypi.simple.v1+json"
        };
        let mut failure = String::new();
        // A fresh process ensures partial data from a failed transfer never precedes a retry.
        for _attempt in 0..3 {
            let mut child = Command::new("curl")
                .args([
                    "--disable",
                    "--silent",
                    "--show-error",
                    "--fail",
                    "--proto",
                    "=https",
                    "--connect-timeout",
                    "10",
                    "--max-time",
                    "25",
                    "--max-filesize",
                    &limit.to_string(),
                    "--header",
                    accept,
                    "--",
                    source,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("start HTTPS curl for PyPI: {e}"))?;
            let mut data = Vec::new();
            let result = child.stdout.take().unwrap().take(limit as u64 + 1).read_to_end(&mut data);
            if result.is_err() || data.len() > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("PyPI fetch failed or exceeded its byte limit: {source}"));
            }
            let status = child.wait().map_err(|e| format!("wait for PyPI transfer: {e}"))?;
            if status.success() {
                return Ok(data);
            }
            failure = format!("HTTPS GET failed for {source}: curl {status}");
            if !matches!(status.code(), Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56 | 92)) {
                break;
            }
        }
        Err(failure)
    }
}

fn filename_of(source: &str) -> Result<&str, String> {
    let name = source.rsplit('/').next().ok_or("invalid PyPI wheel URL")?;
    if !name.ends_with(".whl") || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
        return Err("PyPI wheel URL must end in a safe wheel filename".into());
    }
    Ok(name)
}

fn authority(source: &str) -> Result<&str, String> {
    let source = source.strip_prefix("https://").ok_or("PyPI registry sources must use HTTPS")?;
    let (host, rest) = source.split_once('/').ok_or("PyPI HTTPS endpoint must include a path")?;
    if host.is_empty()
        || host.len() > 253
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || rest.len() > 3000
        || !rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/'))
        || rest.split('/').any(|p| p == "." || p == "..")
    {
        return Err("invalid or untrusted PyPI HTTPS endpoint".into());
    }
    Ok(host)
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9'|b'a'..=b'f'))
}

struct Solver {
    target: Target,
    index: Index,
    cache: PathBuf,
    offline: bool,
    pins: BTreeMap<String, Candidate>,
    restrict: bool,
    listings: BTreeMap<String, Vec<Candidate>>,
    metadata: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    exclusions: BTreeSet<String>,
    steps: usize,
    transferred: usize,
    last_error: String,
}

#[derive(Clone, Default)]
struct State {
    selected: BTreeMap<String, Candidate>,
    needs: BTreeMap<String, (Vec<Constraint>, BTreeSet<String>)>,
    edges: BTreeMap<String, BTreeSet<String>>,
    expanded: BTreeMap<String, BTreeSet<String>>,
}

impl State {
    fn require(&mut self, req: Requirement) -> Result<(), String> {
        let (needs, extras) = self.needs.entry(req.name).or_default();
        for c in req.needs {
            if !needs.contains(&c) {
                needs.push(c);
            }
        }
        extras.extend(req.extras);
        if self.needs.len() > MAX_PACKAGES {
            return Err("Python graph exceeds 128 packages per declaration".into());
        }
        Ok(())
    }
}

impl Solver {
    fn load(&mut self, name: &str, c: &Candidate) -> Result<Wheel, String> {
        self.index.allow(&c.source)?;
        let dest = self.cache.join(&c.hash);
        let bytes = match read_bounded(&dest, wheel::MAX_ARCHIVE) {
            Ok(bytes) => bytes,
            Err(e) if fs::symlink_metadata(&dest).is_ok() => return Err(e),
            Err(_) => {
                let bytes = self.index.read(&c.source, wheel::MAX_ARCHIVE, self.offline)?;
                self.transferred = self.transferred.saturating_add(bytes.len());
                if self.transferred > MAX_ARTIFACT_BYTES {
                    return Err("Python resolver exceeded its per-declaration artifact budget".into());
                }
                if digest(&bytes) != c.hash {
                    return Err(format!("{name} wheel SHA-256 mismatch before staging"));
                }
                atomic_write(&dest, &bytes)?;
                bytes
            }
        };
        if digest(&bytes) != c.hash {
            return Err(format!("cached {name} wheel SHA-256 mismatch; remove the corrupt artifact and fetch again"));
        }
        let wheel = Wheel::from_bytes(&bytes).map_err(|e| format!("{name} {}: {e}", c.version))?;
        let advertised = wheel::single(&wheel.metadata, "name").and_then(spec::normalize)?;
        let version = spec::version(wheel::single(&wheel.metadata, "version")?)?;
        if advertised != name || !spec::compare(&version, &c.release).is_eq() {
            return Err(format!("PyPI wheel metadata does not match {name} {}", c.version));
        }
        Ok(wheel)
    }

    fn dependencies(
        &mut self,
        name: &str,
        c: &Candidate,
        extras: &BTreeSet<String>,
    ) -> Result<Vec<Requirement>, String> {
        let key = format!("{name}:{}", c.hash);
        if !self.metadata.contains_key(&key) {
            let wheel = self.load(name, c)?;
            self.metadata.insert(key.clone(), wheel.metadata);
        }
        let metadata = &self.metadata[&key];
        if let Some(requires_python) = metadata.get("requires-python") {
            let [value] = requires_python.as_slice() else { return Err("duplicate Requires-Python metadata".into()) };
            let current = spec::version(&self.target.python)?;
            if !Constraint::parse_all(value)?.iter().all(|c| c.matches(&current)) {
                return Err(format!("{name} {} requires Python {value}", c.version));
            }
        }
        let provided = metadata
            .get("provides-extra")
            .into_iter()
            .flatten()
            .map(|s| spec::normalize(s))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if let Some(extra) = extras.difference(&provided).next() {
            return Err(format!("{name} {} does not provide extra {extra:?}", c.version));
        }
        metadata
            .get("requires-dist")
            .into_iter()
            .flatten()
            .map(|r| spec::requirement(r, &self.target, extras))
            .filter_map(Result::transpose)
            .collect()
    }

    fn choices(&mut self, name: &str, needs: &[Constraint]) -> Result<Vec<Candidate>, String> {
        if self.restrict {
            return Ok(self
                .pins
                .get(name)
                .filter(|c| needs.iter().all(|req| req.matches(&c.release)))
                .cloned()
                .into_iter()
                .collect());
        }
        if !self.listings.contains_key(name) {
            let entries = self.index.entries(name, &self.target, self.offline)?;
            self.listings.insert(name.to_owned(), entries);
        }
        Ok(self.listings[name].iter().filter(|c| needs.iter().all(|req| req.matches(&c.release))).cloned().collect())
    }

    fn solve(&mut self, mut state: State) -> Result<Option<State>, String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err("Python resolution exhausted its bounded search; pin compatible versions".into());
        }
        loop {
            let mut expand = None;
            for (name, c) in &state.selected {
                let (needs, extras) = &state.needs[name];
                if !needs.iter().all(|req| req.matches(&c.release)) {
                    self.last_error = format!("{name} {} conflicts with another version requirement", c.version);
                    return Ok(None);
                }
                if state.expanded.get(name) != Some(extras) {
                    expand = Some((name.clone(), c.clone(), extras.clone()));
                    break;
                }
            }
            let Some((name, c, extras)) = expand else { break };
            let mut deps = match self.dependencies(&name, &c, &extras) {
                Ok(ds) => ds,
                Err(e) if e.contains(" does not provide extra ") || e.contains(" requires Python ") => {
                    self.last_error = e;
                    return Ok(None);
                }
                Err(e) => return Err(e),
            };
            deps.retain(|d| !self.exclusions.contains(&d.name));
            let edges = state.edges.entry(name.clone()).or_default();
            edges.extend(deps.iter().map(|r| r.name.clone()));
            state.expanded.insert(name, extras);
            for dep in deps {
                state.require(dep)?;
            }
        }
        let Some((name, (needs, _))) = state.needs.iter().find(|(name, _)| !state.selected.contains_key(*name)) else {
            return Ok(Some(state));
        };
        let choices = self.choices(name, needs)?;
        if choices.is_empty() {
            self.last_error = format!(
                "no compatible pinned wheel for {name}; check version, Python, wheel_tags, and index (source builds are not run)"
            );
        }
        for c in choices {
            let mut next = state.clone();
            next.selected.insert(name.to_string(), c);
            if let Some(solved) = self.solve(next)? {
                return Ok(Some(solved));
            }
        }
        Ok(None)
    }
}

/// The staging directory comes from a canonicalized project path. On Windows,
/// keep its verbatim prefix for actual filesystem access, not diagnostics:
/// the isolated wheel layout can exceed MAX_PATH before any filename.
fn runtime_path(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("Python runtime path is not representable as UTF-8: {}", path.display()))
}

pub(super) fn prepare(dep: &Dependency, cx: &Context<'_>) -> Result<Prepared, String> {
    for (key, value) in &dep.options {
        if !matches!(
            (key.as_str(), value),
            ("python" | "module" | "index" | "interpreter" | "stubs", OptionValue::Text(_))
                | ("extras" | "wheel_tags" | "exclusions", OptionValue::List(_))
        ) {
            return Err(format!("unknown or mistyped PyPI option {key:?}"));
        }
    }
    let python = dep.text("python").ok_or("pin an exact CPython release with python = \"3.12.16\"")?;
    let target = Target::new(cx.target, python, dep.list("wheel_tags"))?;
    let index = Index::new(dep.text("index").unwrap_or("https://pypi.org/simple"), cx.project)?;
    let name = spec::normalize(&dep.package)?;
    let stub = dep.text("stubs").map(|v| spec::requirement(v, &target, &BTreeSet::new())).transpose()?.flatten();
    if let Some(raw) = dep.text("stubs")
        && (raw.contains(';')
            || stub.as_ref().is_none_or(|r| r.name == name || r.needs.is_empty() || !r.extras.is_empty()))
    {
        return Err(
            "stubs must name a distinct PEP 561 distribution and version requirement, without extras or markers".into(),
        );
    }
    let exclusions = dep.list("exclusions").iter().map(|s| spec::normalize(s)).collect::<Result<BTreeSet<_>, _>>()?;
    if exclusions.contains(&name) || stub.as_ref().is_some_and(|s| exclusions.contains(&s.name)) {
        return Err("cannot exclude the declared Python distribution or its stubs".into());
    }
    let module = dep.text("module").map(str::to_owned).unwrap_or_else(|| name.replace('-', "_"));
    binding::check_module(&module)?;
    let interpreter = dep.text("interpreter").unwrap_or("");
    if !interpreter.is_empty() && !Path::new(interpreter).is_absolute() {
        return Err("interpreter must be an absolute CPython path; otherwise set CARROT_PYTHON at runtime".into());
    }

    let mut pins = BTreeMap::new();
    for a in cx.previous {
        let file = filename_of(&a.source)?;
        let (release, tag_rank) =
            target.wheel(&a.package, file).ok_or("pinned PyPI wheel tags are no longer compatible")?;
        if !spec::compare(&release, &spec::version(&a.version)?).is_eq() || !valid_hash(&a.sha256) {
            return Err("invalid lockfile PyPI version or digest".into());
        }
        pins.insert(
            a.package.clone(),
            Candidate {
                version: a.version.clone(),
                release,
                tag_rank,
                source: a.source.clone(),
                hash: a.sha256.clone(),
            },
        );
    }
    let mut solver = Solver {
        target,
        index,
        cache: cache_dir(cx.project, Path::new("target/carrot/foreign/v1/artifacts/pypi"))?,
        offline: cx.offline,
        restrict: cx.locked || !pins.is_empty(),
        pins,
        listings: BTreeMap::new(),
        metadata: BTreeMap::new(),
        exclusions,
        steps: 0,
        transferred: 0,
        last_error: String::new(),
    };
    let mut state = State::default();
    state.require(Requirement {
        name: name.clone(),
        needs: Constraint::parse_all(&dep.version)?,
        extras: dep.list("extras").iter().map(|e| spec::normalize(e)).collect::<Result<_, _>>()?,
    })?;
    if let Some(stub) = stub.as_ref() {
        state.require(stub.clone())?;
    }
    let state = solver.solve(state)?.ok_or_else(|| solver.last_error.clone())?;
    if solver.restrict && solver.pins.len() != state.selected.len() {
        return Err("pinned PyPI graph contains an unrelated artifact or changed requirements".into());
    }
    let artifacts = state
        .selected
        .iter()
        .map(|(id, c)| Artifact {
            package: id.clone(),
            version: c.version.clone(),
            source: c.source.clone(),
            sha256: c.hash.clone(),
            dependencies: state.edges.get(id).into_iter().flatten().cloned().collect(),
            nuget: None,
        })
        .collect::<Vec<_>>();
    let graph_hash =
        digest(artifacts.iter().flat_map(|a| a.sha256.as_bytes().iter().copied()).collect::<Vec<_>>().as_slice());
    let site = cache_dir(cx.cache, &Path::new("wheels").join(&graph_hash).join("site"))?;
    let bundle = super::bundle::enabled() && cx.build;
    let mut payload = BTreeMap::new();
    let mut written = BTreeMap::<String, String>::new();
    let mut sampled = BTreeMap::new();
    let mut sample_bytes = 0usize;
    let mut total_bytes = 0usize;
    for (id, c) in &state.selected {
        let wheel = solver.load(id, c)?;
        let files = wheel.import_files()?;
        for (f, data) in files {
            total_bytes = total_bytes.saturating_add(data.len());
            if total_bytes > MAX_ARTIFACT_BYTES {
                return Err("Python wheel graph expands beyond the permitted staging budget".into());
            }
            if bundle {
                payload.insert(format!("site/{f}"), digest(data));
            }
            let lower = f.to_lowercase();
            if let Some(other) = written.insert(lower, id.clone()) {
                return Err(format!("wheel file collision at {f} from {other} and {id}"));
            }
            let relative = Path::new(f);
            let dir = cache_dir(&site, relative.parent().unwrap())?;
            atomic_write(&dir.join(relative.file_name().unwrap()), data)?;
            if (id == &name || stub.as_ref().is_some_and(|s| id == &s.name)) && binding::sample_path(&module, f) {
                sample_bytes = sample_bytes.saturating_add(data.len());
                if data.len() > 2 * 1024 * 1024 || sample_bytes > 16 * 1024 * 1024 {
                    return Err(format!("Python binding declaration exceeds 2 MiB: {f}"));
                }
                sampled.insert(f.to_owned(), data.to_vec());
            }
        }
    }
    // Only the staged paths are permitted to contain modules; reject stale/extra cache content.
    let mut dirs = vec![site.clone()];
    let mut scanned = 0usize;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("scan isolated wheel files: {e}"))? {
            let entry = entry.map_err(|e| format!("scan isolated wheel entry: {e}"))?;
            scanned += 1;
            if scanned > written.len().saturating_mul(16).saturating_add(1000) {
                return Err("isolated wheel tree contains unexpected cache entries".into());
            }
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| format!("stat wheel entry: {e}"))?;
            if kind.is_dir() {
                dirs.push(path);
            } else {
                let rel = path
                    .strip_prefix(&site)
                    .unwrap()
                    .components()
                    .map(|p| p.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
                    .to_lowercase();
                if !kind.is_file() || !written.contains_key(&rel) {
                    return Err(format!("unexpected file in isolated wheel import root: {}", path.display()));
                }
            }
        }
    }

    let adapter = site.parent().unwrap().join("adapter.py");
    let generated = binding::generate(
        &module,
        &sampled,
        &site,
        &adapter,
        interpreter,
        python,
        bundle.then_some((&dep.alias, &graph_hash)),
    )?;
    atomic_write(&adapter, generated.adapter.as_bytes())?;
    if let Some(id) = &generated.bundle {
        payload.insert("adapter.py".into(), digest(generated.adapter.as_bytes()));
        super::bundle::stage(id, site.parent().unwrap(), &payload)?;
    }
    let site_index = Json::obj().with("site", runtime_path(&site)?).with("python", python).with("module", module);
    atomic_write(&cx.cache.join("python-site.json"), site_index.to_text().as_bytes())?;
    let inputs = std::iter::once(adapter).chain(artifacts.iter().map(|a| solver.cache.join(&a.sha256))).collect();
    Ok(Prepared {
        source: generated.source,
        artifacts,
        origin: generated.origin,
        origins: generated.origins,
        inputs,
        ..Prepared::default()
    })
}
