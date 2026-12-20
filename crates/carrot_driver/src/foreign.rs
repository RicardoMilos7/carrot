//! Registry dependency preparation. Registry resolvers supply data and bindings, not build scripts.
//! Only the native Rust build path is granted permission to compile pinned Cargo dependencies.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use carrot_lsp::json::Json;
use carrot_query::package::foreign::{Dependency, Kind, OptionValue};

// Each provider owns just its resolver and generator, while the driver owns the durable lock and index.
mod crates;
mod maven;
mod npm;
mod pypi;

pub(super) struct Context<'a> {
    pub project: &'a Path,
    /// Stable content namespace for this declaration and target beneath the project cache.
    pub cache: &'a Path,
    pub target: &'a str,
    pub offline: bool,
    pub locked: bool,
    /// Pinned graph for this dependency and target. A nonempty graph may not silently change.
    pub previous: &'a [Artifact],
    /// Permits native compilation for an explicitly trusted project, not during checking or fetching.
    pub build: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct Artifact {
    pub package: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub dependencies: Vec<String>,
}

#[derive(Default)]
pub(super) struct Prepared {
    pub source: String,
    pub artifacts: Vec<Artifact>,
    pub origin: Option<String>,
    pub inputs: Vec<PathBuf>,
    pub link_libs: Vec<String>,
    pub browser: Option<PathBuf>,
}

pub(super) fn digest(bytes: &[u8]) -> String {
    carrot_sha256::hex(bytes)
}

pub(super) fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let path_error = |error: std::io::Error| format!("reading {}: {error}", path.display());
    let info = fs::symlink_metadata(path).map_err(path_error)?;
    if !info.is_file() || info.len() > limit as u64 {
        return Err(format!("{} is not a regular file within the size limit", path.display()));
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(path_error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(path_error)?;
    if data.len() > limit {
        return Err(format!("{} exceeds the size limit", path.display()));
    }
    Ok(data)
}
