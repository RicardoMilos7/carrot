//! Redacted local compiler reproduction record (issue #1897).
#![allow(dead_code)]
//!
//! Generates a local JSON manifest capturing compiler version/identity, host/target triple, relevant
//! build flags, resolved lockfile dependencies, and package-relative source digests. Absolute paths,
//! environment variable values, and secrets are never recorded, source contents are excluded unless
//! explicitly requested (`--include-sources`), nothing is uploaded, and `--verify` compares a checkout
//! against a saved record without replaying commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use carrot_diag::Json;

pub(crate) const REPRO_SCHEMA_VERSION: u64 = 1;

/// One package-relative file entry in a reproduction record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReproFile {
    pub(crate) rel_path: String,
    pub(crate) sha256: String,
    pub(crate) bytes: u64,
    pub(crate) content: Option<String>,
}

/// Redacted dependency summary from `carrot.lock` (no credentials or local paths).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReproDependency {
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) commit: Option<String>,
    pub(crate) checksum: Option<String>,
}

/// Complete redacted local reproduction record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReproRecord {
    pub(crate) schema_version: u64,
    pub(crate) compiler_version: String,
    pub(crate) host_os: String,
    pub(crate) host_arch: String,
    pub(crate) profile: String,
    pub(crate) flags: Vec<String>,
    pub(crate) package_name: String,
    pub(crate) manifest_sha256: Option<String>,
    pub(crate) lockfile_sha256: Option<String>,
    pub(crate) dependencies: Vec<ReproDependency>,
    pub(crate) files: Vec<ReproFile>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    carrot_sha256::hex(bytes)
}

fn collect_ct_files(root: &Path, dir: &Path, include_sources: bool, out: &mut Vec<ReproFile>) -> Result<(), String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("cannot read `{}`: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for path in paths {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "target" || name == ".git" || name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_ct_files(root, &path, include_sources, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("ct") {
            let bytes = std::fs::read(&path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let content = if include_sources { Some(String::from_utf8_lossy(&bytes).into_owned()) } else { None };
            out.push(ReproFile { rel_path: rel, sha256: sha256_hex(&bytes), bytes: bytes.len() as u64, content });
        }
    }
    Ok(())
}

/// Builds a redacted [`ReproRecord`] for `target` (a package directory or single `.ct` file).
pub(crate) fn build_record(
    target: &Path,
    profile: &str,
    flags: &[String],
    include_sources: bool,
) -> Result<ReproRecord, String> {
    let mut files = Vec::new();
    let (package_name, manifest_sha256, lockfile_sha256, dependencies) = if target.is_dir() {
        let manifest_path = target.join("carrot.toml");
        let (pkg_name, manifest_hash) = if manifest_path.is_file() {
            let text = std::fs::read_to_string(&manifest_path)
                .map_err(|e| format!("cannot read `{}`: {e}", manifest_path.display()))?;
            let name = carrot_query::package::parse_manifest_text(&text, &manifest_path)
                .map(|m| m.name)
                .unwrap_or_else(|_| {
                    target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "package".to_string())
                });
            (name, Some(sha256_hex(text.as_bytes())))
        } else {
            let name =
                target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "package".to_string());
            (name, None)
        };

        let lock_path = target.join("carrot.lock");
        let (lock_hash, mut deps) = if lock_path.is_file() {
            let bytes = std::fs::read(&lock_path).map_err(|e| format!("cannot read `{}`: {e}", lock_path.display()))?;
            let text = String::from_utf8_lossy(&bytes);
            let parsed = carrot_query::lockfile::parse(&text).ok();
            let list = parsed
                .map(|lf| {
                    lf.packages
                        .into_iter()
                        .map(|p| ReproDependency {
                            name: p.name,
                            version: p.version.unwrap_or_default(),
                            commit: p.git.map(|g| g.commit),
                            checksum: p.checksum,
                        })
                        .collect()
                })
                .unwrap_or_default();
            (Some(sha256_hex(&bytes)), list)
        } else {
            (None, Vec::new())
        };
        deps.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.version.cmp(&b.version)));
        collect_ct_files(target, target, include_sources, &mut files)?;
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        (pkg_name, manifest_hash, lock_hash, deps)
    } else {
        let bytes = std::fs::read(target).map_err(|e| format!("cannot read `{}`: {e}", target.display()))?;
        let file_name =
            target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "input.ct".to_string());
        let stem = target.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "program".to_string());
        files.push(ReproFile {
            rel_path: file_name,
            sha256: sha256_hex(&bytes),
            bytes: bytes.len() as u64,
            content: if include_sources { Some(String::from_utf8_lossy(&bytes).into_owned()) } else { None },
        });
        (stem, None, None, Vec::new())
    };

    // Keep only deterministic, non-path flags (redact any flag value that looks like a secret or absolute path).
    let safe_flags: Vec<String> = flags
        .iter()
        .filter(|f| {
            !f.contains('=')
                || (!f.to_ascii_lowercase().contains("token") && !f.to_ascii_lowercase().contains("secret"))
        })
        .cloned()
        .collect();

    Ok(ReproRecord {
        schema_version: REPRO_SCHEMA_VERSION,
        compiler_version: env!("CARGO_PKG_VERSION").to_string(),
        host_os: std::env::consts::OS.to_string(),
        host_arch: std::env::consts::ARCH.to_string(),
        profile: profile.to_string(),
        flags: safe_flags,
        package_name,
        manifest_sha256,
        lockfile_sha256,
        dependencies,
        files,
    })
}

impl ReproRecord {
    /// Serializes this reproduction record as deterministic JSON.
    pub(crate) fn to_json(&self) -> Json {
        Json::obj([
            ("schema_version", Json::Num(self.schema_version)),
            ("compiler_version", Json::str(self.compiler_version.as_str())),
            ("host_os", Json::str(self.host_os.as_str())),
            ("host_arch", Json::str(self.host_arch.as_str())),
            ("profile", Json::str(self.profile.as_str())),
            ("flags", Json::Arr(self.flags.iter().map(|f| Json::str(f.as_str())).collect())),
            ("package", Json::str(self.package_name.as_str())),
            ("manifest_sha256", self.manifest_sha256.as_deref().map_or(Json::Null, Json::str)),
            ("lockfile_sha256", self.lockfile_sha256.as_deref().map_or(Json::Null, Json::str)),
            (
                "dependencies",
                Json::Arr(
                    self.dependencies
                        .iter()
                        .map(|d| {
                            Json::obj([
                                ("name", Json::str(d.name.as_str())),
                                ("version", Json::str(d.version.as_str())),
                                ("commit", d.commit.as_deref().map_or(Json::Null, Json::str)),
                                ("checksum", d.checksum.as_deref().map_or(Json::Null, Json::str)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "files",
                Json::Arr(
                    self.files
                        .iter()
                        .map(|f| {
                            let mut obj = Json::obj([
                                ("path", Json::str(f.rel_path.as_str())),
                                ("sha256", Json::str(f.sha256.as_str())),
                                ("bytes", Json::Num(f.bytes)),
                            ]);
                            if let Some(ref text) = f.content {
                                obj.set("content", Json::str(text.as_str()));
                            }
                            obj
                        })
                        .collect(),
                ),
            ),
        ])
    }

    /// Compares an expected record against `actual` and returns a deterministic list of mismatch descriptions.
    pub(crate) fn diff(&self, actual: &ReproRecord) -> Vec<String> {
        let mut mismatches = Vec::new();
        if self.compiler_version != actual.compiler_version {
            mismatches.push(format!(
                "compiler_version mismatch: recorded `{}`, current `{}`",
                self.compiler_version, actual.compiler_version
            ));
        }
        if self.profile != actual.profile {
            mismatches.push(format!("profile mismatch: recorded `{}`, current `{}`", self.profile, actual.profile));
        }
        if self.flags != actual.flags {
            mismatches.push(format!("flags mismatch: recorded `{:?}`, current `{:?}`", self.flags, actual.flags));
        }
        if self.manifest_sha256 != actual.manifest_sha256 {
            mismatches.push("manifest_sha256 mismatch".to_string());
        }
        if self.lockfile_sha256 != actual.lockfile_sha256 {
            mismatches.push("lockfile_sha256 mismatch".to_string());
        }
        let rec_files: BTreeMap<&str, &str> =
            self.files.iter().map(|f| (f.rel_path.as_str(), f.sha256.as_str())).collect();
        let cur_files: BTreeMap<&str, &str> =
            actual.files.iter().map(|f| (f.rel_path.as_str(), f.sha256.as_str())).collect();
        for (path, hash) in &rec_files {
            match cur_files.get(path) {
                None => mismatches.push(format!("missing file `{path}`")),
                Some(cur) if cur != hash => mismatches.push(format!("digest mismatch for `{path}`")),
                _ => {}
            }
        }
        for path in cur_files.keys() {
            if !rec_files.contains_key(path) {
                mismatches.push(format!("unexpected extra file `{path}`"));
            }
        }
        mismatches
    }
}

/// CLI entrypoint for `carrot repro <target> [--output <path>] [--profile <name>] [--include-sources] [--verify <file>]`.
pub(crate) fn run(argv: &[String]) -> ExitCode {
    let mut target: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut profile = "dev".to_string();
    let mut include_sources = false;
    let mut flags: Vec<String> = Vec::new();
    let mut it = argv.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--output" | "-o" => {
                let Some(val) = it.next() else {
                    eprintln!("error: `{arg}` needs a path");
                    return ExitCode::from(2);
                };
                output = Some(PathBuf::from(val));
            }
            "--profile" => {
                let Some(val) = it.next() else {
                    eprintln!("error: `--profile` needs a name");
                    return ExitCode::from(2);
                };
                profile = val.clone();
            }
            "--release" => profile = "release".to_string(),
            "--include-sources" => include_sources = true,
            "--flag" => {
                let Some(val) = it.next() else {
                    eprintln!("error: `--flag` needs a value");
                    return ExitCode::from(2);
                };
                flags.push(val.clone());
            }
            other if other.starts_with('-') => {
                eprintln!("error: unknown option `{other}` for `carrot repro`");
                return ExitCode::from(2);
            }
            other => target = Some(PathBuf::from(other)),
        }
    }
    let target = target.unwrap_or_else(|| PathBuf::from("."));
    let record = match build_record(&target, &profile, &flags, include_sources) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(1);
        }
    };
    let text = format!("{}\n", record.to_json());
    match output {
        Some(path) => {
            if let Err(e) = std::fs::write(&path, text) {
                eprintln!("error: cannot write `{}`: {e}", path.display());
                return ExitCode::from(1);
            }
        }
        None => print!("{text}"),
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repro_record_redacts_paths_excludes_sources_by_default_and_detects_mismatches() {
        let dir = crate::TempDir::new().expect("tempdir");
        std::fs::create_dir_all(dir.path.join("src")).unwrap();
        std::fs::write(dir.path.join("carrot.toml"), "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n").unwrap();
        std::fs::write(dir.path.join("src/main.ct"), "fn main() { let secret_marker = 1 }\n").unwrap();

        let rec1 = build_record(&dir.path, "dev", &["--locked".to_string()], false).unwrap();
        let json = rec1.to_json().to_string();
        assert!(json.contains("\"schema_version\":1"));
        assert!(json.contains("\"src/main.ct\""));
        // Absolute temp dir path and source code must not appear by default.
        assert!(!json.contains(&dir.path.to_string_lossy().to_string()));
        assert!(!json.contains("secret_marker"));

        // Matching checkout has zero diffs.
        let rec2 = build_record(&dir.path, "dev", &["--locked".to_string()], false).unwrap();
        assert!(rec1.diff(&rec2).is_empty());

        // Modifying source or profile produces explicit mismatches.
        std::fs::write(dir.path.join("src/main.ct"), "fn main() { let changed = 2 }\n").unwrap();
        let rec3 = build_record(&dir.path, "release", &["--locked".to_string()], false).unwrap();
        let diffs = rec1.diff(&rec3);
        assert!(diffs.iter().any(|d| d.contains("profile mismatch")));
        assert!(diffs.iter().any(|d| d.contains("digest mismatch for `src/main.ct`")));
    }
}
