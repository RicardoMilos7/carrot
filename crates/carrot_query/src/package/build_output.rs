//! Build-script output already produced by the command line (`spec/build-scripts.md`, BS4-BS5). An editor loads the
//! generated modules from a successful run's output directory without running `build.ct`; a missing, failed, or stale
//! output is ignored until the next trusted build writes a matching `build.key`.

use super::metadata::MODULE as METADATA_MODULE;
use super::{ModuleFile, PackageFiles, Workspace, discover_modules_under, source_path_text};
use crate::workspace::{lock_dir, package_out_dir};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The name of a package's build script, next to its `carrot.toml`.
pub const BUILD_SCRIPT: &str = "build.ct";
/// Where the script writes the list of files it read besides its own source.
pub const INPUTS_FILE: &str = "inputs";
/// The output file recording a successful script run and the content hash of everything it read and wrote.
pub const KEY_FILE: &str = "build.key";
/// The format version of the build cache key; a change invalidates every stored key.
pub const KEY_VERSION: &str = "carrot-build 1";

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Paths and modules an editor should watch/probe for build-script output changes.
#[derive(Clone, Debug, Default)]
pub struct Attached {
    /// Every input whose metadata change can alter the generated module set: scripts, target config files, build
    /// keys, and the current output files/directories.
    pub inputs: BTreeSet<PathBuf>,
    /// Candidate output source roots (`debug` and `release`) whose files belong to build-script output.
    pub output_dirs: Vec<PathBuf>,
    /// The generated module files that were attached, as source path text.
    pub modules: BTreeSet<String>,
}

impl Attached {
    /// Whether `path` is one of the watched inputs or a file under an attached generated source root.
    pub fn owns(&self, path: &str) -> bool {
        if self.inputs.iter().any(|input| source_path_text(input) == path) {
            return true;
        }
        let path = Path::new(path);
        self.output_dirs.iter().any(|dir| path.starts_with(Path::new(&source_path_text(dir))))
    }
}

/// Attaches generated modules from the latest valid build-script output of each package that has a `build.ct`,
/// preferring a valid debug build and falling back to release, matching the editor view of Rust path bindings.
pub fn attach(workspace: &mut Workspace) -> Attached {
    let entry = workspace.entry_package;
    let allow = workspace.packages.get(entry).map(|p| p.build_allow.clone()).unwrap_or_default();
    let mut attached = Attached::default();
    for index in 0..workspace.packages.len() {
        let package = &mut workspace.packages[index];
        let Some(dir) = package.dir.clone() else { continue };
        let script = dir.join(BUILD_SCRIPT);
        if !script.is_file() || (index != entry && !allow.iter().any(|name| name == &package.name)) {
            continue;
        }
        let workspace_root = lock_dir(&dir).unwrap_or_else(|_| dir.clone());
        attached.inputs.extend(crate::config::target_dir_config_paths(&dir, &workspace_root));
        attached.inputs.insert(script);
        let mut selected = false;
        for profile in ["debug", "release"] {
            let out = package_out_dir(&dir, &package.name, profile);
            let out_src = out.join("src");
            let key = out.join(KEY_FILE);
            attached.inputs.insert(key.clone());
            attached.inputs.insert(out_src.clone());
            attached.output_dirs.push(out_src.clone());
            let mut files = Vec::new();
            if out_src.is_dir() {
                let _ = walk_files(&out_src, &out_src, &mut files);
                files.sort();
                for (_, full) in &files {
                    attached.inputs.insert(full.clone());
                }
            }
            if selected {
                continue;
            }
            let Some(mut generated) = valid_generated(&dir, &out_src, &key) else { continue };
            if conflicts(package, &generated) {
                continue;
            }
            package.prepare_generated_metadata(&mut generated);
            for module in &generated {
                attached.modules.insert(source_path_text(&module.file));
            }
            package.modules.extend(generated);
            if package.root_module.is_none() {
                package.root_module = package
                    .modules
                    .iter()
                    .position(|m| m.path.len() == 1 && m.path[0] == package.name)
                    .or_else(|| package.modules.iter().position(|m| m.path.len() == 1 && m.path[0] == "lib"));
            }
            selected = true;
        }
    }
    attached
}

/// The generated modules of `out_src` when its build key is current, records every output, and all declared inputs
/// and outputs still match their content hashes. A failed or interrupted run never writes a fresh key (BS5).
fn valid_generated(dir: &Path, out_src: &Path, key: &Path) -> Option<Vec<ModuleFile>> {
    let key_text = std::fs::read_to_string(key).ok()?;
    let script = std::fs::read(dir.join(BUILD_SCRIPT)).ok()?;
    let manifest = std::fs::read(dir.join("carrot.toml")).ok()?;
    let mut lines = key_text.lines();
    if lines.next()? != KEY_VERSION {
        return None;
    }
    if !lines.next()?.starts_with("compiler ") || !lines.next()?.starts_with("profile ") {
        return None;
    }
    if lines.next()? != format!("target {}", carrot_tir::target::current().triple()) {
        return None;
    }
    if lines.next()? != format!("script {:016x}", hash_bytes(&script)) {
        return None;
    }
    if lines.next()? != format!("manifest {:016x}", hash_bytes(&manifest)) {
        return None;
    }
    let mut outputs: BTreeMap<String, String> = BTreeMap::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix("input ") {
            let (hash, path) = rest.split_once(' ')?;
            if !valid_hash(hash) {
                return None;
            }
            let full = resolve_path(dir, path);
            if format!("{:016x}", hash_path(&full)?) != hash {
                return None;
            }
        } else {
            let rest = line.strip_prefix("output ")?;
            let (hash, path) = rest.split_once(' ')?;
            if !valid_hash(hash)
                || !valid_relative(path)
                || outputs.insert(path.to_string(), hash.to_string()).is_some()
            {
                return None;
            }
        }
    }
    if !out_src.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    walk_files(out_src, out_src, &mut files).ok()?;
    files.sort();
    if files.len() != outputs.len() {
        return None;
    }
    for (relative, full) in &files {
        let expected = outputs.get(relative)?;
        if format!("{:016x}", hash_file(full)?) != *expected {
            return None;
        }
    }
    discover_modules_under(out_src).ok()
}

fn conflicts(package: &PackageFiles, generated: &[ModuleFile]) -> bool {
    let metadata = package.uses_manifest_version();
    generated.iter().any(|module| {
        if metadata && module.path == [METADATA_MODULE] {
            return false;
        }
        package.modules.iter().any(|existing| existing.path == module.path)
    })
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && !path.contains('\\')
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

/// A path from a build key or input list: relative paths are relative to the package directory.
pub fn resolve_path(package_dir: &Path, path: &str) -> PathBuf {
    let path = Path::new(path);
    if path.is_absolute() { path.to_path_buf() } else { package_dir.join(path) }
}

/// Every generated file under `root`, as `(path relative with `/`, full path)`.
pub fn walk_files(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            walk_files(root, &path, files)?;
        } else if path.is_file() {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            let mut shown = String::new();
            for component in relative.components() {
                if !shown.is_empty() {
                    shown.push('/');
                }
                shown.push_str(&component.as_os_str().to_string_lossy());
            }
            files.push((shown, path));
        }
    }
    Ok(())
}

pub fn hash_file(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    Some(hash_bytes(&bytes))
}

/// A declared input's content hash: a file's bytes, or for a directory every file under it. A directory hash covers
/// each file's relative path and contents in sorted order.
pub fn hash_path(path: &Path) -> Option<u64> {
    if !path.is_dir() {
        return hash_file(path);
    }
    let mut files = Vec::new();
    walk_files(path, path, &mut files).ok()?;
    files.sort();
    let mut hash = fnv_update(FNV_OFFSET, b"directory");
    for (relative, full) in files {
        hash = fnv_update(hash, relative.as_bytes());
        hash = fnv_update(hash, &[0]);
        let bytes = std::fs::read(full).ok()?;
        hash = fnv_update(hash, &bytes);
        hash = fnv_update(hash, &[0xff]);
    }
    Some(hash)
}

fn fnv_update(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

/// FNV-1a, 64-bit. Keys record content, not modification times, so touching a file does not change a hash.
pub fn hash_bytes(bytes: &[u8]) -> u64 {
    fnv_update(FNV_OFFSET, bytes)
}
