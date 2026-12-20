//! Strict reader for the Cargo sparse index. No package code is loaded here.

use carrot_lsp::json::Json;
use carrot_query::semver::{Version, VersionReq};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub(super) struct Release {
    pub name: String,
    pub version: Version,
    pub checksum: String,
    pub yanked: bool,
    pub rust_version: Option<Version>,
    pub features: BTreeMap<String, Vec<String>>,
    pub deps: Vec<Dependency>,
    pub links: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Dependency {
    /// Name used inside the parent's Cargo.toml, possibly a rename.
    pub alias: String,
    pub name: String,
    pub requirement: VersionReq,
    pub optional: bool,
    pub default_features: bool,
    pub features: BTreeSet<String>,
    /// A foreign registry source isn't covered by this resolver's single index.
    pub external_registry: bool,
}

pub(super) fn path(name: &str) -> Result<String, String> {
    validate_name(name)?;
    let lower = name.to_ascii_lowercase();
    Ok(match lower.len() {
        1 | 2 => format!("{}/{lower}", lower.len()),
        3 => format!("3/{}/{lower}", &lower[..1]),
        _ => format!("{}/{}/{lower}", &lower[..2], &lower[2..4]),
    })
}

pub(super) fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 64
        || !name.as_bytes()[0].is_ascii_alphabetic()
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(format!("invalid Rust registry crate name `{name}`"));
    }
    Ok(())
}

pub(super) fn requirement(value: &str) -> Result<VersionReq, String> {
    if value.contains("||") {
        return Err(format!("Rust registry requirement `{value}` is not a Cargo requirement"));
    }
    VersionReq::parse(value)
}

fn strings(value: &Json, name: &str) -> Result<Vec<String>, String> {
    let Json::Arr(items) = value else { return Err(format!("index field `{name}` is not an array")) };
    items
        .iter()
        .map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("index field `{name}` must contain strings")))
        .collect()
}

fn string<'a>(value: &'a Json, name: &str) -> Result<&'a str, String> {
    value.get(name).as_str().ok_or_else(|| format!("index field `{name}` must be a string"))
}

fn bool_or(value: &Json, name: &str, default: bool) -> Result<bool, String> {
    match value.get(name) {
        Json::Bool(v) => Ok(*v),
        Json::Null => Ok(default),
        _ => Err(format!("index field `{name}` must be boolean")),
    }
}

fn msrv(value: &str) -> Result<Version, String> {
    let parts = value.split('.').count();
    let full = match parts {
        1 => format!("{value}.0.0"),
        2 => format!("{value}.0"),
        _ => value.to_string(),
    };
    Version::parse(&full)
}

fn entry(line: &str, expected: &str) -> Result<Option<Release>, String> {
    let json = Json::parse(line)?;
    if json.get("v").as_u32().is_some_and(|schema| schema > 2) {
        // This is Cargo's forward-compatibility policy: other usable versions
        // in the index still participate in resolution.
        return Ok(None);
    }
    let name = string(&json, "name")?;
    validate_name(name)?;
    if !name.eq_ignore_ascii_case(expected) {
        return Err(format!("registry returned `{name}` for `{expected}`"));
    }
    let version = Version::parse(string(&json, "vers")?)?;
    let checksum = string(&json, "cksum")?;
    if checksum.len() != 64 || !checksum.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err(format!("invalid index SHA-256 for `{name} {version}`"));
    }
    let mut features = BTreeMap::new();
    for field in ["features", "features2"] {
        let v = json.get(field);
        if v.is_null() && field == "features2" {
            continue;
        }
        let Json::Obj(items) = v else { return Err(format!("index field `{field}` must be an object")) };
        for (key, value) in items {
            if features.insert(key.clone(), strings(value, key)?).is_some() {
                return Err(format!("duplicate index feature `{name}/{key}`"));
            }
        }
    }
    let mut deps = Vec::new();
    let Json::Arr(raw) = json.get("deps") else { return Err("index field `deps` must be an array".into()) };
    for d in raw {
        match d.get("kind").as_str() {
            Some("dev") => continue,
            Some("normal" | "build") => {}
            None if d.get("kind").is_null() => {}
            _ => return Err(format!("unsupported dependency kind in `{name} {version}`")),
        }
        let alias = string(d, "name")?;
        let dependency = d.get("package").as_str().unwrap_or(alias);
        validate_name(alias)?;
        validate_name(dependency)?;
        let features = if d.get("features").is_null() {
            BTreeSet::new()
        } else {
            strings(d.get("features"), "dependency features")?.into_iter().collect()
        };
        // Include normal and build dependencies for every listed Cargo target
        // selector: Cargo's portable lock resolves even inactive target edges.
        deps.push(Dependency {
            alias: alias.to_string(),
            name: dependency.to_string(),
            requirement: requirement(string(d, "req")?)?,
            optional: bool_or(d, "optional", false)?,
            default_features: bool_or(d, "default_features", true)?,
            features,
            external_registry: !d.get("registry").is_null(),
        });
    }
    let rust_version = json.get("rust_version").as_str().map(msrv).transpose()?;
    Ok(Some(Release {
        name: name.to_string(),
        version,
        checksum: checksum.to_string(),
        yanked: bool_or(&json, "yanked", false)?,
        rust_version,
        features,
        deps,
        links: json.get("links").as_str().map(str::to_string),
    }))
}

pub(super) fn parse(text: &str, name: &str) -> Result<Vec<Release>, String> {
    let mut releases = Vec::new();
    let mut versions = BTreeSet::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let Some(item) =
            entry(line, name).map_err(|error| format!("sparse index `{name}` at line {}: {error}", i + 1))?
        else {
            continue;
        };
        if !versions.insert(item.version.clone()) {
            return Err(format!("duplicate sparse index version `{name} {}`", item.version));
        }
        releases.push(item);
    }
    releases.sort_by(|a, b| b.version.cmp(&a.version));
    Ok(releases)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_path_lowercases_only_after_validating() {
        for (name, expected) in [("A", "1/a"), ("ab", "2/ab"), ("AbC", "3/a/abc"), ("Axum", "ax/um/axum")] {
            assert_eq!(path(name).unwrap(), expected);
        }
        for name in ["", "../index", "a/%2e", "x:y", "_x", r"a\x", "💡"] {
            assert!(path(name).is_err(), "{name}");
        }
    }

    #[test]
    fn reads_renames_feature_v2_and_ignores_dev_dependencies() {
        let raw = r#"{"name":"axum","vers":"0.8.6","cksum":"0000000000000000000000000000000000000000000000000000000000000000",
          "deps":[{"name":"renamed","package":"actual","req":"^1","optional":true,"default_features":false,"features":["std"],"kind":"normal"},
                  {"name":"demo","req":"1","kind":"dev"}],"features":{"default":[]},"features2":{"feature":["dep:renamed"]},"v":2,"rust_version":"1.78"}"#;
        let releases = parse(&raw.replace('\n', " "), "axum").unwrap();
        let r = &releases[0];
        assert_eq!(r.deps.len(), 1);
        assert_eq!(r.deps[0].name, "actual");
        assert_eq!(r.deps[0].alias, "renamed");
        assert!(!r.deps[0].default_features);
        assert_eq!(r.features["feature"], ["dep:renamed"]);
        assert_eq!(r.rust_version.as_ref().unwrap().to_string(), "1.78.0");
        assert!(parse(&raw.replace('\n', " "), "other").is_err());
    }
}
