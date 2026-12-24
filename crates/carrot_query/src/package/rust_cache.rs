//! Offline editor view of a trusted native path-crate build (RI7). The reader is separate from build-time
//! registration: opening a document never invokes Cargo; building never mistakes a cached module for source.

use super::foreign_cache::{
    Binding, Issue, Origin, bounded_read, checked_file, matches_digest, relative, valid_digest,
};
use super::{ModuleFile, Workspace, source_path_text};
use crate::workspace::{lock_dir, package_out_dir};
use carrot_json::json::Json;
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

pub const RECEIPT: &str = "editor.json";
pub const KEY_VERSION: &str = "carrot-rust 2";
const INDEX_LIMIT: usize = 2 * 1024 * 1024;
const FILE_LIMIT: usize = 4 * 1024 * 1024;
const TOTAL_LIMIT: usize = 32 * 1024 * 1024;

/// On a native host attach only successful builds of crates declared by this graph. The CLI and the language
/// server resolve target directories identically, including a workspace member's package-specific output.
pub fn attach(workspace: &mut Workspace) {
    let meta = &mut workspace.foreign;
    let host = carrot_tir::target::Target::host().triple();
    let mut remaining = TOTAL_LIMIT;
    for package in &mut workspace.packages {
        let Some(dir) = &package.dir else { continue };
        if package.rust.crates.is_empty() {
            continue;
        }
        let debug = package_out_dir(dir, &package.name, "debug");
        let release = package_out_dir(dir, &package.name, "release");
        let manifest = bounded_read(dir, Path::new("carrot.toml"), INDEX_LIMIT).ok();
        let fingerprint =
            manifest.as_ref().map(|bytes| format!(" manifest={} target={host}", carrot_sha256::hex(bytes)));
        let target = carrot_tir::target::current().triple();
        meta.rust_inputs.insert(lock_dir(dir).unwrap_or_else(|_| dir.clone()).join("carrot.lock"));
        for (alias, declared) in &package.rust.crates {
            meta.aliases.entry(dir.clone()).or_default().insert(alias.clone());
            let work = Path::new("rust").join(alias);
            let public = Path::new("rust-src").join(format!("{alias}.ct"));
            for file in [work.join(RECEIPT), work.join("rust.key"), work.join("bindings.ct"), public.clone()] {
                meta.rust_inputs.insert(debug.join(&file));
                meta.rust_inputs.insert(release.join(&file));
            }
            let line = package.rust.declaration_lines.get(alias).copied().unwrap_or(1);
            let issue = |message: String| Issue {
                manifest: dir.join("carrot.toml"),
                line,
                alias: alias.clone(),
                code: "rust-binding-cache",
                message,
            };
            if target != host {
                meta.issues.push(issue(format!(
                    "Path Rust binding `{alias}` is native-only; the current target is `{target}`."
                )));
                continue;
            }
            let root = dir.join(declared);
            let root = if root.is_file() { root.parent().map(Path::to_path_buf).unwrap_or(root) } else { root };
            let (out, profile) = if debug.join(&work).is_dir() { (&debug, "debug") } else { (&release, "release") };
            let bound = package.rust.toolchain.as_deref().zip(fingerprint.as_deref()).and_then(|(pin, fingerprint)| {
                let identity = Identity { alias, root: &root, pin, profile, fingerprint };
                read_binding(out, &identity, remaining.min(FILE_LIMIT))
            });
            let Some(binding) = bound else {
                meta.issues.push(issue(format!(
                    "No verified path binding for `{alias}`. Run a trusted `carrot build` (debug) to generate bindings."
                )));
                continue;
            };
            if package.modules.iter().any(|m| m.path.first() == Some(alias))
                || package.deps.iter().any(|(n, _)| n == alias)
            {
                meta.issues.push(issue(format!("Path Rust binding `{alias}` conflicts with an existing module or dependency. Choose a different alias.")));
                continue;
            }
            remaining -= binding.source.len();
            meta.modules.insert(source_path_text(&binding.path), binding.origins);
            package.modules.push(ModuleFile {
                path: vec![binding.alias],
                file: binding.path,
                text: Some(Cow::Owned(binding.source)),
            });
        }
    }
}

struct Identity<'a> {
    alias: &'a str,
    root: &'a Path,
    pin: &'a str,
    profile: &'a str,
    fingerprint: &'a str,
}

fn read_binding(out: &Path, id: &Identity<'_>, limit: usize) -> Option<Binding> {
    let Identity { alias, root, pin, profile, fingerprint } = *id;
    let work = Path::new("rust").join(alias);
    let public = Path::new("rust-src").join(format!("{alias}.ct"));
    let receipt = bounded_read(out, &work.join(RECEIPT), INDEX_LIMIT).ok()?;
    let receipt = Json::parse_strict(std::str::from_utf8(&receipt).ok()?).ok()?;
    let key = bounded_read(out, &work.join("rust.key"), INDEX_LIMIT).ok()?;
    let crate_root = root.canonicalize().ok()?;
    if receipt.get("schema").as_u32() != Some(1) || !matches_digest(receipt.get("key_sha256"), &key) {
        return None;
    }
    // A shared target directory can contain a previous build of a different path crate or pinned toolchain.
    let mut header = std::str::from_utf8(&key).ok()?.lines();
    if header.next()? != KEY_VERSION
        || !header.next()?.ends_with(fingerprint)
        || header.next()? != format!("toolchain {pin}")
        || header.next()? != format!("profile {profile}")
        || header.next()? != format!("name {alias}")
        || !header.next()?.starts_with("package ")
        || Path::new(header.next()?.strip_prefix("dir ")?).canonicalize().ok()? != crate_root
    {
        return None;
    }
    let digest = receipt.get("module_sha256").as_str()?;
    let data = checked_file(out, &public, digest, limit).ok()?;
    if bounded_read(out, &work.join("bindings.ct"), limit).ok()? != data {
        return None;
    }
    let mut origins = BTreeMap::new();
    for entry in receipt.get("origins").as_array() {
        let item = entry.get("item").as_str();
        let file = entry.get("file").as_str().and_then(relative);
        let hash = entry.get("sha256").as_str().filter(|s| valid_digest(s));
        let line = entry.get("line").as_u32().filter(|&n| n > 0);
        let col = entry.get("column").as_u32().filter(|&n| n > 0);
        if let (Some(item), Some(file), Some(hash), Some(line), Some(col)) = (item, file, hash, line, col)
            && file.extension().is_some_and(|s| s == "rs")
        {
            origins.entry(item.to_owned()).or_insert_with(|| Origin::path_crate(&crate_root, file, hash, line, col));
        }
    }
    Some(Binding {
        alias: alias.to_owned(),
        path: out.join(public).canonicalize().ok()?,
        source: String::from_utf8(data).ok()?,
        origins,
    })
}
