//! `carrot tree`: print the resolved dependency graph as a tree or Graphviz DOT (`spec/packages.md`, PKG45).

use carrot_query::lockfile;
use carrot_query::package::{self, DepSource, Manifest, source_path_text};
use carrot_query::workspace;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};

/// How `carrot tree` renders the resolved graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputFormat {
    /// The terminal tree, with repeated subtrees written as `(*)`.
    #[default]
    Text,
    /// Deterministic Graphviz DOT.
    Dot,
}

/// Which dependency edges to display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum EdgeKind {
    #[default]
    Normal,
    Dev,
    All,
}

/// Options for [`render_tree`].
#[derive(Clone, Debug, Default)]
pub struct TreeOptions {
    pub depth: Option<usize>,
    pub duplicates: bool,
    pub invert: Option<String>,
    pub edges: EdgeKind,
    pub format: OutputFormat,
}

/// One package in the resolved dependency graph. `id` is the stable DOT node ID: the package name,
/// its version when it has one, and its stable source description distinguish duplicate names,
/// versions, and sources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageNode {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    /// Stable source description, used in DOT IDs and labels (`path .`, `path ../util`,
    /// `git <url>#<commit>`, `official`).
    pub source: String,
    /// Source text shown in the terminal tree's root line (the canonical path for a path package).
    pub display_source: Option<String>,
}

/// One directed dependency edge, preserving whether it is a normal or development dependency.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PackageEdge {
    pub from: String,
    pub to: String,
    pub kind: EdgeKind,
}

/// The resolved graph used by both renderers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DependencyGraph {
    pub root: Option<String>,
    pub nodes: BTreeMap<String, PackageNode>,
    pub edges: Vec<PackageEdge>,
}

/// Renders the dependency graph of the package in `dir` in the selected format.
pub fn render_tree(dir: &Path, options: &TreeOptions) -> Result<String, String> {
    let graph = collect_dependency_graph(dir, options)?;
    match options.format {
        OutputFormat::Dot => {
            if options.duplicates {
                return Err("`--duplicates` cannot be combined with `--format dot`".to_string());
            }
            let view = dot_view(&graph, options)?;
            Ok(render_dot_graph(&view))
        }
        OutputFormat::Text => render_text(&graph, options),
    }
}

/// Renders the package in `dir` as Graphviz DOT.
pub fn render_dot(dir: &Path, options: &TreeOptions) -> Result<String, String> {
    let mut options = options.clone();
    options.format = OutputFormat::Dot;
    render_tree(dir, &options)
}

/// Collects the resolved dependency graph of the package in `dir`.
pub fn collect_dependency_graph(dir: &Path, options: &TreeOptions) -> Result<DependencyGraph, String> {
    let dir = dir.canonicalize().map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
    let lock_dir = workspace::lock_dir(&dir)?;
    let lock = lockfile::read(&lock_dir)?;
    let mut collector = Collector {
        lock: lock.as_ref(),
        edges: options.edges,
        root: &dir,
        graph: DependencyGraph::default(),
        visiting: Vec::new(),
    };
    let root_display = format!("path {}", source_path_text(&dir));
    let root = collector.collect(&dir, true, "path .".to_string(), Some(root_display))?;
    collector.graph.root = Some(root);
    collector.graph.edges.sort();
    collector.graph.edges.dedup();
    Ok(collector.graph)
}

/// Renders a [`DependencyGraph`] as deterministic Graphviz DOT. Nodes are sorted by their stable
/// ID and edges by `(from, to, kind)`; every DOT string is quoted and escaped.
pub fn render_dot_graph(graph: &DependencyGraph) -> String {
    let mut out = String::from("digraph dependencies {\n");
    for node in graph.nodes.values() {
        let version = node.version.as_ref().map(|v| format!(" v{v}")).unwrap_or_default();
        let label = format!("{}{version}\n{}", node.name, node.source);
        out.push_str(&format!("  {} [label={}];\n", dot_quote(&node.id), dot_quote(&label)));
    }
    let mut edges = graph.edges.clone();
    edges.sort();
    edges.dedup();
    for edge in &edges {
        let attrs = match edge.kind {
            EdgeKind::Dev => "[label=\"dev\", style=dashed]",
            EdgeKind::Normal | EdgeKind::All => "[label=\"normal\"]",
        };
        out.push_str(&format!("  {} -> {} {attrs};\n", dot_quote(&edge.from), dot_quote(&edge.to)));
    }
    out.push_str("}\n");
    out
}

struct Collector<'a> {
    lock: Option<&'a lockfile::Lockfile>,
    edges: EdgeKind,
    root: &'a Path,
    graph: DependencyGraph,
    visiting: Vec<PathBuf>,
}

impl Collector<'_> {
    fn collect(
        &mut self,
        dir: &Path,
        is_root: bool,
        source: String,
        display_source: Option<String>,
    ) -> Result<String, String> {
        let manifest_path = dir.join("carrot.toml");
        let manifest: Manifest = package::parse_manifest(&manifest_path)?;
        let name = manifest.name.clone();
        let version = manifest.version.clone();
        let id = package_id(&name, version.as_deref(), &source);
        if self.graph.nodes.contains_key(&id) {
            return Ok(id);
        }
        if self.visiting.iter().any(|p| p == dir) {
            return Ok(id);
        }
        self.visiting.push(dir.to_path_buf());

        let mut raw_deps: Vec<(package::Dependency, EdgeKind)> = Vec::new();
        if self.edges == EdgeKind::Normal || self.edges == EdgeKind::All {
            for dep in &manifest.deps {
                raw_deps.push((dep.clone(), EdgeKind::Normal));
            }
        }
        if is_root && (self.edges == EdgeKind::Dev || self.edges == EdgeKind::All) {
            for dep in &manifest.dev_deps {
                raw_deps.push((dep.clone(), EdgeKind::Dev));
            }
        }
        if self.edges == EdgeKind::Normal || self.edges == EdgeKind::All {
            for off in package::implicit_official_deps(dir, &manifest) {
                raw_deps.push((
                    package::Dependency {
                        name: off,
                        source: DepSource::Official,
                        version: None,
                        optional: false,
                        default_features: true,
                        features: Vec::new(),
                        target: None,
                    },
                    EdgeKind::Normal,
                ));
            }
        }

        for (dep, kind) in raw_deps {
            let child = self.resolve_dependency(dir, &manifest_path, &dep)?;
            self.graph.edges.push(PackageEdge { from: id.clone(), to: child, kind });
        }

        self.visiting.pop();
        self.graph.nodes.insert(id.clone(), PackageNode { id: id.clone(), name, version, source, display_source });
        Ok(id)
    }

    fn resolve_dependency(
        &mut self,
        dir: &Path,
        manifest_path: &Path,
        dep: &package::Dependency,
    ) -> Result<String, String> {
        match &dep.source {
            DepSource::Path(rel) => {
                let dep_dir = dir
                    .join(rel)
                    .canonicalize()
                    .map_err(|e| format!("`{}`: dependency `{}`: {e}", manifest_path.display(), dep.name))?;
                let source = format!("path {}", stable_relative(self.root, &dep_dir));
                let display = format!("path {}", source_path_text(&dep_dir));
                self.collect(&dep_dir, false, source, Some(display))
            }
            DepSource::Git { url, reference, subdir } => {
                let lock = self.lock;
                let pinned = lock.and_then(|l| l.git_package(url, reference, subdir.as_deref()));
                if let Some(pkg) = pinned
                    && let Some(ref g) = pkg.git
                    && let Ok(checkout) = lockfile::git_checkout_dir(url, &g.commit)
                    && let Ok(pkg_dir) = lockfile::git_package_dir(&checkout, subdir.as_deref())
                {
                    let short = &g.commit[..g.commit.len().min(12)];
                    let display = match subdir {
                        Some(sub) => format!("git {url}#{short} (subdir {sub})"),
                        None => format!("git {url}#{short}"),
                    };
                    let source = git_source(url, Some(&g.commit), subdir.as_deref());
                    return self.collect(&pkg_dir, false, source, Some(display));
                }
                let child_name = pinned.map(|p| p.name.clone()).unwrap_or_else(|| dep.name.clone());
                let version = pinned.and_then(|p| p.version.clone());
                let display = match subdir {
                    Some(sub) => format!("git {url} (subdir {sub})"),
                    None => format!("git {url}"),
                };
                let source = match pinned.and_then(|p| p.git.as_ref()) {
                    Some(g) => git_source(url, Some(&g.commit), subdir.as_deref()),
                    None => format!("{display} ({})", reference.describe()),
                };
                Ok(self.insert_direct(child_name, version, source, Some(display)))
            }
            DepSource::Official => {
                if let Ok(off_dir) = package::official_dir(&dep.name)
                    && let Ok(canon) = off_dir.canonicalize()
                {
                    return self.collect(&canon, false, "official".to_string(), Some("official".to_string()));
                }
                Ok(self.insert_direct(dep.name.clone(), None, "official".to_string(), Some("official".to_string())))
            }
        }
    }

    fn insert_direct(
        &mut self,
        name: String,
        version: Option<String>,
        source: String,
        display_source: Option<String>,
    ) -> String {
        let id = package_id(&name, version.as_deref(), &source);
        self.graph.nodes.entry(id.clone()).or_insert_with(|| PackageNode {
            id: id.clone(),
            name,
            version,
            source,
            display_source,
        });
        id
    }
}

fn package_id(name: &str, version: Option<&str>, source: &str) -> String {
    match version {
        Some(version) => format!("{name}@{version} ({source})"),
        None => format!("{name} ({source})"),
    }
}

fn git_source(url: &str, commit: Option<&str>, subdir: Option<&str>) -> String {
    match (commit, subdir) {
        (Some(commit), Some(sub)) => format!("git {url}#{commit} (subdir {sub})"),
        (Some(commit), None) => format!("git {url}#{commit}"),
        (None, Some(sub)) => format!("git {url} (subdir {sub})"),
        (None, None) => format!("git {url}"),
    }
}

/// The relative path of `dir` from `root` with `/` separators, `.` for the root itself, and `..`
/// when the path is outside the root. Falls back to the absolute path across different Windows drives.
fn stable_relative(root: &Path, dir: &Path) -> String {
    let r: Vec<Component<'_>> = root.components().collect();
    let d: Vec<Component<'_>> = dir.components().collect();
    let mut common = 0;
    while common < r.len() && common < d.len() && r[common] == d[common] {
        common += 1;
    }
    if common == 0 {
        return source_path_text(dir);
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in &r[common..] {
        match comp {
            Component::Normal(_) => parts.push("..".to_string()),
            Component::CurDir => {}
            _ => return source_path_text(dir),
        }
    }
    for comp in &d[common..] {
        match comp {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => parts.push("..".to_string()),
            _ => return source_path_text(dir),
        }
    }
    if parts.is_empty() { ".".to_string() } else { parts.join("/") }
}

fn dot_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn render_text(graph: &DependencyGraph, options: &TreeOptions) -> Result<String, String> {
    let root = graph.root.as_deref().ok_or_else(|| "the dependency graph has no root package".to_string())?;
    if options.duplicates {
        return Ok(render_duplicates(root, graph));
    }
    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in &graph.edges {
        adj.entry(edge.from.clone()).or_default().push(edge.to.clone());
    }
    for children in adj.values_mut() {
        children.sort();
        children.dedup();
    }
    if let Some(target) = &options.invert {
        let targets = target_ids(graph, target);
        if targets.is_empty() {
            return Err(format!("package `{target}` is not in the dependency graph"));
        }
        let mut rev: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for edge in &graph.edges {
            rev.entry(edge.to.clone()).or_default().push(edge.from.clone());
        }
        for parents in rev.values_mut() {
            parents.sort();
            parents.dedup();
        }
        let mut out = String::new();
        for target_id in &targets {
            let mut expanded = BTreeSet::new();
            format_node(target_id, graph, &rev, "", true, true, 0, options.depth, &mut expanded, &mut out);
        }
        return Ok(out);
    }
    let mut out = String::new();
    let mut expanded = BTreeSet::new();
    format_node(root, graph, &adj, "", true, true, 0, options.depth, &mut expanded, &mut out);
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn format_node(
    id: &str,
    graph: &DependencyGraph,
    adj: &BTreeMap<String, Vec<String>>,
    prefix: &str,
    is_last: bool,
    is_root: bool,
    depth: usize,
    max_depth: Option<usize>,
    expanded: &mut BTreeSet<String>,
    out: &mut String,
) {
    let branch = if is_root {
        ""
    } else if is_last {
        "└── "
    } else {
        "├── "
    };
    let label = match graph.nodes.get(id) {
        Some(node) => {
            let ver = node.version.as_ref().map(|v| format!(" v{v}")).unwrap_or_default();
            if is_root {
                let source = node.display_source.as_deref().unwrap_or(&node.source);
                format!("{}{ver} ({source})", node.name)
            } else {
                format!("{}{ver}", node.name)
            }
        }
        None => id.to_string(),
    };
    let children = adj.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
    let already = !children.is_empty() && !expanded.insert(id.to_string());
    let suffix = if already { " (*)" } else { "" };
    out.push_str(&format!("{prefix}{branch}{label}{suffix}\n"));

    if already {
        return;
    }
    if let Some(limit) = max_depth
        && depth >= limit
    {
        return;
    }
    let child_prefix = if is_root {
        String::new()
    } else if is_last {
        format!("{prefix}    ")
    } else {
        format!("{prefix}│   ")
    };
    for (i, child) in children.iter().enumerate() {
        let last = i + 1 == children.len();
        format_node(child, graph, adj, &child_prefix, last, false, depth + 1, max_depth, expanded, out);
    }
}

fn target_ids(graph: &DependencyGraph, target: &str) -> Vec<String> {
    if graph.nodes.contains_key(target) {
        return vec![target.to_string()];
    }
    let mut ids: Vec<String> =
        graph.nodes.values().filter(|node| node.name == target).map(|node| node.id.clone()).collect();
    ids.sort();
    ids
}

fn dot_view(graph: &DependencyGraph, options: &TreeOptions) -> Result<DependencyGraph, String> {
    let inverted = options.invert.is_some();
    let starts: Vec<String> = if let Some(target) = &options.invert {
        let ids = target_ids(graph, target);
        if ids.is_empty() {
            return Err(format!("package `{target}` is not in the dependency graph"));
        }
        ids
    } else if let Some(root) = &graph.root {
        vec![root.clone()]
    } else {
        let mut all = DependencyGraph { root: None, nodes: graph.nodes.clone(), edges: graph.edges.clone() };
        all.edges.sort();
        all.edges.dedup();
        return Ok(all);
    };

    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for edge in &graph.edges {
        let (from, to) = if inverted { (&edge.to, &edge.from) } else { (&edge.from, &edge.to) };
        adj.entry(from.clone()).or_default().push(to.clone());
    }
    for next in adj.values_mut() {
        next.sort();
        next.dedup();
    }

    let mut included: BTreeSet<String> = BTreeSet::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for start in &starts {
        if graph.nodes.contains_key(start) && included.insert(start.clone()) {
            queue.push_back((start.clone(), 0));
        }
    }
    while let Some((id, depth)) = queue.pop_front() {
        if let Some(limit) = options.depth
            && depth >= limit
        {
            continue;
        }
        if let Some(next) = adj.get(&id) {
            for child in next {
                if graph.nodes.contains_key(child) && included.insert(child.clone()) {
                    queue.push_back((child.clone(), depth + 1));
                }
            }
        }
    }

    let mut view = DependencyGraph {
        root: if inverted { starts.first().cloned() } else { graph.root.clone() },
        nodes: BTreeMap::new(),
        edges: Vec::new(),
    };
    for id in &included {
        if let Some(node) = graph.nodes.get(id) {
            view.nodes.insert(id.clone(), node.clone());
        }
    }
    for edge in &graph.edges {
        if included.contains(&edge.from) && included.contains(&edge.to) {
            let (from, to) =
                if inverted { (edge.to.clone(), edge.from.clone()) } else { (edge.from.clone(), edge.to.clone()) };
            view.edges.push(PackageEdge { from, to, kind: edge.kind });
        }
    }
    view.edges.sort();
    view.edges.dedup();
    Ok(view)
}

fn render_duplicates(root: &str, graph: &DependencyGraph) -> String {
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for edge in &graph.edges {
        adj.entry(edge.from.as_str()).or_default().push(edge.to.as_str());
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut path: BTreeSet<&str> = BTreeSet::new();
    fn count_refs<'a>(
        id: &'a str,
        adj: &BTreeMap<&'a str, Vec<&'a str>>,
        counts: &mut BTreeMap<String, usize>,
        path: &mut BTreeSet<&'a str>,
    ) {
        *counts.entry(id.to_string()).or_insert(0) += 1;
        if !path.insert(id) {
            return;
        }
        if let Some(children) = adj.get(id) {
            for child in children {
                count_refs(child, adj, counts, path);
            }
        }
        path.remove(id);
    }
    count_refs(root, &adj, &mut counts, &mut path);
    let dups: Vec<_> = counts.into_iter().filter(|(id, count)| id != root && *count > 1).collect();
    if dups.is_empty() {
        return "No duplicate dependencies\n".to_string();
    }
    let mut out = String::new();
    for (id, count) in dups {
        let node = graph.nodes.get(&id);
        let name = node.map(|n| n.name.as_str()).unwrap_or(id.as_str());
        let ver = node.and_then(|n| n.version.as_ref()).map(|v| format!(" v{v}")).unwrap_or_default();
        out.push_str(&format!("{name}{ver} (referenced {count} times)\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, version: &str, source: &str) -> PackageNode {
        PackageNode {
            id: package_id(name, Some(version), source),
            name: name.to_string(),
            version: Some(version.to_string()),
            source: source.to_string(),
            display_source: None,
        }
    }

    fn graph(nodes: Vec<PackageNode>, edges: Vec<(&str, &str, EdgeKind)>, root: &str) -> DependencyGraph {
        let mut map = BTreeMap::new();
        for entry in nodes {
            map.insert(entry.id.clone(), entry);
        }
        let edges = edges
            .into_iter()
            .map(|(from, to, kind)| PackageEdge { from: from.to_string(), to: to.to_string(), kind })
            .collect();
        DependencyGraph { root: Some(root.to_string()), nodes: map, edges }
    }

    #[test]
    fn dot_diamond_is_deterministic_and_sorted() {
        let app = node("app", "0.1.0", "path .");
        let b = node("b", "0.2.0", "path ../b");
        let c = node("c", "0.3.0", "path ../c");
        let d = node("d", "0.4.0", "path ../d");
        let ids = (&app.id, &b.id, &c.id, &d.id);
        let base = graph(
            vec![app.clone(), b.clone(), c.clone(), d.clone()],
            vec![
                (ids.0, ids.1, EdgeKind::Normal),
                (ids.0, ids.2, EdgeKind::Normal),
                (ids.1, ids.3, EdgeKind::Normal),
                (ids.2, ids.3, EdgeKind::Normal),
            ],
            ids.0,
        );
        let mut shuffled = base.clone();
        shuffled.edges.reverse();
        let first = render_dot_graph(&base);
        assert_eq!(first, render_dot_graph(&shuffled));
        assert_eq!(first, render_dot_graph(&base));
        assert!(first.starts_with("digraph dependencies {\n"));
        assert_eq!(first.matches("[label=\"app v0.1.0\\npath .\"").count(), 1);
        assert_eq!(first.matches("[label=\"d v0.4.0\\npath ../d\"").count(), 1);
        assert_eq!(first.matches(" -> ").count(), 4);
        assert!(first.contains("label=\"normal\""));
        // Diamond: one shared node, two incoming edges to it.
        assert_eq!(first.matches(ids.3).count(), 3, "node definition and both incoming edges: {first}");
    }

    #[test]
    fn dot_ids_distinguish_duplicate_names_versions_and_sources() {
        let v1 = node("lib", "1.0.0", "path ../a");
        let v2 = node("lib", "2.0.0", "path ../b");
        let same_ver_other_source = node("lib", "1.0.0", "path ../fork");
        assert_ne!(v1.id, v2.id);
        assert_ne!(v1.id, same_ver_other_source.id);
        let app = node("app", "0.1.0", "path .");
        let graph = graph(
            vec![app.clone(), v1.clone(), v2.clone(), same_ver_other_source.clone()],
            vec![
                (&app.id, &v1.id, EdgeKind::Normal),
                (&app.id, &v2.id, EdgeKind::Normal),
                (&app.id, &same_ver_other_source.id, EdgeKind::Normal),
            ],
            &app.id,
        );
        let dot = render_dot_graph(&graph);
        assert!(dot.contains(&dot_quote(&v1.id)), "{dot}");
        assert!(dot.contains(&dot_quote(&v2.id)), "{dot}");
        assert!(dot.contains(&dot_quote(&same_ver_other_source.id)), "{dot}");
        assert_eq!(dot.matches(" -> ").count(), 3);
    }

    #[test]
    fn dot_escapes_quotes_backslashes_control_and_keeps_unicode() {
        let weird = PackageNode {
            id: "weird \"id\"\\one".to_string(),
            name: "weird".to_string(),
            version: Some("1.0.0".to_string()),
            source: "path ../q\"uote\\back\nline\tünïcode".to_string(),
            display_source: None,
        };
        let graph = DependencyGraph {
            root: Some(weird.id.clone()),
            nodes: BTreeMap::from([(weird.id.clone(), weird.clone())]),
            edges: Vec::new(),
        };
        let dot = render_dot_graph(&graph);
        assert!(dot.contains(&dot_quote(&weird.id)), "{dot}");
        assert!(dot.contains("\\\""), "{dot}");
        assert!(dot.contains("\\\\"), "{dot}");
        assert!(dot.contains("\\nline"), "{dot}");
        assert!(dot.contains("\\tünïcode"), "{dot}");
        assert!(!dot.contains("weird \"id\""), "{dot}");
    }

    #[test]
    fn dot_empty_workspace_is_a_valid_empty_digraph() {
        assert_eq!(render_dot_graph(&DependencyGraph::default()), "digraph dependencies {\n}\n");
    }

    #[test]
    fn dot_preserves_dev_edges() {
        let app = node("app", "0.1.0", "path .");
        let dev = node("testkit", "0.2.0", "path ../testkit");
        let graph = graph(vec![app.clone(), dev.clone()], vec![(&app.id, &dev.id, EdgeKind::Dev)], &app.id);
        let dot = render_dot_graph(&graph);
        assert!(dot.contains("[label=\"dev\", style=dashed]"), "{dot}");
        assert!(!dot.contains("label=\"normal\""), "{dot}");
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    struct Temp {
        root: PathBuf,
    }

    impl Temp {
        fn new(label: &str) -> Self {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("carrot-tree-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Temp { root }
        }

        fn write(&self, relative: &str, text: &str) {
            let path = self.root.join(relative);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn dot_options() -> TreeOptions {
        TreeOptions { format: OutputFormat::Dot, ..Default::default() }
    }

    #[test]
    fn collected_diamond_dot_edges_invert_and_depth() {
        let temp = Temp::new("diamond");
        temp.write("d/carrot.toml", "[package]\nname = \"d\"\nversion = \"0.4.0\"\n");
        temp.write("d/src/lib.ct", "fn d(): i64 { 4 }\n");
        temp.write(
            "b/carrot.toml",
            "[package]\nname = \"b\"\nversion = \"0.2.0\"\n[dependencies]\nd = { path = \"../d\" }\n",
        );
        temp.write("b/src/lib.ct", "fn b(): i64 { 2 }\n");
        temp.write(
            "c/carrot.toml",
            "[package]\nname = \"c\"\nversion = \"0.3.0\"\n[dependencies]\nd = { path = \"../d\" }\n",
        );
        temp.write("c/src/lib.ct", "fn c(): i64 { 3 }\n");
        temp.write("helper/carrot.toml", "[package]\nname = \"helper\"\nversion = \"0.5.0\"\n");
        temp.write("helper/src/lib.ct", "fn helper(): i64 { 5 }\n");
        temp.write(
            "testkit/carrot.toml",
            "[package]\nname = \"testkit\"\nversion = \"0.6.0\"\n[dependencies]\nhelper = { path = \"../helper\" }\n",
        );
        temp.write("testkit/src/lib.ct", "fn testkit(): i64 { 6 }\n");
        let app = temp.root.join("app");
        let manifest_bc = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
                           b = { path = \"../b\" }\nc = { path = \"../c\" }\n\n\
                           [dev-dependencies]\ntestkit = { path = \"../testkit\" }\n";
        temp.write("app/carrot.toml", manifest_bc);
        temp.write("app/src/main.ct", "fn main() {}\n");

        let expected = "digraph dependencies {\n  \"app@0.1.0 (path .)\" [label=\"app v0.1.0\\npath .\"];\n  \
                        \"b@0.2.0 (path ../b)\" [label=\"b v0.2.0\\npath ../b\"];\n  \
                        \"c@0.3.0 (path ../c)\" [label=\"c v0.3.0\\npath ../c\"];\n  \
                        \"d@0.4.0 (path ../d)\" [label=\"d v0.4.0\\npath ../d\"];\n  \
                        \"app@0.1.0 (path .)\" -> \"b@0.2.0 (path ../b)\" [label=\"normal\"];\n  \
                        \"app@0.1.0 (path .)\" -> \"c@0.3.0 (path ../c)\" [label=\"normal\"];\n  \
                        \"b@0.2.0 (path ../b)\" -> \"d@0.4.0 (path ../d)\" [label=\"normal\"];\n  \
                        \"c@0.3.0 (path ../c)\" -> \"d@0.4.0 (path ../d)\" [label=\"normal\"];\n}\n";
        assert_eq!(render_tree(&app, &dot_options()).unwrap(), expected);

        // Reordering the manifest declarations gives identical DOT output.
        temp.write(
            "app/carrot.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             c = { path = \"../c\" }\nb = { path = \"../b\" }\n\n\
             [dev-dependencies]\ntestkit = { path = \"../testkit\" }\n",
        );
        assert_eq!(render_tree(&app, &dot_options()).unwrap(), expected);

        // Text output stays the terminal tree with shared subtrees marked `(*)`.
        let text = render_tree(&app, &TreeOptions::default()).unwrap();
        assert!(text.starts_with("app v0.1.0 (path "), "{text}");
        assert_eq!(text.matches("d v0.4.0").count(), 2, "{text}");
        assert!(!text.contains("testkit"), "{text}");

        let dev = render_tree(&app, &TreeOptions { edges: EdgeKind::Dev, ..dot_options() }).unwrap();
        assert!(dev.contains("testkit@0.6.0 (path ../testkit)"), "{dev}");
        assert!(dev.contains("[label=\"dev\", style=dashed]"), "{dev}");
        assert!(!dev.contains("label=\"normal\"") && !dev.contains("helper"), "{dev}");

        let all = render_tree(&app, &TreeOptions { edges: EdgeKind::All, ..dot_options() }).unwrap();
        assert!(all.contains("helper@0.5.0 (path ../helper)"), "{all}");
        assert!(all.contains("[label=\"dev\", style=dashed]"), "{all}");
        assert!(all.contains("[label=\"normal\"]"), "{all}");

        let invert = render_tree(&app, &TreeOptions { invert: Some("d".to_string()), ..dot_options() }).unwrap();
        assert!(invert.contains("\"d@0.4.0 (path ../d)\" -> \"b@0.2.0 (path ../b)\" [label=\"normal\"];"), "{invert}");
        assert!(invert.contains("\"b@0.2.0 (path ../b)\" -> \"app@0.1.0 (path .)\" [label=\"normal\"];"), "{invert}");
        assert!(!invert.contains("testkit") && !invert.contains("helper"), "{invert}");

        let invert_dev = render_tree(
            &app,
            &TreeOptions { invert: Some("testkit".to_string()), edges: EdgeKind::All, ..dot_options() },
        )
        .unwrap();
        assert!(
            invert_dev.contains(
                "\"testkit@0.6.0 (path ../testkit)\" -> \"app@0.1.0 (path .)\" [label=\"dev\", style=dashed];"
            ),
            "{invert_dev}"
        );
        assert!(!invert_dev.contains("helper"), "{invert_dev}");

        let depth0 = render_tree(&app, &TreeOptions { depth: Some(0), ..dot_options() }).unwrap();
        assert!(depth0.contains("\"app@0.1.0 (path .)\"") && !depth0.contains(" -> "), "{depth0}");
        let depth1 = render_tree(&app, &TreeOptions { depth: Some(1), ..dot_options() }).unwrap();
        assert!(depth1.contains(" -> ") && !depth1.contains("path ../d"), "{depth1}");

        let duplicates = render_tree(&app, &TreeOptions { duplicates: true, ..dot_options() }).unwrap_err();
        assert!(duplicates.contains("cannot be combined"), "{duplicates}");
    }

    #[test]
    fn collected_duplicate_versions_sources_unicode_and_empty_package() {
        let temp = Temp::new("collected");
        for (dir, version) in [("liba", "1.0.0"), ("libb", "2.0.0"), ("libc", "1.0.0")] {
            temp.write(&format!("{dir}/carrot.toml"), &format!("[package]\nname = \"lib\"\nversion = \"{version}\"\n"));
            temp.write(&format!("{dir}/src/lib.ct"), "fn lib(): i64 { 1 }\n");
        }
        temp.write(
            "dups/carrot.toml",
            "[package]\nname = \"dups\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             lib_a = { path = \"../liba\" }\nlib_b = { path = \"../libb\" }\nlib_c = { path = \"../libc\" }\n",
        );
        temp.write("dups/src/main.ct", "fn main() {}\n");
        let dups = render_tree(&temp.root.join("dups"), &dot_options()).unwrap();
        for id in ["\"lib@1.0.0 (path ../liba)\"", "\"lib@2.0.0 (path ../libb)\"", "\"lib@1.0.0 (path ../libc)\""] {
            assert!(dups.contains(&format!("  {id} [label=")), "{dups}");
            assert!(dups.contains(&format!("\"dups@0.1.0 (path .)\" -> {id} [label=\"normal\"];")), "{dups}");
        }
        assert_eq!(dups.matches(" -> ").count(), 3, "{dups}");

        temp.write("ünïcode-lib/carrot.toml", "[package]\nname = \"uni\"\nversion = \"0.1.0\"\n");
        temp.write("ünïcode-lib/src/lib.ct", "fn uni(): i64 { 1 }\n");
        temp.write(
            "uniapp/carrot.toml",
            "[package]\nname = \"uniapp\"\nversion = \"0.1.0\"\n\n[dependencies]\n\
             uni = { path = \"../ünïcode-lib\" }\n",
        );
        temp.write("uniapp/src/main.ct", "fn main() {}\n");
        let unicode = render_tree(&temp.root.join("uniapp"), &dot_options()).unwrap();
        assert!(unicode.contains("\"uni@0.1.0 (path ../ünïcode-lib)\""), "{unicode}");

        temp.write("empty/carrot.toml", "[package]\nname = \"empty\"\nversion = \"0.1.0\"\n");
        temp.write("empty/src/main.ct", "fn main() {}\n");
        assert_eq!(
            render_tree(&temp.root.join("empty"), &dot_options()).unwrap(),
            "digraph dependencies {\n  \"empty@0.1.0 (path .)\" [label=\"empty v0.1.0\\npath .\"];\n}\n"
        );
    }
}
