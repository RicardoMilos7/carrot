//! Translate confined SwiftPM dump-package metadata into a reviewed declarative graph.
//! The original Package.swift is never used for compilation. This first importer
//! refuses build settings it cannot prove inert, even if they occur in an unused
//! target, rather than approximating the package.

use carrot_lsp::json::Json;
use carrot_query::semver::Version;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Requirement {
    Exact(Version),
    Range(Version, Version),
    Branch(String),
    Revision(String),
    Path,
}

impl Requirement {
    pub(super) fn version(&self, v: &Version) -> bool {
        match self {
            Self::Exact(exact) => exact == v,
            Self::Range(lo, hi) => lo <= v && v < hi && (lo.is_prerelease() || !v.is_prerelease()),
            _ => false,
        }
    }

    pub(super) fn parse_root(text: &str, path: bool) -> Result<Self, String> {
        if path {
            return if matches!(text, "path" | "*") {
                Ok(Self::Path)
            } else {
                Err("a local Swift path dependency requires version = \"path\"".into())
            };
        }
        if let Some(branch) = text.strip_prefix("branch:") {
            return Ok(Self::Branch(branch_name(branch)?));
        }
        if let Some(rev) = text.strip_prefix("rev:").or_else(|| text.strip_prefix("revision:")) {
            return Ok(Self::Revision(revision(rev)?));
        }
        if let Some(exact) = text.strip_prefix('=') {
            return Ok(Self::Exact(Version::parse(exact)?));
        }
        if let Some((lo, hi)) = text.split_once("..<") {
            return range(Version::parse(lo)?, Version::parse(hi)?);
        }
        // SwiftPM's from/up-to-next-major rule is not Cargo's zero-major caret.
        let from = text.strip_prefix("from:").or_else(|| text.strip_prefix('^')).unwrap_or(text);
        let lo = Version::parse(from)?;
        let hi = Version::new(lo.major.checked_add(1).ok_or("Swift version bound overflow")?, 0, 0);
        range(lo, hi)
    }
}

fn range(lo: Version, hi: Version) -> Result<Requirement, String> {
    if lo >= hi {
        return Err("empty or inverted SwiftPM version range".into());
    }
    Ok(Requirement::Range(lo, hi))
}

pub(super) fn revision(value: &str) -> Result<String, String> {
    if value.len() != 40 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("SwiftPM revision must be an exact 40-hex-digit Git commit".into());
    }
    Ok(value.to_ascii_lowercase())
}

pub(super) fn branch_name(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 140
        || value.starts_with(['-', '/', '.'])
        || value.ends_with(['/', '.'])
        || value.contains("..")
        || value.contains("//")
        || value.contains("@{")
        || !value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'))
        || value.split('/').any(|p| p.starts_with('.') || p.ends_with(".lock"))
    {
        return Err(format!("invalid SwiftPM Git branch {value:?}"));
    }
    Ok(value.into())
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Location {
    Git(String),
    Local(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Dependency {
    pub identity: String,
    pub location: Location,
    pub requirement: Requirement,
}

#[derive(Clone, Debug)]
enum TargetDependency {
    ByName(String),
    Target(String),
    Product { name: String, package: String },
}

#[derive(Clone, Debug)]
struct Target {
    name: String,
    deps: Vec<TargetDependency>,
    path: Option<String>,
    exclude: Vec<String>,
    sources: Option<Vec<String>>,
    package_access: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Product {
    pub name: String,
    pub targets: Vec<String>,
    static_library: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Manifest {
    pub name: String,
    tools: Version,
    pub dependencies: Vec<Dependency>,
    pub products: Vec<Product>,
    targets: Vec<Target>,
}

fn obj<'a>(json: &'a Json, field: &str) -> Result<&'a [(String, Json)], String> {
    match json {
        Json::Obj(values) => Ok(values),
        _ => Err(format!("invalid SwiftPM {field}: expected object")),
    }
}

fn array<'a>(json: &'a Json, field: &str) -> Result<&'a [Json], String> {
    match json {
        Json::Arr(values) if values.len() <= 4096 => Ok(values),
        _ => Err(format!("invalid SwiftPM {field}: expected bounded array")),
    }
}

fn text<'a>(json: &'a Json, field: &str) -> Result<&'a str, String> {
    json.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096 && !s.chars().any(char::is_control))
        .ok_or_else(|| format!("invalid SwiftPM {field}: expected bounded string"))
}

fn fields(json: &Json, name: &str, allowed: &[&str]) -> Result<(), String> {
    for (field, _) in obj(json, name)? {
        if !allowed.contains(&field.as_str()) {
            return Err(format!("unsupported SwiftPM {name} field {field:?}"));
        }
    }
    Ok(())
}

fn absent_or_empty(value: &Json) -> bool {
    value.is_null() || matches!(value, Json::Arr(a) if a.is_empty())
}

fn name(value: &str) -> Result<String, String> {
    if value.len() > 160
        || !value.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        || !value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        || value.contains("..")
        || value.ends_with('.')
    {
        return Err(format!("unsupported SwiftPM name {value:?}"));
    }
    Ok(value.into())
}

pub(super) fn identity(value: &str) -> Result<String, String> {
    let identity = name(value)?.to_ascii_lowercase();
    if identity.contains('.') && identity == "." {
        return Err("invalid SwiftPM package identity".into());
    }
    Ok(identity)
}

pub(super) fn safe_relative(value: &str) -> Result<String, String> {
    if value.is_empty()
        || value.len() > 4096
        || value.contains(['\\', ':', '\0'])
        || value.chars().any(char::is_control)
        || !Path::new(value).components().all(|c| matches!(c, Component::Normal(_)))
        || value.split('/').any(|part| matches!(part, "" | "." | ".." | ".git" | ".build" | ".swiftpm"))
    {
        return Err(format!("SwiftPM source path escapes the plain package snapshot: {value:?}"));
    }
    Ok(value.into())
}

fn relative_paths(json: &Json, name: &str) -> Result<Vec<String>, String> {
    array(json, name)?.iter().map(|value| safe_relative(text(value, name)?)).collect()
}

fn names(json: &Json, key: &str) -> Result<Vec<String>, String> {
    array(json, key)?.iter().map(|value| name(text(value, key)?)).collect()
}

fn only<'a>(json: &'a Json, key: &str) -> Result<&'a Json, String> {
    let [item] = array(json, key)? else {
        return Err(format!("SwiftPM {key} needs one value"));
    };
    Ok(item)
}

fn allowed_traits(value: &Json) -> bool {
    absent_or_empty(value)
        || matches!(value.as_array(), [v] if v.as_object().len() == 1 && v.get("name").as_str() == Some("default"))
}

fn dependency(value: &Json) -> Result<Dependency, String> {
    let [(kind, values)] = obj(value, "dependency")? else {
        return Err("invalid SwiftPM dependency kind".into());
    };
    let value = only(values, "dependency")?;
    let identity = identity(text(value.get("identity"), "dependency identity")?)?;
    if !value.get("productFilter").is_null() || !allowed_traits(value.get("traits")) {
        return Err(format!("SwiftPM package {identity} requires unsupported traits or product filtering"));
    }
    match kind.as_str() {
        "sourceControl" => {
            fields(value, "source dependency", &["identity", "location", "productFilter", "requirement", "traits"])?;
            let [(kind, locations)] = obj(value.get("location"), "dependency location")? else {
                return Err("invalid SwiftPM source location".into());
            };
            let location = only(locations, "dependency location")?;
            let url = match kind.as_str() {
                "remote" => text(location.get("urlString"), "Git URL")?.to_owned(),
                // A source-control URL that resolves to a local repository within the package
                // is handled as a pinned Git source, not a mutable nested package.
                "local" => text(location, "local Git repository")?.to_owned(),
                _ => return Err(format!("unsupported SwiftPM source-control location {kind:?}")),
            };
            let [(kind, values)] = obj(value.get("requirement"), "dependency requirement")? else {
                return Err("invalid SwiftPM requirement".into());
            };
            let req = only(values, "dependency requirement")?;
            let requirement = match kind.as_str() {
                "exact" => Requirement::Exact(Version::parse(text(req, "exact version")?)?),
                "range" => range(
                    Version::parse(text(req.get("lowerBound"), "lower version")?)?,
                    Version::parse(text(req.get("upperBound"), "upper version")?)?,
                )?,
                "branch" => Requirement::Branch(branch_name(text(req, "branch")?)?),
                "revision" => Requirement::Revision(revision(text(req, "revision")?)?),
                _ => return Err(format!("unsupported SwiftPM source requirement {kind:?}")),
            };
            Ok(Dependency { identity, location: Location::Git(url), requirement })
        }
        "fileSystem" => {
            fields(value, "path dependency", &["identity", "path", "productFilter", "traits"])?;
            let path = text(value.get("path"), "local dependency")?;
            let relative = path
                .strip_prefix("/package/")
                .ok_or("SwiftPM local dependency must be contained in the source snapshot")?;
            Ok(Dependency {
                identity,
                location: Location::Local(safe_relative(relative)?),
                requirement: Requirement::Path,
            })
        }
        _ => Err(format!(
            "unsupported SwiftPM dependency kind {kind:?}; only source-control and plain local packages are allowed"
        )),
    }
}

fn target_dependency(value: &Json) -> Result<Option<TargetDependency>, String> {
    let [(kind, args)] = obj(value, "target dependency")? else {
        return Err("invalid SwiftPM target dependency".into());
    };
    let args = array(args, "target dependency")?;
    let id = name(text(args.first().ok_or("missing SwiftPM target dependency name")?, "target dependency name")?)?;
    // The verified first milestone is native Linux. A platform-only condition
    // is evaluated for that host; unsupported traits and custom predicates are refused.
    let condition = match kind.as_str() {
        "byName" | "target" => args.get(1),
        "product" => args.get(3),
        _ => return Err(format!("unsupported SwiftPM target dependency {kind:?}")),
    };
    if let Some(c) = condition.filter(|v| !v.is_null()) {
        fields(c, "dependency condition", &["platformNames"])?;
        let platforms = array(c.get("platformNames"), "dependency platforms")?;
        if !platforms.iter().any(|p| p.as_str() == Some("linux")) {
            return Ok(None);
        }
    }
    let item = match kind.as_str() {
        "byName" if args.len() == 2 => TargetDependency::ByName(id),
        "target" if args.len() == 2 => TargetDependency::Target(id),
        "product" if args.len() == 4 && args[2].is_null() => {
            TargetDependency::Product { name: id, package: identity(text(&args[1], "dependency package")?)? }
        }
        _ => return Err("unsupported SwiftPM target dependency attributes (including module aliases)".into()),
    };
    Ok(Some(item))
}

impl Manifest {
    pub(super) fn parse(value: &Json) -> Result<Self, String> {
        fields(
            value,
            "package",
            &[
                "name",
                "toolsVersion",
                "packageKind",
                "platforms",
                "products",
                "dependencies",
                "targets",
                "swiftLanguageVersions",
                "defaultLocalization",
                "pkgConfig",
                "providers",
                "cLanguageStandard",
                "cxxLanguageStandard",
                "traits",
            ],
        )?;
        let pkg_name = name(text(value.get("name"), "package name")?)?;
        let tools = Version::parse(text(value.at(&["toolsVersion", "_version"]), "tools version")?)?;
        if tools.major < 5 || tools.major > 6 {
            return Err(format!("SwiftPM package {pkg_name} uses unsupported tools version {tools}"));
        }
        for field in [
            "swiftLanguageVersions",
            "defaultLocalization",
            "pkgConfig",
            "providers",
            "cLanguageStandard",
            "cxxLanguageStandard",
            "traits",
        ] {
            if !absent_or_empty(value.get(field)) {
                return Err(format!("SwiftPM package {pkg_name} requires unsupported {field}"));
            }
        }
        let dependencies = array(value.get("dependencies"), "package dependencies")?
            .iter()
            .map(dependency)
            .collect::<Result<Vec<_>, _>>()?;
        let mut identities = BTreeSet::new();
        if dependencies.iter().any(|d| !identities.insert(&d.identity)) {
            return Err("SwiftPM package has duplicate dependency identities".into());
        }

        // Inspect every target, even unused/test targets. A plugin, binary,
        // macro or unsafe setting may not slip through merely because the
        // selected library doesn't depend on it.
        let mut targets = Vec::new();
        let mut target_names = BTreeSet::new();
        for t in array(value.get("targets"), "package targets")? {
            let target = name(text(t.get("name"), "target name")?)?;
            let ty = text(t.get("type"), "target type")?;
            if matches!(ty, "plugin" | "binary" | "macro") {
                return Err(format!(
                    "refused SwiftPM {ty} target {target}: executable build plugins and binary targets are not allowed"
                ));
            }
            if !absent_or_empty(t.get("pluginUsages")) || !absent_or_empty(t.get("plugins")) {
                return Err(format!("refused SwiftPM plugin for target {target}"));
            }
            if !absent_or_empty(t.get("settings")) || !absent_or_empty(t.get("resources")) {
                return Err(format!(
                    "SwiftPM target {target} requires unsupported settings or resources; no prebuild/unsafe compiler flags are executed"
                ));
            }
            // Tests and executables cannot be used as library targets and are
            // not staged. Validate their target type before discarding them.
            if matches!(ty, "test" | "executable") {
                continue;
            }
            if ty != "regular" {
                return Err(format!("unsupported SwiftPM target {target} type {ty:?}"));
            }
            fields(
                t,
                "library target",
                &[
                    "name",
                    "type",
                    "dependencies",
                    "exclude",
                    "packageAccess",
                    "path",
                    "sources",
                    "resources",
                    "settings",
                    "pluginUsages",
                    "plugins",
                    "publicHeadersPath",
                ],
            )?;
            if !t.get("publicHeadersPath").is_null() {
                return Err("mixed C/C++ target headers are not supported by this SwiftPM importer".into());
            }
            if !target_names.insert(target.clone()) {
                return Err("SwiftPM target names must be unique".into());
            }
            let deps = array(t.get("dependencies"), "target dependencies")?
                .iter()
                .map(target_dependency)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect();
            let path =
                if t.get("path").is_null() { None } else { Some(safe_relative(text(t.get("path"), "target path")?)?) };
            let exclude = relative_paths(t.get("exclude"), "target exclusions")?;
            let sources = if t.get("sources").is_null() {
                None
            } else {
                Some(relative_paths(t.get("sources"), "target sources")?)
            };
            targets.push(Target {
                name: target,
                deps,
                path,
                exclude,
                sources,
                package_access: t.get("packageAccess").as_bool().unwrap_or(true),
            });
        }

        let mut products = Vec::new();
        let mut product_names = BTreeSet::new();
        for p in array(value.get("products"), "package products")? {
            let product = name(text(p.get("name"), "product name")?)?;
            let [(kind, values)] = obj(p.get("type"), "product type")? else {
                return Err("invalid SwiftPM product type".into());
            };
            if kind != "library" {
                if kind == "plugin" {
                    return Err(format!("refused SwiftPM plugin product {product}"));
                }
                continue;
            }
            fields(p, "library product", &["name", "type", "targets", "settings"])?;
            if !absent_or_empty(p.get("settings")) {
                return Err(format!("unsupported SwiftPM product settings for {product}"));
            }
            let kind = text(only(values, "library kind")?, "library kind")?;
            if !matches!(kind, "automatic" | "static") {
                return Err(format!("unsupported SwiftPM library linkage {kind:?} for {product}"));
            }
            let members = names(p.get("targets"), "product targets")?;
            if members.is_empty()
                || members.iter().any(|m| !target_names.contains(m))
                || !product_names.insert(product.clone())
            {
                return Err(format!("invalid or unsupported SwiftPM library product {product}"));
            }
            products.push(Product { name: product, targets: members, static_library: kind == "static" });
        }
        if products.is_empty() {
            return Err(format!("SwiftPM package {pkg_name} has no supported Swift library products"));
        }
        for t in &targets {
            for dep in &t.deps {
                match dep {
                    TargetDependency::Target(n) if !target_names.contains(n) => {
                        return Err(format!("SwiftPM target {} depends on unsupported target {n}", t.name));
                    }
                    TargetDependency::Product { package, .. } if !identities.contains(package) => {
                        return Err(format!("SwiftPM target {} refers to unknown package {package}", t.name));
                    }
                    _ => {}
                }
            }
        }
        Ok(Self { name: pkg_name, tools, dependencies, products, targets })
    }

    pub(super) fn choose_product(
        &self,
        requested: Option<&str>,
        module: Option<&str>,
    ) -> Result<(&Product, &str), String> {
        let product = if let Some(wanted) = requested {
            self.products
                .iter()
                .find(|p| p.name == wanted)
                .ok_or_else(|| format!("SwiftPM package {} has no supported library product {wanted:?}", self.name))?
        } else if let [product] = self.products.as_slice() {
            product
        } else {
            return Err(format!(
                "SwiftPM package {} has several library products; select product = \"...\"",
                self.name
            ));
        };
        let module = if let Some(wanted) = module {
            product
                .targets
                .iter()
                .find(|p| p.as_str() == wanted)
                .ok_or_else(|| format!("SwiftPM product {} does not include module {wanted:?}", product.name))?
        } else if let [only] = product.targets.as_slice() {
            only
        } else {
            return Err(format!("SwiftPM product {} has several modules; select module = \"...\"", product.name));
        };
        // SwiftPM mangles '-' and '.' in target names, which would otherwise
        // make generated import names ambiguous. Require a direct identifier.
        if !module.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("unsupported SwiftPM import module name {module:?}"));
        }
        Ok((product, module))
    }

    /// Reconstruct a safe manifest referring only to local reviewed snapshots.
    /// No text from an original executable manifest is interpolated as code.
    pub(super) fn render(&self, dirs: &BTreeMap<String, String>) -> Result<String, String> {
        let q = |s: &str| Json::from(s).to_text();
        let list = |items: &[String]| format!("[{}]", items.iter().map(|i| q(i)).collect::<Vec<_>>().join(", "));
        let deps = self
            .dependencies
            .iter()
            .map(|d| {
                let relative = dirs.get(&d.identity).ok_or("unresolved SwiftPM snapshot dependency")?;
                Ok(format!(".package(path: {})", q(relative)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let products = self
            .products
            .iter()
            .map(|p| {
                let kind = if p.static_library { ", type: .static" } else { "" };
                format!(".library(name: {}{kind}, targets: {})", q(&p.name), list(&p.targets))
            })
            .collect::<Vec<_>>();
        let mut targets = Vec::new();
        for t in &self.targets {
            let deps = t
                .deps
                .iter()
                .map(|d| match d {
                    TargetDependency::ByName(name) => q(name),
                    TargetDependency::Target(name) => format!(".target(name: {})", q(name)),
                    TargetDependency::Product { name, package } => {
                        format!(".product(name: {}, package: {})", q(name), q(package))
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut rows = vec![format!("name: {}", q(&t.name))];
            rows.push(format!("dependencies: [{deps}]"));
            if !t.package_access && (self.tools.major >= 6 || (self.tools.major == 5 && self.tools.minor >= 9)) {
                rows.push("packageAccess: false".to_string());
            }
            if let Some(path) = &t.path {
                rows.push(format!("path: {}", q(path)));
            }
            if !t.exclude.is_empty() {
                rows.push(format!("exclude: {}", list(&t.exclude)));
            }
            if let Some(sources) = &t.sources {
                rows.push(format!("sources: {}", list(sources)));
            }
            targets.push(format!(".target({})", rows.join(", ")));
        }
        Ok(format!(
            "// swift-tools-version: {}.{}\nimport PackageDescription\nlet package = Package(name: {}, products: [{}], dependencies: [{}], targets: [{}])\n",
            self.tools.major,
            self.tools.minor,
            q(&self.name),
            products.join(", "),
            deps.join(", "),
            targets.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_ranges_are_swiftpm_not_cargo() {
        let req = Requirement::parse_root("from:0.1.0", false).unwrap();
        assert!(req.version(&Version::parse("0.9.9").unwrap()));
        assert!(!req.version(&Version::parse("1.0.0").unwrap()));
        assert!(!req.version(&Version::parse("0.9.0-beta.1").unwrap()));
    }
    #[test]
    fn paths_fail_closed() {
        for p in ["../escape", "/abs", "Sources/../escape", "Sources//x", "Sources/./x", "C:\\private", ".build/x"] {
            assert!(safe_relative(p).is_err(), "{p}");
        }
        assert_eq!(safe_relative("Sources/Foo/bar.swift").unwrap(), "Sources/Foo/bar.swift");
    }
}
