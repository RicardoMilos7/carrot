//! Static declarations for foreign registry dependencies. Reading a manifest never opens a registry.

use super::{is_ident, parse_string, parse_string_array, split_table};
use crate::platform::{Host, Platform};
use carrot_syntax::token::TokenKind;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Kind {
    Npm,
    Pypi,
    Crates,
    Maven,
    SwiftPm,
    Nuget,
}

impl Kind {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "npm" => Some(Self::Npm),
            "pypi" => Some(Self::Pypi),
            "crates" => Some(Self::Crates),
            "maven" => Some(Self::Maven),
            "swiftpm" => Some(Self::SwiftPm),
            "nuget" => Some(Self::Nuget),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pypi => "pypi",
            Self::Crates => "crates",
            Self::Maven => "maven",
            Self::SwiftPm => "swiftpm",
            Self::Nuget => "nuget",
        }
    }

    pub fn from_section(section: &str) -> Option<Self> {
        if section == "swift.packages" {
            return Some(Self::SwiftPm);
        }
        Self::from_name(section.strip_prefix("foreign.")?)
    }

    pub fn supports_target(self, triple: &str) -> bool {
        if self == Self::SwiftPm {
            return carrot_tir::target::Target::parse(triple).is_ok_and(|target| target.os_name() == "linux");
        }
        if self == Self::Nuget {
            return carrot_tir::target::Target::parse(triple)
                .is_ok_and(|t| matches!(t.os_name(), "linux" | "macos" | "windows"));
        }
        !triple.starts_with("wasm32-") || self == Self::Npm && triple == "wasm32-unknown-unknown"
    }
}

/// Parses `[foreign.<registry>]` or `[target.<platform>.foreign.<registry>]` (FD1).
/// Returns `None` for unrelated sections (including `[target.<platform>.dependencies]`,
/// `[target.<platform>.dev-dependencies]`, `[target.<platform>.link]`, and quoted `cfg(...)` tables).
pub fn parse_section(section: &str) -> Option<Result<(Option<Platform>, Kind), String>> {
    if let Some(kind) = Kind::from_section(section) {
        return Some(Ok((None, kind)));
    }
    let rest = section.strip_prefix("target.")?;
    if rest.starts_with('\'') || rest.starts_with('"') {
        return None;
    }
    let mut parts = rest.split('.');
    let platform_name = parts.next().unwrap_or("");
    let middle = parts.next().unwrap_or("");
    if middle != "foreign" {
        return None;
    }
    let kind_name = parts.next().unwrap_or("");
    if kind_name.is_empty() || parts.next().is_some() {
        return Some(Err(format!(
            "`[{section}]`: a target foreign table is `[target.<platform>.foreign.<registry>]` with registry `npm`, `pypi`, `crates`, `maven`, `swiftpm`, or `nuget`"
        )));
    }
    let platform = match Platform::parse(platform_name) {
        Ok(platform) => platform,
        Err(error) => return Some(Err(format!("`[{section}]`: {error}"))),
    };
    let Some(kind) = Kind::from_name(kind_name) else {
        return Some(Err(format!(
            "`[{section}]`: unknown foreign registry `{kind_name}`: expected `npm`, `pypi`, `crates`, `maven`, `swiftpm`, or `nuget`"
        )));
    };
    Some(Ok((Some(platform), kind)))
}

/// The manifest table header (without brackets) for a foreign registry dependency (FD1).
pub fn section_name(target: Option<Platform>, kind: Kind) -> String {
    match target {
        Some(platform) => format!("target.{}.foreign.{}", platform.as_str(), kind.name()),
        None if kind == Kind::SwiftPm => "swift.packages".into(),
        None => format!("foreign.{}", kind.name()),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OptionValue {
    Text(String),
    Flag(bool),
    List(Vec<String>),
}

/// An external dependency declaration. The alias is always one Carrot module.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dependency {
    pub kind: Kind,
    /// Optional `[target.<platform>.foreign.<registry>]` selector (`None` means all targets).
    pub target: Option<Platform>,
    pub alias: String,
    pub package: String,
    pub version: String,
    pub options: BTreeMap<String, OptionValue>,
    pub line: usize,
}

impl Dependency {
    /// Whether this declaration's platform table (if any) applies to `triple`.
    pub fn matches_target(&self, triple: &str) -> bool {
        match self.target {
            None => true,
            Some(platform) => carrot_tir::target::Target::parse(triple)
                .is_ok_and(|target| platform.matches(Host { os: target.os_name() })),
        }
    }

    /// Whether this declaration applies to `triple` and its registry runtime supports `triple`.
    pub fn active_on(&self, triple: &str) -> bool {
        let canonical = carrot_tir::target::Target::parse(triple).map_or(triple, |target| target.triple());
        self.matches_target(canonical) && self.kind.supports_target(canonical)
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.options.get(key) {
            Some(OptionValue::Text(value)) => Some(value),
            _ => None,
        }
    }

    pub fn list(&self, key: &str) -> &[String] {
        match self.options.get(key) {
            Some(OptionValue::List(value)) => value,
            _ => &[],
        }
    }

    pub fn flag(&self, key: &str) -> Option<bool> {
        match self.options.get(key) {
            Some(OptionValue::Flag(value)) => Some(*value),
            _ => None,
        }
    }
}

pub(super) fn parse(
    kind: Kind,
    target: Option<Platform>,
    alias: &str,
    value: &str,
    line: usize,
) -> Result<Dependency, String> {
    if alias.len() > 96
        || !is_ident(alias)
        || TokenKind::keyword(alias).is_some()
        || matches!(alias, "std" | "features" | "main" | "bin")
    {
        return Err(format!("invalid foreign dependency alias `{alias}`: choose a Carrot module identifier"));
    }

    let mut options = BTreeMap::new();
    let mut package = alias.to_string();
    let version = if value.starts_with('"') {
        parse_string(value)?
    } else {
        let table = value
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .ok_or("a foreign dependency must be a quoted version or an inline table with `version`")?;
        let mut fields = BTreeMap::new();
        for field in split_table(table) {
            let (key, value) = field.split_once('=').ok_or("expected `key = value` in foreign dependency")?;
            let key = key.trim();
            let value = value.trim();
            if key.is_empty()
                || key.len() > 64
                || !key.bytes().all(|b| b.is_ascii_lowercase() || b == b'-' || b == b'_')
            {
                return Err(format!("invalid foreign dependency option `{key}`"));
            }
            if fields.insert(key, value).is_some() {
                return Err(format!("foreign dependency option `{key}` is repeated"));
            }
        }
        if let Some(value) = fields.remove("package") {
            package = parse_string(value)?;
        }
        for (&key, &value) in &fields {
            if key == "version" {
                continue;
            }
            let option = if value.starts_with('[') {
                OptionValue::List(parse_string_array(value)?)
            } else if let "true" | "false" = value {
                OptionValue::Flag(value == "true")
            } else {
                OptionValue::Text(parse_string(value)?)
            };
            let valid = match &option {
                OptionValue::Text(value) => valid_option(value),
                OptionValue::Flag(_) => true,
                OptionValue::List(values) => values.len() <= 128 && values.iter().all(|value| valid_option(value)),
            };
            if !valid {
                return Err(format!("foreign dependency option `{key}` is too long or contains control characters"));
            }
            options.insert(key.to_string(), option);
        }
        parse_string(fields.remove("version").ok_or("a foreign dependency requires a quoted `version`")?)?
    };
    if !valid_name(kind, &package) {
        return Err(format!("invalid {} package name `{package}`", kind.name()));
    }
    if version.is_empty() || version.len() > 256 || !valid_option(&version) || version.trim() != version {
        return Err("invalid foreign version requirement: expected a nonempty quoted requirement".into());
    }
    Ok(Dependency { kind, target, alias: alias.into(), package, version, options, line })
}

fn valid_option(text: &str) -> bool {
    text.len() <= 4096 && !text.chars().any(char::is_control)
}

fn valid_name(kind: Kind, name: &str) -> bool {
    let component = |s: &str| {
        let bytes = s.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    if name.len() > 214 {
        return false;
    }
    match kind {
        Kind::Npm => {
            if let Some(rest) = name.strip_prefix('@') {
                rest.split_once('/').is_some_and(|(scope, name)| component(scope) && component(name))
            } else {
                component(name)
            }
        }
        Kind::Pypi | Kind::Crates | Kind::SwiftPm => component(name),
        Kind::Nuget => name.len() <= 100 && component(name) && !name.contains("..") && !name.ends_with('.'),
        Kind::Maven => name.split_once(':').is_some_and(|(group, artifact)| component(group) && component(artifact)),
    }
}

/// Byte range of a parsed one-based declaration, preserving its original LF or CRLF bytes.
pub fn source_range(text: &str, line: usize) -> Option<std::ops::Range<usize>> {
    let source = super::logical_lines(text).into_iter().find(|(n, _)| *n == line)?.1;
    let count = source.split('\n').count();
    let mut lines = text.split_inclusive('\n');
    let start = lines.by_ref().take(line.checked_sub(1)?).map(str::len).sum();
    let length: usize = lines.take(count).map(str::len).sum();
    Some(start..start + length)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn parses_both_declaration_forms_with_tracked_locations() {
        let manifest = super::super::parse_manifest_text(
            "[package]\nname = \"app\"\n[foreign.npm]\nexpress = \"^5.0.0\"\n\
             [foreign.maven]\nktor = { package = \"io.ktor:ktor-server-core-jvm\", version = \"3.4.0\", exclusions = [\"g:a\"], flag = false }\n",
            Path::new("carrot.toml"),
        ).unwrap();
        assert_eq!(manifest.foreign.len(), 2);
        assert_eq!(manifest.foreign[0].alias, "express");
        assert_eq!(manifest.foreign[0].line, 4);
        assert_eq!(manifest.foreign[1].package, "io.ktor:ktor-server-core-jvm");
        assert_eq!(manifest.foreign[1].list("exclusions"), ["g:a"]);
        assert_eq!(manifest.foreign[1].flag("flag"), Some(false));
    }

    #[test]
    fn refuses_ambiguous_names_and_path_like_coordinates() {
        for alias in ["std", "fn", "../foo", "a-b"] {
            assert!(parse(Kind::Npm, None, alias, "\"1.0.0\"", 1).is_err());
        }
        for invalid in [
            "{package=\"@foo/../../bar\",version=\"1\"}",
            "{package=\"a\",version=\"1\",version=\"2\"}",
            "{package=\"a\"}",
            "{version=\"1\\n2\"}",
        ] {
            assert!(parse(Kind::Npm, None, "bound", invalid, 1).is_err(), "{invalid}");
        }
    }

    #[test]
    fn aliases_cannot_hide_any_required_adapter() {
        let manifest = "[package]\nname = \"app\"\n[foreign.npm]\nfoo = \"1\"\n[foreign.pypi]\njson = \"1\"\n";
        let why = super::super::parse_manifest_text(manifest, Path::new("carrot.toml")).err().unwrap();
        assert!(why.contains("carrot.toml:6") && why.contains("shadows a generated runtime support package"));
    }

    #[test]
    fn native_helpers_are_not_eligible_for_wasm() {
        for kind in [Kind::Npm, Kind::Pypi, Kind::Crates, Kind::Maven, Kind::Nuget, Kind::SwiftPm] {
            assert!(kind.supports_target("x86_64-unknown-linux-gnu"));
            assert!(!kind.supports_target("wasm32-wasi"));
            assert_eq!(kind.supports_target("wasm32-unknown-unknown"), kind == Kind::Npm);
        }
    }

    #[test]
    fn target_foreign_tables_parse_validate_and_match_targets() {
        let manifest = super::super::parse_manifest_text(
            "[package]\nname = \"app\"\n\
             [target.linux.foreign.npm]\nexpress = \"^5.0.0\"\n\
             [target.unix.foreign.pypi]\nfastapi = { version = \"0.116.1\", python = \"3.12.16\" }\n\
             [target.windows.foreign.crates]\nitoa = \"^1.0\"\n\
             [target.browser.foreign.npm]\nescape = \"^5.0.0\"\n\
             [target.macos.foreign.maven]\nktor = { package = \"io.ktor:ktor-server-core-jvm\", version = \"3.2.3\" }\n",
            Path::new("carrot.toml"),
        )
        .unwrap();
        assert_eq!(manifest.foreign.len(), 5);
        assert_eq!(manifest.foreign[0].target, Some(Platform::Linux));
        assert!(manifest.foreign[0].active_on("x86_64-unknown-linux-gnu"));
        assert!(!manifest.foreign[0].active_on("x86_64-pc-windows-msvc"));
        assert!(!manifest.foreign[0].active_on("aarch64-apple-darwin"));

        assert_eq!(manifest.foreign[1].target, Some(Platform::Unix));
        assert!(manifest.foreign[1].active_on("x86_64-unknown-linux-gnu"));
        assert!(manifest.foreign[1].active_on("aarch64-apple-darwin"));
        assert!(!manifest.foreign[1].active_on("x86_64-pc-windows-msvc"));

        assert_eq!(manifest.foreign[2].target, Some(Platform::Windows));
        assert!(manifest.foreign[2].active_on("x86_64-pc-windows-msvc"));
        assert!(!manifest.foreign[2].active_on("x86_64-unknown-linux-gnu"));

        assert_eq!(manifest.foreign[3].target, Some(Platform::Browser));
        assert!(manifest.foreign[3].active_on("wasm32-unknown-unknown"));
        assert!(manifest.foreign[3].active_on("wasm32-browser"));
        assert!(!manifest.foreign[3].active_on("wasm32-wasi"));
        assert!(!manifest.foreign[3].active_on("x86_64-unknown-linux-gnu"));

        assert_eq!(manifest.foreign[4].target, Some(Platform::Macos));
        assert!(manifest.foreign[4].active_on("aarch64-apple-darwin"));
        assert!(!manifest.foreign[4].active_on("x86_64-unknown-linux-gnu"));

        assert_eq!(section_name(None, Kind::Npm), "foreign.npm");
        assert_eq!(section_name(Some(Platform::Unix), Kind::Pypi), "target.unix.foreign.pypi");

        for bad in [
            "[package]\nname = \"app\"\n[target.wasm.foreign.npm]\na = \"1\"\n",
            "[package]\nname = \"app\"\n[target.linux.foreign.gem]\na = \"1\"\n",
            "[package]\nname = \"app\"\n[target.linux.foreign]\na = \"1\"\n",
            "[package]\nname = \"app\"\n[foreign.npm]\na = \"1\"\n[target.linux.foreign.npm]\na = \"2\"\n",
        ] {
            assert!(super::super::parse_manifest_text(bad, Path::new("carrot.toml")).is_err(), "{bad}");
        }
    }
}
