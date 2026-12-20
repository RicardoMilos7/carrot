//! Cargo sparse-index and content-addressed archive access. This module does
//! not start Cargo, load native libraries, or execute package code.

use super::{archive, index};
use crate::foreign::{file_path_url, file_url_path};
use carrot_lsp::json::Json;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const OFFICIAL_INDEX: &str = "https://index.crates.io";
const MAX_INDEX: usize = 16 * 1024 * 1024;
const MAX_CONFIG: usize = 64 * 1024;
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

pub(super) struct Stage {
    pub path: PathBuf,
    committed: bool,
}

impl Stage {
    /// Isolate concurrent stages without following a pre-existing path.
    pub fn new(parent: &Path) -> Result<Self, String> {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        for _ in 0..8 {
            let path =
                parent.join(format!(".stage-{}-{}", std::process::id(), TEMP_ID.fetch_add(1, Ordering::Relaxed)));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path, committed: false }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("cannot stage {}: {e}", parent.display())),
            }
        }
        Err("cannot allocate unique Rust registry stage".into())
    }

    pub fn commit(mut self, dest: &Path) -> Result<(), String> {
        fs::rename(&self.path, dest).map_err(|e| format!("cannot publish {}: {e}", dest.display()))?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let dir = path.parent().ok_or("Rust registry cache path has no parent")?;
    let stage = Stage::new(dir)?;
    let temp = stage.path.join("payload");
    fs::write(&temp, bytes).map_err(|e| format!("cannot stage {}: {e}", path.display()))?;
    fs::rename(temp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn bounded_file(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let file = fs::symlink_metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !file.is_file() || file.len() > max as u64 {
        return Err(format!("invalid or oversized registry cache entry {}", path.display()));
    }
    let file = fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut buffer = Vec::new();
    file.take(max as u64 + 1).read_to_end(&mut buffer).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if buffer.len() > max {
        return Err(format!("oversized registry cache entry {}", path.display()));
    }
    Ok(buffer)
}

fn safe_location(url: &str) -> bool {
    if url.len() > 4096 || url.contains(['\\', '\r', '\n', '\0', '?', '#']) {
        return false;
    }
    if let Some(after) = url.strip_prefix("https://") {
        let authority = after.split('/').next().unwrap_or("");
        return !authority.is_empty()
            && !authority.contains('@')
            && url.is_ascii()
            && !url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace());
    }
    file_url_path(url).is_ok()
}

fn append_url(base: &str, relative: &str) -> String {
    let slash = if base.ends_with('/') { "" } else { "/" };
    format!("{base}{slash}{relative}")
}

fn remote(url: &str, max: usize) -> Result<Vec<u8>, String> {
    if !safe_location(url) || !url.starts_with("https://") {
        return Err("Rust registry downloads require a credential-free HTTPS URL".into());
    }
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "4",
            "--globoff",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "90",
            "--max-filesize",
        ])
        .arg(max.to_string())
        .arg("--url")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("cannot download {url}: {e}; install curl or use an offline cache"))?;
    let mut data = Vec::new();
    let result = child.stdout.take().expect("piped curl output").take(max as u64 + 1).read_to_end(&mut data);
    if result.is_err() || data.len() > max {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| format!("cannot wait for registry download {url}: {e}"))?;
    if data.len() > max {
        return Err(format!("Rust registry download exceeds its {max} byte limit: {url}"));
    }
    result.map_err(|e| format!("cannot read registry download {url}: {e}"))?;
    if !status.success() {
        return Err(format!("Rust registry download failed for {url} ({status})"));
    }
    Ok(data)
}

fn fetch(url: &str, max: usize, offline: bool) -> Result<Vec<u8>, String> {
    if !safe_location(url) {
        return Err(format!("unsupported Rust registry location `{url}`"));
    }
    if url.starts_with("file://") {
        return bounded_file(&file_url_path(url)?, max);
    }
    if offline {
        return Err(format!("Rust registry cache miss for {url} (offline)"));
    }
    remote(url, max)
}

pub(super) struct Registry {
    base: String,
    cache: PathBuf,
    offline: bool,
    download: Option<String>,
    prefer_cache: bool,
}

impl Registry {
    pub fn new(base: &str, cache: &Path, offline: bool, prefer_cache: bool) -> Result<Self, String> {
        let base = base.strip_prefix("sparse+").unwrap_or(base);
        let base = if base.starts_with("file://") {
            file_path_url(&file_url_path(base)?)?
        } else {
            base.trim_end_matches('/').to_string()
        };
        if !safe_location(&base) || base.split('/').any(|p| matches!(p, "." | "..")) {
            return Err("Rust registry must be a sparse HTTPS or absolute file:// index".into());
        }
        let cache = cache.join(carrot_sha256::hex(base.as_bytes()));
        Ok(Self { base, cache, offline, download: None, prefer_cache })
    }

    fn metadata(&self, relative: &str, max: usize) -> Result<String, String> {
        let path = self.cache.join("sparse").join(relative);
        let location = append_url(&self.base, relative);
        let cached = || bounded_file(&path, max);
        let data = if !location.starts_with("file://") && (self.offline || self.prefer_cache && path.exists()) {
            cached().map_err(|error| format!("Rust registry cache miss or invalid cache for {location}: {error}"))?
        } else {
            let data = fetch(&location, max, self.offline)?;
            // An invalid index never enters the UTF-8 cache; schema validation
            // is repeated by the typed reader on every use.
            std::str::from_utf8(&data).map_err(|_| "Rust registry metadata must be UTF-8")?;
            write_atomic(&path, &data)?;
            data
        };
        String::from_utf8(data).map_err(|_| "Rust registry metadata must be UTF-8".into())
    }

    pub fn releases(&self, name: &str) -> Result<Vec<index::Release>, String> {
        index::parse(&self.metadata(&index::path(name)?, MAX_INDEX)?, name)
    }

    pub fn archive_url(&mut self, release: &index::Release) -> Result<String, String> {
        let template = match &self.download {
            Some(template) => template,
            None => {
                let template = if self.base == OFFICIAL_INDEX {
                    "https://static.crates.io/crates/{crate}/{crate}-{version}.crate".to_string()
                } else {
                    let config = Json::parse(&self.metadata("config.json", MAX_CONFIG)?)?;
                    if config.get("auth-required").as_bool() == Some(true) {
                        return Err("authenticated Rust registries are not supported".into());
                    }
                    config.get("dl").as_str().ok_or("Rust registry config.json has no download URL")?.into()
                };
                self.download.insert(template)
            }
        };
        let index_file = index::path(&release.name)?;
        let lower_prefix = index_file.rsplit_once('/').expect("sparse index prefix").0;
        let mixed_prefix = match release.name.len() {
            1 | 2 => release.name.len().to_string(),
            3 => format!("3/{}", &release.name[..1]),
            _ => format!("{}/{}", &release.name[..2], &release.name[2..4]),
        };
        let version = release.version.to_string();
        let has_marker = template.contains('{');
        let url = if has_marker {
            template
                .replace("{crate}", &release.name)
                .replace("{version}", &version)
                .replace("{prefix}", &mixed_prefix)
                .replace("{lowerprefix}", lower_prefix)
                .replace("{sha256-checksum}", &release.checksum)
        } else {
            append_url(template, &format!("{}/{version}/download", release.name))
        };
        if !safe_location(&url)
            || url.contains(['{', '}'])
            || (self.base.starts_with("https://") && !url.starts_with("https://"))
        {
            return Err("Rust registry returned an unsupported archive URL".into());
        }
        Ok(url)
    }

    /// The archive is verified from bytes on every use, not the vendored
    /// directory or a cached checksum marker.
    pub fn verified(&self, url: &str, digest: &str) -> Result<(PathBuf, Vec<u8>), String> {
        let dest = self.cache.join("archives").join(format!("{digest}.crate"));
        if dest.exists() {
            let data = bounded_file(&dest, archive::MAX_ARCHIVE)?;
            if carrot_sha256::hex(&data) != digest {
                return Err(format!("cached .crate SHA-256 mismatch at {}", dest.display()));
            }
            return Ok((dest, data));
        }
        let data = fetch(url, archive::MAX_ARCHIVE, self.offline)?;
        if carrot_sha256::hex(&data) != digest {
            return Err(format!(".crate SHA-256 mismatch for {url}"));
        }
        write_atomic(&dest, &data)?;
        Ok((dest, data))
    }
}
