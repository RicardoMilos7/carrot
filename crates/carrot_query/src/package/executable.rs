//! The `[target.windows.executable]` tables (`spec/packages.md`, PKG64): what a Windows program is besides its code.

use super::{Platform, parse_bool, parse_string, suggestion_text};

/// The keys of a table, as the errors list them.
const KEYS: &[&str] =
    &["subsystem", "debug-console", "icon", "manifest", "description", "company", "product", "copyright"];

/// One key of `[target.windows.executable]`, or of `[target.windows.executable.<bin>]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The binary target the table names; `None` for every binary of the package.
    pub bin: Option<String>,
    pub value: Value,
    /// The manifest line, for the errors about the files the value names.
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// `subsystem = "windows"` is `true`.
    Windowed(bool),
    DebugConsole(bool),
    /// A path, relative to the manifest.
    Icon(String),
    /// A path, relative to the manifest.
    Manifest(String),
    Description(String),
    Company(String),
    Product(String),
    Copyright(String),
}

/// What the tables say about one binary: the package's table with the binary's own keys over it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Executable {
    pub windowed: bool,
    pub debug_console: bool,
    /// The path and the manifest line that names it.
    pub icon: Option<(String, usize)>,
    pub manifest: Option<(String, usize)>,
    pub description: Option<String>,
    pub company: Option<String>,
    pub product: Option<String>,
    pub copyright: Option<String>,
}

/// The tables of one manifest, in file order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    pub entries: Vec<Entry>,
    /// `[package] description`, which is the program's when no table gives one.
    pub package_description: Option<String>,
}

impl Tables {
    /// What applies to the binary `bin`; `None` when no table does, and the program is linked as it always was.
    pub fn of(&self, bin: &str) -> Option<Executable> {
        let mut entries: Vec<&Entry> =
            self.entries.iter().filter(|e| e.bin.as_deref().is_none_or(|name| name == bin)).collect();
        if entries.is_empty() {
            return None;
        }
        // The binary's own keys come last, wherever its table is.
        entries.sort_by_key(|e| e.bin.is_some());
        let mut out = Executable { description: self.package_description.clone(), ..Default::default() };
        for entry in entries {
            match entry.value.clone() {
                Value::Windowed(on) => out.windowed = on,
                Value::DebugConsole(on) => out.debug_console = on,
                Value::Icon(path) => out.icon = Some((path, entry.line)),
                Value::Manifest(path) => out.manifest = Some((path, entry.line)),
                Value::Description(text) => out.description = Some(text),
                Value::Company(text) => out.company = Some(text),
                Value::Product(text) => out.product = Some(text),
                Value::Copyright(text) => out.copyright = Some(text),
            }
        }
        Some(out)
    }

    /// Refuses a table for a binary the package does not have.
    pub(super) fn check_bins(&self, bins: &[&str]) -> Result<(), (usize, String)> {
        for entry in &self.entries {
            if let Some(name) = entry.bin.as_deref().filter(|name| !bins.contains(name)) {
                return Err((
                    entry.line,
                    format!(
                        "`[target.windows.executable.{name}]`: the package has no binary target `{name}`{}",
                        suggestion_text(name, bins)
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// The binary a `[target.<platform>.executable]` or `[target.<platform>.executable.<bin>]` header names. `None` for
/// every other section.
pub(super) fn parse_section(section: &str) -> Option<Result<Option<String>, String>> {
    let (platform, rest) = section.strip_prefix("target.")?.split_once('.')?;
    let bin = match rest.strip_prefix("executable")? {
        "" => None,
        bin => Some(bin.strip_prefix('.')?),
    };
    if platform != "windows" {
        return Some(Err(match Platform::parse(platform) {
            Ok(_) => format!("`[{section}]`: only `windows` has an `executable` table"),
            Err(error) => format!("`[{section}]`: {error}"),
        }));
    }
    match bin {
        Some(name) if !super::is_bin_name(name) => {
            Some(Err(format!("`[{section}]`: `{name}` is not a binary target name")))
        }
        _ => Some(Ok(bin.map(str::to_string))),
    }
}

pub(super) fn parse_value(section: &str, key: &str, value: &str) -> Result<Value, String> {
    if !KEYS.contains(&key) {
        return Err(format!(
            "unknown key `{key}` in `[{section}]`{}: the keys are {}",
            suggestion_text(key, KEYS),
            KEYS.join(", ")
        ));
    }
    if key == "debug-console" {
        return parse_bool(value).map(Value::DebugConsole).map_err(|e| format!("`{key}`: {e}"));
    }
    let text = parse_string(value).map_err(|e| format!("`{key}`: {e}"))?;
    if text.is_empty() || text.contains('\0') {
        return Err(format!("`{key}` must not be empty or contain a NUL character"));
    }
    Ok(match key {
        "subsystem" => match text.as_str() {
            "windows" => Value::Windowed(true),
            "console" => Value::Windowed(false),
            other => return Err(format!("`subsystem` is \"console\" or \"windows\", found \"{other}\"")),
        },
        "icon" => Value::Icon(text),
        "manifest" => Value::Manifest(text),
        "description" => Value::Description(text),
        "company" => Value::Company(text),
        "product" => Value::Product(text),
        _ => Value::Copyright(text),
    })
}

#[cfg(test)]
mod tests {
    use super::super::parse_manifest_text;
    use super::*;
    use std::path::Path;

    fn tables(text: &str) -> Result<Tables, String> {
        let text = format!("[package]\nname = \"app\"\ndescription = \"An app\"\n{text}");
        parse_manifest_text(&text, Path::new("carrot.toml")).map(|m| m.executable)
    }

    #[test]
    fn a_binary_has_the_packages_keys_under_its_own() {
        let tables = tables(
            "[target.windows.executable.app-cli]\nsubsystem = \"console\"\ndescription = \"The command\"\n\
             [target.windows.executable]\nsubsystem = \"windows\"\ndebug-console = true\nicon = \"a.ico\"\n",
        )
        .unwrap();
        let gui = tables.of("app").unwrap();
        assert!(gui.windowed && gui.debug_console);
        assert_eq!(gui.icon, Some(("a.ico".to_string(), 10)));
        assert_eq!(gui.description.as_deref(), Some("An app"));
        let cli = tables.of("app-cli").unwrap();
        assert!(!cli.windowed);
        assert_eq!(cli.description.as_deref(), Some("The command"));
        assert_eq!(cli.icon, gui.icon);
        assert!(tables.check_bins(&["app", "app-cli"]).is_ok());
        let (line, error) = tables.check_bins(&["app", "app-cl"]).unwrap_err();
        assert!(line == 5 && error.contains("did you mean `app-cl`"), "{line}: {error}");
    }

    #[test]
    fn a_manifest_without_a_table_changes_nothing() {
        assert_eq!(tables("").unwrap().of("app"), None);
        let other = tables("[target.windows.executable.tool]\nsubsystem = \"windows\"\n").unwrap();
        assert_eq!(other.of("app"), None);
        assert!(other.of("tool").unwrap().windowed);
    }

    #[test]
    fn a_bad_table_is_an_error_with_its_line() {
        for (text, expected) in [
            ("[target.linux.executable]\n", "carrot.toml:4: `[target.linux.executable]`: only `windows`"),
            ("[target.freebsd.executable]\n", "freebsd"),
            ("[target.windows.executable.a.b]\n", "`a.b` is not a binary target name"),
            ("[target.windows.executable]\nsubsystem = \"gui\"\n", "carrot.toml:5: `subsystem` is \"console\" or"),
            ("[target.windows.executable]\nicno = \"a.ico\"\n", "did you mean `icon`"),
            ("[target.windows.executable]\nicon = 3\n", "`icon`: expected a quoted string"),
            ("[target.windows.executable]\nicon = \"\"\n", "must not be empty"),
            ("[target.windows.executable]\ndebug-console = \"yes\"\n", "expected `true` or `false`"),
        ] {
            let error = tables(text).unwrap_err();
            assert!(error.contains(expected), "{text}: {error}");
        }
    }
}
