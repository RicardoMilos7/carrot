//! Deterministic sparse-index graph resolution. Cargo does not run here.
//!
//! Use the highest compatible candidate, preferring intact previously locked
//! releases. Resolve one version per Cargo compatibility line, but allow
//! incompatible lines to coexist under their full crate name and version.

use super::index::{Dependency, Release};
use carrot_query::semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

const MAX_NODES: usize = 256;
const MAX_ATTEMPTS: usize = 8192;
const MAX_WORK: usize = 65536;

#[derive(Debug, Clone)]
pub(super) struct Root {
    pub name: String,
    pub requirement: VersionReq,
    pub features: BTreeSet<String>,
    pub default_features: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Slot {
    name: String,
    major: u64,
    minor: u64,
    patch: u64,
}

impl Slot {
    fn new(release: &Release) -> Self {
        let version = &release.version;
        Self {
            name: release.name.to_ascii_lowercase(),
            major: version.major,
            minor: if version.major == 0 { version.minor } else { 0 },
            patch: if version.major == 0 && version.minor == 0 { version.patch } else { 0 },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FeatureRequest {
    names: BTreeSet<String>,
    defaults: bool,
    /// Reached through an activated, non-weak-only dependency path. Cargo also
    /// resolves dormant weak optional dependencies solely for its portable lock.
    active: bool,
}

#[derive(Clone)]
struct Need {
    parent: Option<(Slot, usize)>,
    name: String,
    requirement: VersionReq,
    features: FeatureRequest,
}

#[derive(Clone)]
struct Node {
    release: Rc<Release>,
    request: FeatureRequest,
    enabled: BTreeSet<String>,
    sent: BTreeMap<usize, FeatureRequest>,
    edges: BTreeMap<usize, Slot>,
}

#[derive(Clone, Default)]
struct State {
    nodes: BTreeMap<Slot, Node>,
    links: BTreeMap<String, Slot>,
    root: Option<Slot>,
}

pub(super) struct Selected {
    pub release: Rc<Release>,
    pub features: BTreeSet<String>,
    pub active: bool,
    /// Stable `crate@exact-version` identities; duplicate target edges collapse.
    pub dependencies: Vec<String>,
}

pub(super) struct Plan {
    pub root: Rc<Release>,
    pub nodes: Vec<Selected>,
}

impl Plan {
    pub fn identity(release: &Release) -> String {
        format!("{}@{}", release.name, release.version)
    }
}

/// A previous version is preferred only when its registry checksum still
/// equals the lock. A changed checksum is never treated as another candidate.
pub(super) fn resolve(
    root: Root,
    rust_version: Version,
    locked: BTreeMap<(String, String), String>,
    fetch: impl FnMut(&str) -> Result<Vec<Release>, String>,
) -> Result<Plan, String> {
    let queue = VecDeque::from([Need {
        parent: None,
        name: root.name,
        requirement: root.requirement,
        features: FeatureRequest { names: root.features, defaults: root.default_features, active: true },
    }]);
    let mut solver = Search { rust_version, locked, fetch, index: BTreeMap::new(), attempts: 0, work: 0 };
    let state = solver.search(State::default(), queue)?;
    let root = state.nodes[&state.root.expect("resolved registry graph has its root")].release.clone();
    let nodes = state
        .nodes
        .values()
        .map(|node| Selected {
            release: node.release.clone(),
            features: node.enabled.clone(),
            active: node.request.active,
            dependencies: node
                .edges
                .values()
                .map(|other| Plan::identity(&state.nodes[other].release))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        })
        .collect();
    Ok(Plan { root, nodes })
}

struct Search<F> {
    rust_version: Version,
    locked: BTreeMap<(String, String), String>,
    fetch: F,
    index: BTreeMap<String, Vec<Rc<Release>>>,
    attempts: usize,
    work: usize,
}

impl<F: FnMut(&str) -> Result<Vec<Release>, String>> Search<F> {
    fn search(&mut self, mut state: State, mut queue: VecDeque<Need>) -> Result<State, String> {
        while let Some(need) = queue.pop_front() {
            self.work += 1;
            if self.work > MAX_WORK {
                return Err("Rust registry feature resolution exceeded its work limit".into());
            }
            if let Some(slot) = need.parent.as_ref().and_then(|(owner, i)| state.nodes[owner].edges.get(i)).cloned() {
                this_edge(&mut state, &mut queue, &need, slot.clone(), None)?;
                continue;
            }

            let lower = need.name.to_ascii_lowercase();
            if !self.index.contains_key(&lower) {
                let releases = (self.fetch)(&lower)?.into_iter().map(Rc::new).collect();
                self.index.insert(lower.clone(), releases);
            }
            let mut candidates = Vec::new();
            for release in &self.index[&lower] {
                if !need.requirement.matches(&release.version)
                    || release.rust_version.as_ref().is_some_and(|minimum| minimum > &self.rust_version)
                {
                    continue;
                }
                let identity = (lower.clone(), release.version.to_string());
                let pinned = self.locked.get(&identity);
                if pinned.is_some_and(|digest| digest != &release.checksum) {
                    return Err(format!(
                        "sparse index checksum changed for locked crate `{}`",
                        Plan::identity(release)
                    ));
                }
                if release.yanked && pinned.is_none() {
                    continue;
                }
                let slot = Slot::new(release);
                match state.nodes.get(&slot) {
                    Some(existing) if existing.release.version != release.version => continue,
                    Some(_) => candidates.push((0, slot, release.clone())),
                    None => candidates.push((if pinned.is_some() { 1 } else { 2 }, slot, release.clone())),
                }
            }
            candidates.sort_by(|(priority, _, release), (other, _, next)| {
                priority.cmp(other).then_with(|| next.version.cmp(&release.version))
            });
            if candidates.is_empty() {
                return Err(format!(
                    "no compatible sparse-index release for Rust crate `{}` with its requested version and features",
                    need.name
                ));
            }
            if candidates.len() == 1 {
                let (_, slot, release) = candidates.pop().unwrap();
                this_edge(&mut state, &mut queue, &need, slot, Some(release))?;
                continue;
            }

            let mut reason = None;
            for (_, slot, release) in candidates {
                self.attempts += 1;
                if self.attempts > MAX_ATTEMPTS {
                    return Err("Rust registry resolution exceeded its backtracking limit".into());
                }
                let mut next = state.clone();
                let mut remaining = queue.clone();
                match this_edge(&mut next, &mut remaining, &need, slot, Some(release))
                    .and_then(|()| self.search(next, remaining))
                {
                    Ok(solved) => return Ok(solved),
                    Err(error) => reason = Some(error),
                }
            }
            return Err(reason.expect("a registry candidate failed"));
        }
        Ok(state)
    }
}

fn this_edge(
    state: &mut State,
    queue: &mut VecDeque<Need>,
    need: &Need,
    slot: Slot,
    selected: Option<Rc<Release>>,
) -> Result<(), String> {
    if !state.nodes.contains_key(&slot) {
        let release = selected.expect("new Rust graph edge has its release");
        if state.nodes.len() >= MAX_NODES {
            return Err("Rust registry graph exceeds its 256-crate limit".into());
        }
        if let Some(link) = &release.links
            && let Some(previous) = state.links.insert(link.clone(), slot.clone())
            && previous != slot
        {
            return Err(format!("two crates in the graph link the native library `{link}`"));
        }
        state.nodes.insert(
            slot.clone(),
            Node {
                release,
                request: FeatureRequest::default(),
                enabled: BTreeSet::new(),
                sent: BTreeMap::new(),
                edges: BTreeMap::new(),
            },
        );
    }
    if let Some((parent, index)) = &need.parent {
        state.nodes.get_mut(parent).expect("parent was resolved").edges.insert(*index, slot.clone());
    } else {
        state.root = Some(slot.clone());
    }
    let node = state.nodes.get_mut(&slot).expect("resolved crate is present");
    node.request.names.extend(need.features.names.iter().cloned());
    node.request.defaults |= need.features.defaults;
    node.request.active |= need.features.active;
    let (enabled, dependencies) = features(&node.release, &node.request)?;
    node.enabled = enabled;
    for (index, request) in dependencies {
        if node.sent.get(&index) == Some(&request) {
            continue;
        }
        node.sent.insert(index, request.clone());
        let dep = &node.release.deps[index];
        queue.push_back(Need {
            parent: Some((slot.clone(), index)),
            name: dep.name.clone(),
            requirement: dep.requirement.clone(),
            features: request,
        });
    }
    Ok(())
}

#[derive(Default)]
struct Forward {
    enabled: BTreeSet<String>,
    selected_optional: BTreeSet<String>,
    strong: BTreeMap<String, BTreeSet<String>>,
    weak: BTreeMap<String, BTreeSet<String>>,
}

impl Forward {
    fn activate(&mut self, release: &Release, start: &str) -> Result<(), String> {
        let disabled_implicit =
            |name: &str| release.features.values().flatten().any(|s| s.strip_prefix("dep:") == Some(name));
        let mut todo = vec![start.to_string()];
        while let Some(feature) = todo.pop() {
            if let Some(alias) = feature.strip_prefix("dep:") {
                if !release.deps.iter().any(|d| d.alias == alias && d.optional) {
                    return Err(format!(
                        "{} feature names missing optional dependency `{alias}`",
                        Plan::identity(release)
                    ));
                }
                self.selected_optional.insert(alias.to_string());
            } else if let Some((alias, remote)) = feature.split_once('/') {
                let weak = alias.ends_with('?');
                let alias = alias.trim_end_matches('?');
                let Some(dep) = release.deps.iter().find(|d| d.alias == alias) else {
                    return Err(format!("{} feature names missing dependency `{alias}`", Plan::identity(release)));
                };
                if remote.is_empty() {
                    return Err(format!("{} feature forwards an empty feature", Plan::identity(release)));
                }
                if weak {
                    self.weak.entry(alias.to_string()).or_default().insert(remote.to_string());
                } else {
                    if dep.optional {
                        self.selected_optional.insert(alias.to_string());
                        if !disabled_implicit(alias) {
                            todo.push(alias.to_string());
                        }
                    }
                    self.strong.entry(alias.to_string()).or_default().insert(remote.to_string());
                }
            } else if self.enabled.insert(feature.clone()) {
                if let Some(children) = release.features.get(&feature) {
                    todo.extend(children.iter().cloned());
                } else if !disabled_implicit(&feature) && release.deps.iter().any(|d| d.optional && d.alias == feature)
                {
                    self.selected_optional.insert(feature);
                } else {
                    return Err(format!("crate `{}` has no feature `{feature}`", Plan::identity(release)));
                }
            }
        }
        Ok(())
    }

    fn for_dep(&self, dependency: &Dependency, parent_active: bool) -> Option<FeatureRequest> {
        let activated = !dependency.optional || self.selected_optional.contains(&dependency.alias);
        // Cargo's lock resolution includes a weak-forwarded optional dependency (foo?/bar)
        // even though its host compilation neither activates nor executes that dependency.
        // Vendor its checksummed closure, while leaving feature activation to the original Cargo manifest.
        if !activated && !self.weak.contains_key(&dependency.alias) {
            return None;
        }
        let mut names = dependency.features.clone();
        names.extend(self.strong.get(&dependency.alias).into_iter().flatten().cloned());
        names.extend(self.weak.get(&dependency.alias).into_iter().flatten().cloned());
        Some(FeatureRequest { names, defaults: dependency.default_features, active: parent_active && activated })
    }
}

type ActiveFeatures = (BTreeSet<String>, Vec<(usize, FeatureRequest)>);

fn features(release: &Release, request: &FeatureRequest) -> Result<ActiveFeatures, String> {
    let mut forward = Forward::default();
    if request.defaults && release.features.contains_key("default") {
        forward.activate(release, "default")?;
    }
    for name in &request.names {
        forward.activate(release, name)?;
    }
    let mut active = Vec::new();
    for (index, dep) in release.deps.iter().enumerate() {
        if let Some(request) = forward.for_dep(dep, request.active) {
            if dep.external_registry {
                return Err(format!(
                    "Rust crate `{}` uses another registry for `{}`; mixed-registry graphs are not supported",
                    Plan::identity(release),
                    dep.name
                ));
            }
            active.push((index, request));
        }
    }
    Ok((forward.enabled, active))
}

#[cfg(test)]
mod tests {
    use super::super::index;
    use super::*;

    fn dep(name: &str, req: &str, optional: bool) -> Dependency {
        Dependency {
            alias: name.to_string(),
            name: name.to_string(),
            requirement: index::requirement(req).unwrap(),
            features: BTreeSet::new(),
            optional,
            default_features: true,
            external_registry: false,
        }
    }

    fn release(name: &str, version: &str) -> Release {
        Release {
            name: name.to_string(),
            version: Version::parse(version).unwrap(),
            checksum: "1".repeat(64),
            yanked: false,
            rust_version: None,
            features: BTreeMap::new(),
            deps: Vec::new(),
            links: None,
        }
    }

    fn plan(graph: BTreeMap<String, Vec<Release>>, enabled: &[&str]) -> Result<Plan, String> {
        resolve(
            Root {
                name: "root".to_string(),
                requirement: index::requirement("1").unwrap(),
                features: enabled.iter().map(|s| s.to_string()).collect(),
                default_features: true,
            },
            Version::new(1, 100, 0),
            BTreeMap::new(),
            |name| graph.get(name).cloned().ok_or_else(|| format!("unresolved `{name}`")),
        )
    }

    #[test]
    fn backtracks_and_keeps_distinct_compatibility_lines() {
        let mut root = release("root", "1.0.0");
        root.deps.extend([dep("a", "1", false), dep("dep", "1", false), dep("dep", "2", false)]);
        let mut a = release("a", "1.0.0");
        a.deps.push(dep("dep", "=1.2.0", false));
        let mut newer = release("a", "1.1.0");
        newer.deps.push(dep("dep", "=1.1.0", false));
        let graph = BTreeMap::from([
            ("root".to_string(), vec![root]),
            ("a".to_string(), vec![newer, a]),
            ("dep".to_string(), vec![release("dep", "1.2.0"), release("dep", "2.0.0")]),
        ]);
        let resolved = plan(graph, &[]).unwrap();
        let list: Vec<_> = resolved.nodes.iter().map(|x| Plan::identity(&x.release)).collect();
        assert_eq!(list, ["a@1.0.0", "dep@1.2.0", "dep@2.0.0", "root@1.0.0"]);
        assert_eq!(resolved.nodes[0].dependencies, ["dep@1.2.0"]);
    }

    #[test]
    fn optional_and_weak_features_are_not_always_activated() {
        let mut root = release("root", "1.0.0");
        root.deps.push(dep("maybe", "1", true));
        root.features.insert("weak".into(), vec!["maybe?/remote".into()]);
        root.features.insert("enable".into(), vec!["dep:maybe".into()]);
        let mut maybe = release("maybe", "1.0.0");
        maybe.features.insert("remote".into(), Vec::new());
        let graph = BTreeMap::from([("root".into(), vec![root]), ("maybe".into(), vec![maybe])]);
        assert_eq!(plan(graph.clone(), &[]).unwrap().nodes.len(), 1);
        let weak = plan(graph.clone(), &["weak"]).unwrap();
        assert_eq!(weak.nodes.len(), 2);
        assert!(weak.nodes[0].features.contains("remote"));
        assert!(!weak.nodes[0].active);
        let all = plan(graph, &["weak", "enable"]).unwrap();
        assert!(all.nodes[0].features.contains("remote"));
        assert!(all.nodes[0].active);
    }
}
