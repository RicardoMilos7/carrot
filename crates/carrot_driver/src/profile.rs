//! Named build profiles: the settings a build compiles with (`spec/profiles.md`, issue #339).
//!
//! Four profiles are built in: `dev` (the default of `build`, `run`, `check`, `fuzz`, and `debug`), `release`
//! (`--release`, `--profile release`), `test` (the default of `carrot test`, inheriting `dev`), and `bench` (the
//! default of `carrot bench`, inheriting `release`). A package may customize any of them in its `carrot.toml`, and
//! may define another profile that inherits one of them:
//!
//! ```toml
//! [profile.release]
//! opt-level = 3
//!
//! [profile.fast]
//! inherits = "release"
//! overflow-checks = true
//!
//! [profile.release.package.crypto]
//! overflow-checks = true
//! ```
//!
//! Only the entry package's tables are read; a dependency's `[profile...]` tables are ignored, as in Cargo. The
//! driver resolves the selected profile once, before the build, and every later stage reads the resolved value.

use crate::cli;
use crate::package;
use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

pub(crate) use carrot_codegen::OptLevel;

/// How a profile ends a panic. Carrot panics end the process (the runtime prints the message and exits), so
/// `abort` is the only strategy there is; `unwind` is rejected rather than silently accepted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PanicStrategy {
    #[default]
    Abort,
}

/// The most units a profile may ask for (`codegen-units`).
const MAX_CODEGEN_UNITS: usize = 256;

/// Per-package overrides of a profile (`[profile.<name>.package.<package>]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackageOverride {
    pub(crate) package: String,
    pub(crate) opt_level: Option<OptLevel>,
    pub(crate) overflow_checks: Option<bool>,
    pub(crate) debug_assertions: Option<bool>,
}

/// A resolved profile: every setting a build reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Profile {
    /// The profile's name, as `--profile` spells it: `dev`, `release`, `test`, `bench`, or a custom name.
    pub(crate) name: String,
    /// The directory component under `target/carrot/`: `debug` for `dev` and `test`, `release` for `release` and
    /// `bench`, and the profile's own name for a custom one.
    pub(crate) dir: String,
    pub(crate) opt_level: OptLevel,
    pub(crate) target_cpu: carrot_codegen::CpuBaseline,
    pub(crate) cold_units: bool,
    /// Split code generation into this many units instead of choosing by the program's size.
    pub(crate) codegen_units: Option<usize>,
    /// Effective browser stack override (including the unoptimized profile default), in the artifact key (WB10).
    pub(crate) wasm_stack_size: Option<u32>,
    /// Emit source-level debug information (`-g`) for this profile.
    pub(crate) debug: bool,
    /// Keep `debug_assert*` and the error trace frames.
    pub(crate) debug_assertions: bool,
    /// Panic on integer overflow (and on `MIN / -1`).
    pub(crate) overflow_checks: bool,
    pub(crate) panic: PanicStrategy,
    /// The per-package overrides, with the selected profile's values already filled in.
    pub(crate) packages: Vec<PackageOverride>,
}

impl Default for Profile {
    fn default() -> Profile {
        builtin("dev").expect("dev is a built-in profile")
    }
}

impl Profile {
    /// The `dev` profile: no optimization and no debug information; debug assertions and overflow checks on.
    pub(crate) fn dev() -> Profile {
        Profile::default()
    }

    /// The `release` profile: `-O2`, no debug info or assertions, and wrapping arithmetic.
    pub(crate) fn release() -> Profile {
        builtin("release").expect("release is a built-in profile")
    }

    /// Replaces the optimization level with a `-O` option's (`spec/profiles.md`, BP4). The overflow and assertion
    /// checks stay as the profile sets them: the level and the checks are independent (BP5).
    pub(crate) fn with_opt_level(mut self, level: Option<OptLevel>) -> Profile {
        if let Some(level) = level {
            self.opt_level = level;
        }
        self
    }

    /// The settings that change the generated code, as the build-script cache key spells them. Two profiles with
    /// the same settings share the key (so `dev` and `test` do not rerun a script for no reason).
    pub(crate) fn key(&self) -> String {
        let mut key = format!(
            "opt={};debug={};debug-assertions={};overflow-checks={};panic={}",
            self.opt_level.spelling(),
            self.debug,
            self.debug_assertions,
            self.overflow_checks,
            match self.panic {
                PanicStrategy::Abort => "abort",
            }
        );
        if self.target_cpu != carrot_codegen::CpuBaseline::GENERIC {
            key.push_str(";target-cpu=");
            key.push_str(&self.target_cpu.cache_key());
        }
        if self.cold_units {
            key.push_str(";cold-units=true");
        }
        if let Some(units) = self.codegen_units {
            key.push_str(&format!(";profile-codegen-units={units}"));
        }
        if let Some(bytes) = self.wasm_stack_size {
            key.push_str(&format!(";wasm-stack-size={bytes}"));
        }
        for over in &self.packages {
            if let Some(level) = over.opt_level {
                key.push_str(&format!(";package.{}.opt={}", over.package, level.spelling()));
            }
        }
        key
    }

    /// The overflow and debug-assertion settings that apply to `package`, falling back to the profile's.
    pub(crate) fn package_flags(&self, package: &str) -> (bool, bool) {
        match self.packages.iter().find(|over| over.package == package) {
            Some(over) => (
                over.overflow_checks.unwrap_or(self.overflow_checks),
                over.debug_assertions.unwrap_or(self.debug_assertions),
            ),
            None => (self.overflow_checks, self.debug_assertions),
        }
    }
}

/// A profile that cannot be resolved. A name the package does not define is a usage error; a malformed table is a
/// manifest error and is reported at its line.
#[derive(Debug)]
pub(crate) enum Failure {
    Usage(String),
    Manifest(String),
}

/// Parse the CLI spelling, not a quoted TOML string. Size levels never change overflow
/// checks or assertions: those belong to the independently resolved profile.
pub(crate) fn parse_opt_level(value: &str) -> Result<OptLevel, String> {
    let value = value.trim();
    match value {
        "s" => Some(OptLevel::Os),
        "z" => Some(OptLevel::Oz),
        _ => value.parse::<i64>().ok().and_then(OptLevel::from_number),
    }
    .ok_or_else(|| format!("`-O` needs an optimization level (0, 1, 2, 3, s, or z), got `{value}`"))
}

/// Records a `-O` option's level in `slot`. A second `-O` that names another level is a usage error, as
/// `--release` with another `--profile` is (BP4); the same level twice is accepted.
pub(crate) fn set_opt_level(slot: &mut Option<OptLevel>, level: OptLevel) -> Result<(), String> {
    match *slot {
        Some(previous) if previous != level => Err(format!(
            "`-O{}` conflicts with `-O{}`: give one optimization level",
            level.spelling(),
            previous.spelling()
        )),
        _ => {
            *slot = Some(level);
            Ok(())
        }
    }
}

/// Resolves the profile a command builds with, printing and returning the exit status when it cannot.
///
/// `requested` is `--profile` (or `--release`, which is `--profile release`); `default_name` is the command's
/// default (`dev`, `test`, or `bench`); `opt_level` is the `-O` option, which replaces the profile's level.
pub(crate) fn resolve_for_command(
    command: &str,
    target: &Path,
    requested: Option<&str>,
    default_name: &str,
    opt_level: Option<OptLevel>,
) -> Result<Profile, ExitCode> {
    match resolve(target, requested, default_name) {
        Ok(profile) => {
            if let Err(message) = profile.target_cpu.check(carrot_tir::target::current().arch) {
                return Err(cli::usage_error(command, &message));
            }
            // `build.profile` and `build.profile_name` report it (`spec/const-eval.md`, CE4a).
            carrot_tir::profile::set(&profile.name);
            Ok(profile.with_opt_level(opt_level))
        }
        Err(Failure::Usage(message)) => Err(cli::usage_error(command, &message)),
        Err(Failure::Manifest(message)) => {
            eprintln!("error: {message}");
            Err(ExitCode::from(1))
        }
    }
}

/// Resolves a profile from `target`'s `carrot.toml` (when it has one) and the built-in defaults.
pub(crate) fn resolve(target: &Path, requested: Option<&str>, default_name: &str) -> Result<Profile, Failure> {
    let (path, entries) = manifest_entries(target)?;
    let selected = requested.unwrap_or(default_name);
    let mut defs: HashMap<String, Vec<&package::ProfileEntry>> = HashMap::new();
    let mut defined: Vec<String> = Vec::new();
    for entry in &entries {
        let (name, _) = section_parts(&entry.section, entry.line, &path)?;
        match defs.entry(name) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                defined.push(slot.key().clone());
                slot.insert(vec![entry]);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => slot.get_mut().push(entry),
        }
    }
    if !is_builtin(selected) && !defs.contains_key(selected) {
        let mut known: Vec<&str> = BUILT_INS.to_vec();
        known.extend(defined.iter().map(String::as_str).filter(|name| !is_builtin(name)));
        known.sort_unstable();
        return Err(Failure::Usage(format!(
            "unknown profile `{selected}` (the profiles are {}; `[profile.{selected}]` in carrot.toml defines \
             another)",
            known.join(", ")
        )));
    }
    let mut cache: HashMap<String, Profile> = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    // Every table the manifest writes is validated, not only the selected one, so a typo in an unused profile is
    // reported instead of waiting for the build that selects it. The order is the file's, so the first error is
    // deterministic.
    for name in &defined {
        resolve_named(name, &defs, &path, &mut cache, &mut stack)?;
    }
    resolve_named(selected, &defs, &path, &mut cache, &mut stack)
}

/// The built-in profile names.
const BUILT_INS: [&str; 5] = ["dev", "release", "test", "bench", "profiling"];

fn is_builtin(name: &str) -> bool {
    BUILT_INS.contains(&name)
}

/// A built-in profile with its factory settings, before the package's table customizes it.
fn builtin(name: &str) -> Option<Profile> {
    let (opt_level, debug, debug_assertions, overflow_checks) = match name {
        // `debug` is off in `dev` too: `-g` remains how a build asks for debug information, and a profile that
        // wants it sets `debug = true` (`spec/profiles.md`, BP1).
        "dev" | "test" => (OptLevel::None, false, true, true),
        "release" | "bench" => (OptLevel::O2, false, false, false),
        "profiling" => (OptLevel::O2, true, false, false),
        _ => return None,
    };
    Some(Profile {
        name: name.to_string(),
        dir: dir_for(name).to_string(),
        opt_level,
        target_cpu: Default::default(),
        cold_units: false,
        codegen_units: None,
        wasm_stack_size: None,
        debug,
        debug_assertions,
        overflow_checks,
        panic: PanicStrategy::Abort,
        packages: Vec::new(),
    })
}

/// Unoptimized pure Carrot code can need much more stack than wasm-ld's 64 KiB default (#2332).
/// Leave optimized freestanding builds and every non-browser target unchanged. Store the effective
/// value in the resolved profile so linked artifacts and test verdicts cannot replay a smaller stack.
pub(crate) fn wasm_stack_size(requested: Option<u32>, browser: bool, level: OptLevel) -> Option<u32> {
    requested.or_else(|| (browser && level == OptLevel::None).then_some(1024 * 1024))
}

#[cfg(test)]
#[test]
fn browser_unoptimized_stack_is_larger_and_explicit_sizes_win() {
    assert_eq!(wasm_stack_size(None, true, OptLevel::None), Some(1024 * 1024));
    assert_eq!(wasm_stack_size(Some(131072), true, OptLevel::None), Some(131072));
    assert_eq!(wasm_stack_size(None, true, OptLevel::O2), None);
    assert_eq!(wasm_stack_size(None, false, OptLevel::None), None);
}

/// The directory under `target/carrot/` a profile writes to. `dev` and `test` share `debug`, `release` and
/// `bench` share `release`, and a custom profile gets its own name, as Cargo does.
fn dir_for(name: &str) -> &str {
    match name {
        "dev" | "test" => "debug",
        "release" | "bench" => "release",
        _ => name,
    }
}

/// The manifest path (for diagnostics) and its profile entries. A single-file target has no manifest.
fn manifest_entries(target: &Path) -> Result<(String, Vec<package::ProfileEntry>), Failure> {
    let manifest = target.join("carrot.toml");
    if !manifest.is_file() {
        return Ok((manifest.display().to_string(), Vec::new()));
    }
    // A workspace root declares profiles for its members and has no `[package]`, so only the profile tables are read.
    match package::manifest_profiles(&manifest) {
        Ok(profiles) => Ok((manifest.display().to_string(), profiles)),
        Err(message) => Err(Failure::Manifest(message)),
    }
}

/// `profile.<name>` or `profile.<name>.package.<package>`: the profile name and the package an override names.
fn section_parts(section: &str, line: usize, path: &str) -> Result<(String, Option<String>), Failure> {
    let parts: Vec<&str> = section.split('.').collect();
    let bad = || {
        Failure::Manifest(format!(
            "{path}:{line}: `[{section}]` is not a profile section (`[profile.<name>]` or `[profile.<name>.package.<package>]`)"
        ))
    };
    match parts.as_slice() {
        ["profile", name] => {
            check_name(name, line, path, section)?;
            Ok((name.to_string(), None))
        }
        ["profile", name, "package", package] => {
            check_name(name, line, path, section)?;
            if !package.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                || !package.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(Failure::Manifest(format!(
                    "{path}:{line}: `{package}` is not a package name in `[{section}]`"
                )));
            }
            Ok((name.to_string(), Some(package.to_string())))
        }
        _ => Err(bad()),
    }
}

fn check_name(name: &str, line: usize, path: &str, section: &str) -> Result<(), Failure> {
    let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if valid {
        Ok(())
    } else {
        Err(Failure::Manifest(format!("{path}:{line}: `{name}` is not a profile name in `[{section}]`")))
    }
}

/// Resolves one profile, inheriting its parent when it is custom, and caches the result.
fn resolve_named(
    name: &str,
    defs: &HashMap<String, Vec<&package::ProfileEntry>>,
    path: &str,
    cache: &mut HashMap<String, Profile>,
    stack: &mut Vec<String>,
) -> Result<Profile, Failure> {
    if let Some(profile) = cache.get(name) {
        return Ok(profile.clone());
    }
    if stack.iter().any(|open| open == name) {
        let chain: Vec<&str> = stack.iter().map(String::as_str).chain([name]).collect();
        return Err(Failure::Manifest(format!("{path}: a profile inheritance cycle: {}", chain.join(" -> "))));
    }
    let entries = defs.get(name).cloned().unwrap_or_default();
    let mut profile = match builtin(name) {
        Some(profile) => {
            if entries.iter().any(|entry| entry.key == "inherits") {
                let entry = entries.iter().find(|entry| entry.key == "inherits").expect("just found");
                return Err(Failure::Manifest(format!(
                    "{path}:{}: `{name}` is a built-in profile; it already has its parent and cannot inherit \
                     another",
                    entry.line
                )));
            }
            profile
        }
        None => {
            if !defs.contains_key(name) {
                return Err(Failure::Usage(format!("unknown profile `{name}`")));
            }
            let inherits = entries.iter().find(|entry| entry.key == "inherits");
            let Some(inherits) = inherits else {
                return Err(Failure::Manifest(format!(
                    "{path}: the profile `{name}` needs `inherits = \"dev\"` (or another profile)"
                )));
            };
            let parent = parse_string(&inherits.value)
                .map_err(|e| Failure::Manifest(format!("{path}:{}: {e}", inherits.line)))?;
            if !is_builtin(&parent) && !defs.contains_key(&parent) {
                return Err(Failure::Manifest(format!(
                    "{path}:{}: `{name}` inherits `{parent}`, which is not a profile",
                    inherits.line
                )));
            }
            stack.push(name.to_string());
            let mut profile = resolve_named(&parent, defs, path, cache, stack)?;
            stack.pop();
            profile.name = name.to_string();
            profile.dir = dir_for(name).to_string();
            profile
        }
    };
    for entry in &entries {
        if entry.key == "inherits" {
            if is_builtin(name) {
                // Reported above, before any other entry is read.
                unreachable!("a built-in profile's inherits was rejected");
            }
            continue;
        }
        let (_, package) = section_parts(&entry.section, entry.line, path)?;
        apply(&mut profile, entry, package.as_deref(), path)?;
    }
    cache.insert(name.to_string(), profile.clone());
    Ok(profile)
}

/// Applies one entry of a profile table, validating its key and value.
fn apply(
    profile: &mut Profile,
    entry: &package::ProfileEntry,
    package: Option<&str>,
    path: &str,
) -> Result<(), Failure> {
    let where_ = || format!("{path}:{}", entry.line);
    if let Some(package) = package {
        let over = match profile.packages.iter_mut().find(|over| over.package == package) {
            Some(over) => over,
            None => {
                profile.packages.push(PackageOverride {
                    package: package.to_string(),
                    opt_level: None,
                    overflow_checks: None,
                    debug_assertions: None,
                });
                profile.packages.last_mut().expect("just pushed")
            }
        };
        match entry.key.as_str() {
            "overflow-checks" | "debug-assertions" => {
                let value = parse_bool(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
                if entry.key == "overflow-checks" {
                    over.overflow_checks = Some(value);
                } else {
                    over.debug_assertions = Some(value);
                }
            }
            "opt-level" => over.opt_level = Some(manifest_level(&entry.value, &where_())?),
            other => {
                return Err(Failure::Manifest(format!(
                    "{}: `{other}` is a setting of the whole build or an unknown key; `[{}]` accepts `opt-level`, `overflow-checks` and `debug-assertions`",
                    where_(),
                    entry.section
                )));
            }
        }
        return Ok(());
    }
    match entry.key.as_str() {
        "inherits" => {}
        "cold-units" => {
            profile.cold_units =
                parse_bool(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
        }
        "codegen-units" => {
            let raw = entry.value.trim();
            let units = raw.parse().ok().filter(|n| (1..=MAX_CODEGEN_UNITS).contains(n)).ok_or_else(|| {
                Failure::Manifest(format!(
                    "{}: `codegen-units` is a number from 1 to {MAX_CODEGEN_UNITS}; got `{raw}`",
                    where_()
                ))
            })?;
            profile.codegen_units = Some(units);
        }
        "target-cpu" => {
            let value = parse_string(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
            profile.target_cpu = profile
                .target_cpu
                .with_processor(&value)
                .map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
        }
        "target-features" => {
            let value = parse_string(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
            profile.target_cpu = profile
                .target_cpu
                .with_features(&value)
                .map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
        }
        "opt-level" => {
            profile.opt_level = manifest_level(&entry.value, &where_())?;
        }
        "debug" => {
            profile.debug = parse_bool(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?
        }
        "debug-assertions" => {
            profile.debug_assertions =
                parse_bool(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?
        }
        "overflow-checks" => {
            profile.overflow_checks =
                parse_bool(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?
        }
        "panic" => {
            let value = parse_string(&entry.value).map_err(|e| Failure::Manifest(format!("{}: {e}", where_())))?;
            if value != "abort" {
                return Err(Failure::Manifest(format!(
                    "{}: `panic = \"{value}\"` is not supported: Carrot panics end the process, so the only \
                     strategy is `abort`",
                    where_()
                )));
            }
            profile.panic = PanicStrategy::Abort;
        }
        other => {
            return Err(Failure::Manifest(format!(
                "{}: `{other}` is not a profile setting (`opt-level`, `target-cpu`, `target-features`, `cold-units`, `codegen-units`, `debug`, \
                 `debug-assertions`, \
                 `overflow-checks`, `panic`)",
                where_()
            )));
        }
    }
    Ok(())
}

fn manifest_level(value: &str, location: &str) -> Result<OptLevel, Failure> {
    let raw = value.trim();
    match raw {
        "\"s\"" | "'s'" => Some(OptLevel::Os),
        "\"z\"" | "'z'" => Some(OptLevel::Oz),
        _ => raw.parse().ok().and_then(OptLevel::from_number),
    }
    .ok_or_else(|| Failure::Manifest(format!("{}: `opt-level` is 0, 1, 2, 3, \"s\", or \"z\"; got `{raw}`", location)))
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!("expected `true` or `false`, got `{other}`")),
    }
}

/// A `"..."` string with the `\"` and `\\` escapes.
fn parse_string(value: &str) -> Result<String, String> {
    let value = value.trim();
    if !(value.starts_with('"') && value.ends_with('"') && value.len() >= 2) {
        return Err(format!("expected a quoted string, got `{value}`"));
    }
    let mut out = String::new();
    let mut chars = value[1..value.len() - 1].chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => return Err(format!("unknown escape `\\{other}`")),
                None => return Err("a string ends with a backslash".to_string()),
            },
            other => out.push(other),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(section: &str, key: &str, value: &str, line: usize) -> package::ProfileEntry {
        package::ProfileEntry { section: section.to_string(), key: key.to_string(), value: value.to_string(), line }
    }

    #[test]
    fn cold_units_are_opt_in_and_part_of_the_profile_key() {
        let mut p = Profile::release();
        let base = p.key();
        assert!(!p.cold_units);
        apply(&mut p, &entry("profile.release", "cold-units", "true", 1), None, "carrot.toml").unwrap();
        assert!(p.cold_units);
        assert_ne!(p.key(), base);
        assert!(apply(&mut p, &entry("profile.release", "cold-units", "1", 1), None, "carrot.toml").is_err());
    }

    #[test]
    fn codegen_units_are_a_number_and_part_of_the_profile_key() {
        let mut p = Profile::release();
        let base = p.key();
        assert_eq!(p.codegen_units, None);
        apply(&mut p, &entry("profile.release", "codegen-units", "1", 1), None, "carrot.toml").unwrap();
        assert_eq!(p.codegen_units, Some(1));
        assert_ne!(p.key(), base);
        for bad in ["0", "257", "-1", "\"1\"", "true"] {
            assert!(apply(&mut p, &entry("profile.release", "codegen-units", bad, 1), None, "carrot.toml").is_err());
        }
        let over = entry("profile.release.package.a", "codegen-units", "1", 1);
        assert!(apply(&mut p, &over, Some("a"), "carrot.toml").is_err());
    }

    #[test]
    fn package_levels_are_independent_and_affect_the_build_key() {
        for raw in ["0", "1", "2", "3", "\"s\"", "\"z\""] {
            let mut profile = Profile::dev();
            let before = profile.key();
            apply(
                &mut profile,
                &entry("profile.dev.package.engine", "opt-level", raw, 1),
                Some("engine"),
                "carrot.toml",
            )
            .unwrap();
            assert_ne!(before, profile.key());
            assert_eq!(profile.opt_level, OptLevel::None);
            assert_eq!(profile.packages[0].opt_level, Some(manifest_level(raw, "test").unwrap()));
            assert_eq!(profile.package_flags("engine"), (true, true));
        }
    }

    #[test]
    fn the_builtins_have_the_documented_settings() {
        let dev = Profile::dev();
        assert_eq!(
            (dev.opt_level, dev.debug, dev.debug_assertions, dev.overflow_checks),
            (OptLevel::None, false, true, true)
        );
        let release = Profile::release();
        assert_eq!(
            (release.opt_level, release.debug, release.debug_assertions, release.overflow_checks),
            (OptLevel::O2, false, false, false)
        );
        assert_eq!(dev.key(), builtin("test").unwrap().key());
        assert_eq!(release.key(), builtin("bench").unwrap().key());
        assert_eq!((dev.dir.as_str(), release.dir.as_str()), ("debug", "release"));
    }

    #[test]
    fn a_custom_profile_inherits_and_overrides() {
        let entries = vec![
            entry("profile.fast", "inherits", "\"release\"", 2),
            entry("profile.fast", "overflow-checks", "true", 3),
            entry("profile.fast.package.crypto", "debug-assertions", "true", 6),
        ];
        let mut defs: HashMap<String, Vec<&package::ProfileEntry>> = HashMap::new();
        for entry in &entries {
            let name = entry.section.split('.').nth(1).unwrap();
            defs.entry(name.to_string()).or_default().push(entry);
        }
        let mut cache = HashMap::new();
        let profile = resolve_named("fast", &defs, "carrot.toml", &mut cache, &mut Vec::new()).unwrap();
        assert_eq!(
            (
                profile.name.as_str(),
                profile.dir.as_str(),
                profile.opt_level,
                profile.overflow_checks,
                profile.debug_assertions
            ),
            ("fast", "fast", OptLevel::O2, true, false)
        );
        assert_eq!(profile.package_flags("crypto"), (true, true));
        assert_eq!(profile.package_flags("other"), (true, false));
    }

    #[test]
    fn an_inheritance_cycle_is_reported() {
        let entries = vec![entry("profile.a", "inherits", "\"b\"", 1), entry("profile.b", "inherits", "\"a\"", 2)];
        let mut defs: HashMap<String, Vec<&package::ProfileEntry>> = HashMap::new();
        for entry in &entries {
            let name = entry.section.split('.').nth(1).unwrap();
            defs.entry(name.to_string()).or_default().push(entry);
        }
        let mut cache = HashMap::new();
        let error = resolve_named("a", &defs, "carrot.toml", &mut cache, &mut Vec::new()).unwrap_err();
        match error {
            Failure::Manifest(message) => assert!(message.contains("cycle"), "{message}"),
            Failure::Usage(message) => panic!("a cycle is not a usage error: {message}"),
        }
    }

    #[test]
    fn numeric_opt_levels_are_zero_to_three() {
        assert_eq!(OptLevel::from_number(0), Some(OptLevel::None));
        assert_eq!(OptLevel::from_number(3), Some(OptLevel::O3));
        assert_eq!(OptLevel::from_number(4), None);
        assert_eq!(OptLevel::O3.pipeline(), "default<O3>");
        assert!(!OptLevel::None.optimized());
    }

    #[test]
    fn cpu_baseline_is_an_inherited_whole_build_setting() {
        let mut profile = Profile::release();
        let portable_key = profile.key();
        let arm = entry("profile.arm-hosts", "target-cpu", "\"apple-m1\"", 3);
        apply(&mut profile, &arm, None, "carrot.toml").unwrap();
        assert_eq!(profile.target_cpu.spelling(), "apple-m1");
        assert_ne!(profile.key(), portable_key);
        assert!(apply(&mut profile, &arm, Some("std"), "carrot.toml").is_err());
        let host_guess = entry("profile.arm-hosts", "target-cpu", "\"native\"", 4);
        assert!(apply(&mut profile, &host_guess, None, "carrot.toml").is_err());
        let portable = entry("profile.arm-hosts", "target-cpu", "\"generic\"", 5);
        apply(&mut profile, &portable, None, "carrot.toml").unwrap();
        assert_eq!(profile.key(), portable_key);
    }

    #[test]
    fn isa_features_replace_inherited_additions_and_partition_artifacts() {
        let mut profile = Profile::release();
        let base = profile.key();
        let flags = entry("profile.release", "target-features", r#""+sha,sse4.1""#, 1);
        let cpu = entry("profile.release", "target-cpu", r#""x86-64-v2""#, 2);
        apply(&mut profile, &flags, None, "carrot.toml").unwrap();
        apply(&mut profile, &cpu, None, "carrot.toml").unwrap();
        let key = profile.key();
        let mut reverse = Profile::release();
        apply(&mut reverse, &cpu, None, "carrot.toml").unwrap();
        assert_ne!(reverse.key(), key);
        apply(&mut reverse, &flags, None, "carrot.toml").unwrap();
        assert_eq!(reverse.key(), key);
        assert!(apply(&mut profile, &flags, Some("std"), "carrot.toml").is_err());
        assert_ne!(base, key);
        let reset = entry("profile.release", "target-features", r#""""#, 3);
        apply(&mut profile, &reset, None, "carrot.toml").unwrap();
        assert_ne!(profile.key(), key);
        assert_eq!(profile.target_cpu.cache_key(), "x86-64-v2");
    }

    #[test]
    fn size_levels_select_separate_pipelines_and_cache_keys_without_changing_checks() {
        let mut keys = std::collections::HashSet::new();
        for (spelling, level) in [("s", OptLevel::Os), ("z", OptLevel::Oz), ("2", OptLevel::O2)] {
            let from_cli = parse_opt_level(spelling).unwrap();
            assert_eq!(from_cli, level);
            assert_eq!(level.pipeline(), "default<O2>");
            let mut profile = Profile::dev();
            let raw = if level == OptLevel::O2 { spelling.to_string() } else { format!("\"{spelling}\"") };
            apply(&mut profile, &entry("profile.dev", "opt-level", &raw, 1), None, "carrot.toml").unwrap();
            assert_eq!(profile, Profile::dev().with_opt_level(Some(level)));
            assert!(keys.insert(profile.key()));
        }
        for bad in ["s", "z", "\"2\"", "\"size\"", "\"Z\""] {
            assert!(
                apply(&mut Profile::dev(), &entry("profile.dev", "opt-level", bad, 1), None, "carrot.toml").is_err()
            );
        }
    }

    #[test]
    fn a_dash_o_option_names_a_level_and_replaces_only_the_level() {
        assert_eq!(parse_opt_level("2"), Ok(OptLevel::O2));
        assert_eq!(parse_opt_level(" 0 "), Ok(OptLevel::None));
        assert!(parse_opt_level("4").unwrap_err().contains("needs an optimization level"));
        assert!(parse_opt_level("x").unwrap_err().contains("got `x`"));

        let mut slot = None;
        set_opt_level(&mut slot, OptLevel::O1).unwrap();
        set_opt_level(&mut slot, OptLevel::O1).unwrap();
        let conflict = set_opt_level(&mut slot, OptLevel::O2).unwrap_err();
        assert_eq!(conflict, "`-O2` conflicts with `-O1`: give one optimization level");

        // The level changes; the checks and debug information stay as the profile sets them (BP5).
        let dev = Profile::dev().with_opt_level(Some(OptLevel::O3));
        assert_eq!(
            (dev.opt_level, dev.debug, dev.debug_assertions, dev.overflow_checks),
            (OptLevel::O3, false, true, true)
        );
        let release = Profile::release().with_opt_level(Some(OptLevel::None));
        assert_eq!(
            (release.opt_level, release.debug, release.debug_assertions, release.overflow_checks),
            (OptLevel::None, false, false, false)
        );
        assert_eq!(Profile::release().with_opt_level(None), Profile::release());
    }
}
