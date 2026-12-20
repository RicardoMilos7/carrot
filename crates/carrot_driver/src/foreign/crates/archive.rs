//! Strict one-member gzip/tar decoder for Cargo directory sources. Package
//! code, links, special files, and tar metadata are never executed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

pub(super) const MAX_ARCHIVE: usize = 32 * 1024 * 1024;
const MAX_TAR: usize = 128 * 1024 * 1024;
const MAX_FILES: usize = 16_384;
const BLOCK: usize = 512;

fn c_string(bytes: &[u8]) -> Result<&str, String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).map_err(|_| "archive field is not UTF-8".into())
}

fn octal(bytes: &[u8]) -> Result<usize, String> {
    let digits = c_string(bytes)?.trim();
    if digits.is_empty() {
        return Ok(0);
    }
    usize::from_str_radix(digits, 8).map_err(|_| "invalid or oversized tar field".into())
}

fn gzip(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if data.len() < 18 || data[..3] != [31, 139, 8] || data[3] & 0xe0 != 0 {
        return Err("invalid .crate gzip header".into());
    }
    let footer = data.len() - 8;
    let flags = data[3];
    let mut start = 10;
    if flags & 4 != 0 {
        let extra = data.get(start..start + 2).ok_or("truncated .crate gzip extra length")?;
        start += 2 + u16::from_le_bytes(extra.try_into().unwrap()) as usize;
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            let suffix = data.get(start..footer).ok_or("truncated .crate gzip metadata")?;
            start += 1 + suffix.iter().position(|b| *b == 0).ok_or("unterminated .crate gzip metadata")?;
        }
    }
    if flags & 2 != 0 {
        let stored = data.get(start..start + 2).ok_or("truncated .crate gzip header CRC")?;
        if crc32fast::hash(&data[..start]) as u16 != u16::from_le_bytes(stored.try_into().unwrap()) {
            return Err(".crate gzip header CRC mismatch".into());
        }
        start += 2;
    }
    let body = data.get(start..footer).ok_or("truncated .crate gzip body")?;
    let size = u32::from_le_bytes(data[footer + 4..].try_into().unwrap()) as usize;
    if size > MAX_TAR.min(limit) {
        return Err(".crate exceeds the expanded size limit".into());
    }
    let mut output = vec![0; size];
    // Require consumption of exactly one deflate stream. The convenience API
    // accepts trailing bytes; those could hide a second gzip member.
    let mut decoder = miniz_oxide::inflate::core::DecompressorOxide::new();
    let (status, used, written) = miniz_oxide::inflate::core::decompress(
        &mut decoder,
        body,
        &mut output,
        0,
        miniz_oxide::inflate::core::inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    if status != miniz_oxide::inflate::TINFLStatus::Done || used != body.len() || written != size {
        return Err("invalid or oversized .crate gzip data".into());
    }
    if crc32fast::hash(&output) != u32::from_le_bytes(data[footer..footer + 4].try_into().unwrap()) {
        return Err(".crate gzip data CRC mismatch".into());
    }
    Ok(output)
}

fn allowed_component(component: &str) -> bool {
    if matches!(component, "" | "." | "..")
        || component.starts_with(' ')
        || component.ends_with(['.', ' '])
        || component.chars().any(|c| c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*'))
    {
        return false;
    }
    // A project lock must be portable; reject devices before any file open
    // (CON.txt and COM1.log also name devices on Windows).
    let device = component.split('.').next().unwrap_or("").to_ascii_uppercase();
    !(matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            device.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            })
        }))
}

fn relative<'a>(name: &'a str, root: &str) -> Result<Option<&'a str>, String> {
    if name.len() > 4096 {
        return Err(".crate entry path is too long".into());
    }
    let name = name.trim_end_matches('/');
    if name == root {
        return Ok(None);
    }
    let remainder = name
        .strip_prefix(root)
        .and_then(|suffix| suffix.strip_prefix('/'))
        .ok_or_else(|| format!(".crate file `{name}` is outside the expected package directory"))?;
    if remainder.split('/').count() > 32 || !remainder.split('/').all(allowed_component) {
        return Err(format!("invalid .crate entry path `{name}`"));
    }
    if remainder.eq_ignore_ascii_case(".cargo-checksum.json") {
        return Err(".crate attempts to supply generated Cargo checksum metadata".into());
    }
    Ok(Some(remainder))
}

fn pax(data: &[u8], pending: &mut Option<String>) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|_| "non-UTF-8 PAX metadata")?;
    let mut start = 0;
    while start < text.len() {
        let rest = &text[start..];
        let split = rest.find(' ').ok_or("invalid PAX record length")?;
        let len = rest[..split].parse::<usize>().map_err(|_| "invalid PAX record length")?;
        let end = start.checked_add(len).filter(|end| *end <= text.len()).ok_or("oversized PAX metadata")?;
        let record = text.get(start + split + 1..end).ok_or("invalid PAX record boundary")?;
        let (key, value) = record.strip_suffix('\n').and_then(|r| r.split_once('=')).ok_or("invalid PAX record")?;
        match key {
            "path" if pending.is_none() => *pending = Some(value.to_string()),
            "mtime" | "atime" | "ctime" | "uid" | "gid" | "uname" | "gname" | "comment" => {}
            _ => return Err(format!("unsupported .crate PAX field `{key}`")),
        }
        start = end;
    }
    Ok(())
}

fn entries<'a>(data: &'a [u8], root: &str) -> Result<BTreeMap<String, &'a [u8]>, String> {
    let mut output = BTreeMap::new();
    let mut explicit = BTreeSet::new();
    let mut paths = BTreeMap::<String, (String, bool)>::new();
    let mut offset = 0;
    let mut pending = None;
    let mut metadata = false;
    for _ in 0..MAX_FILES {
        let header = data.get(offset..offset + BLOCK).ok_or("missing .crate tar end-of-archive")?;
        if header.iter().all(|&b| b == 0) {
            let tail = &data[offset..];
            if metadata || tail.len() < 2 * BLOCK || tail.iter().any(|&b| b != 0) {
                return Err("invalid .crate tar end-of-archive".into());
            }
            if !output.contains_key("Cargo.toml") {
                return Err(".crate has no Cargo.toml at its package root".into());
            }
            return Ok(output);
        }
        let checksum: usize =
            header[..148].iter().chain(&header[156..]).map(|b| usize::from(*b)).sum::<usize>() + 8 * 32;
        if octal(&header[148..156])? != checksum {
            return Err(".crate tar header checksum mismatch".into());
        }
        let size = octal(&header[124..136])?;
        let start = offset + BLOCK;
        let end = start.checked_add(size).ok_or(".crate entry size overflow")?;
        let body = data.get(start..end).ok_or("truncated .crate tar entry")?;
        offset = end.checked_add((BLOCK - size % BLOCK) % BLOCK).ok_or(".crate tar padding overflow")?;

        let kind = header[156];
        let name = c_string(&header[..100])?;
        match kind {
            b'x' if !metadata && size <= 64 * 1024 => {
                pax(body, &mut pending)?;
                metadata = true;
                continue;
            }
            b'L' if !metadata && size <= 4096 => {
                let name = c_string(body)?;
                if name.is_empty() {
                    return Err("empty GNU .crate long path".into());
                }
                pending = Some(name.to_string());
                metadata = true;
                continue;
            }
            0 | b'0' | b'5' if kind != b'5' || size == 0 => {}
            _ => {
                return Err(format!(
                    "unsupported .crate tar entry type {kind}; links and special files are not allowed"
                ));
            }
        }
        // POSIX USTAR prefix, not the GNU header's timestamp fields at the
        // same offsets.
        let prefix = if &header[257..263] == b"ustar\0" { c_string(&header[345..500])? } else { "" };
        let full =
            pending.take().unwrap_or_else(|| if prefix.is_empty() { name.into() } else { format!("{prefix}/{name}") });
        metadata = false;
        let dir = kind == b'5';
        let Some(file) = relative(&full, root)? else {
            if dir && explicit.insert(String::new()) {
                continue;
            }
            return Err("invalid or repeated .crate root entry".into());
        };
        if !explicit.insert(file.to_string()) {
            return Err(format!("duplicate .crate entry `{file}`"));
        }
        // Establish every ancestor as a directory. Refuse file/directory
        // collisions and case collisions, including in implicit parents.
        for (prefix, is_dir) in file.match_indices('/').map(|(i, _)| (&file[..i], true)).chain([(file, dir)]) {
            let lower = prefix.to_lowercase();
            match paths.get(&lower) {
                Some((old, prior_dir)) if old != prefix || *prior_dir != is_dir => {
                    return Err(format!("conflicting .crate entry path `{prefix}`"));
                }
                Some(_) => {}
                None => {
                    paths.insert(lower, (prefix.to_string(), is_dir));
                }
            }
        }
        if !dir {
            output.insert(file.to_string(), body);
        }
    }
    Err(".crate has too many archive entries".into())
}

fn checksum_manifest(entries: &BTreeMap<String, &[u8]>, digest: &str) -> String {
    use carrot_lsp::json::Json;
    let files = entries.iter().map(|(name, body)| (name.clone(), Json::Str(carrot_sha256::hex(body)))).collect();
    Json::obj().with("files", Json::Obj(files)).with("package", digest).to_text()
}

pub(super) fn expand(data: &[u8], root: &str, digest: &str, output: &Path, limit: usize) -> Result<usize, String> {
    let tar = gzip(data, limit)?;
    let entries = entries(&tar, root)?;
    let metadata = checksum_manifest(&entries, digest);
    for (name, body) in entries {
        let path = output.join(&name);
        fs::create_dir_all(path.parent().expect("crate stage parent")).map_err(|e| e.to_string())?;
        fs::write(&path, body).map_err(|e| format!("cannot write crate file {}: {e}", path.display()))?;
    }
    fs::write(output.join(".cargo-checksum.json"), metadata).map_err(|e| e.to_string())?;
    Ok(tar.len())
}

/// Cargo must receive the checked archive's files, not just a cache
/// directory claiming to have the archive's package checksum.
pub(super) fn verify_expansion(
    data: &[u8],
    root: &str,
    digest: &str,
    output: &Path,
    limit: usize,
) -> Result<usize, String> {
    let tar = gzip(data, limit)?;
    let mut files = entries(&tar, root)?;
    let metadata = checksum_manifest(&files, digest);
    files.insert(".cargo-checksum.json".into(), metadata.as_bytes());
    let mut dirs = vec![(String::new(), 0)];
    let mut count = 0;
    while let Some((relative, depth)) = dirs.pop() {
        let dir = output.join(&relative);
        if depth > 32 || !fs::symlink_metadata(&dir).is_ok_and(|info| info.is_dir()) {
            return Err(format!("invalid cached Rust vendor directory {}", dir.display()));
        }
        let contents = fs::read_dir(&dir).map_err(|e| format!("reading {}: {e}", dir.display()))?;
        for entry in contents {
            count += 1;
            if count > MAX_FILES * 4 {
                return Err("oversized cached Rust vendor tree".into());
            }
            let entry = entry.map_err(|e| format!("reading {}: {e}", dir.display()))?;
            let name = entry.file_name().into_string().map_err(|_| "non-UTF-8 cached Rust vendor file")?;
            if !allowed_component(&name) {
                return Err(format!("invalid cached Rust vendor entry `{name}`"));
            }
            let path = if relative.is_empty() { name } else { format!("{relative}/{name}") };
            let info = entry.file_type().map_err(|e| format!("checking {}: {e}", entry.path().display()))?;
            if info.is_dir() {
                let prefix = format!("{path}/");
                if !files.range(prefix.clone()..).next().is_some_and(|(key, _)| key.starts_with(&prefix)) {
                    return Err(format!("unverified cached Rust vendor directory `{path}`"));
                }
                dirs.push((path, depth + 1));
            } else {
                let data =
                    files.remove(&path).ok_or_else(|| format!("unverified cached Rust vendor entry `{path}`"))?;
                if !info.is_file() || super::super::read_bounded(&entry.path(), data.len())? != data {
                    return Err(format!("cached Rust vendor file `{path}` does not match the verified archive"));
                }
            }
        }
    }
    if !files.is_empty() {
        return Err(format!("cached Rust vendor directory is incomplete: {}", output.display()));
    }
    Ok(tar.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn make_gzip(body: &[u8]) -> Vec<u8> {
        let mut bytes = vec![31, 139, 8, 0, 0, 0, 0, 0, 0, 255];
        bytes.extend(miniz_oxide::deflate::compress_to_vec(body, 3));
        bytes.extend(crc32fast::hash(body).to_le_bytes());
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes
    }

    fn header(tar: &mut Vec<u8>, name: &str, body: &[u8], kind: u8) {
        let mut row = [0; BLOCK];
        row[..name.len()].copy_from_slice(name.as_bytes());
        row[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
        row[148..156].fill(b' ');
        row[156] = kind;
        row[257..263].copy_from_slice(b"ustar\0");
        let sum: usize = row.iter().map(|b| usize::from(*b)).sum();
        row[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
        row[154] = 0;
        tar.extend(row);
        tar.extend(body);
        tar.resize(tar.len().next_multiple_of(BLOCK), 0);
    }

    #[test]
    fn bounded_single_member_gzip_checks_footer_and_body() {
        let body = b"data from a tar file";
        let bytes = make_gzip(body);
        assert_eq!(gzip(&bytes, body.len()).unwrap(), body);
        assert!(gzip(&bytes, body.len() - 1).unwrap_err().contains("size limit"));
        let mut corrupt = bytes.clone();
        let crc = corrupt.len() - 8;
        corrupt[crc] ^= 1;
        assert!(gzip(&corrupt, MAX_TAR).unwrap_err().contains("CRC mismatch"));
        let mut appended = bytes.clone();
        appended.extend(bytes);
        assert!(gzip(&appended, MAX_TAR).is_err());
    }

    #[test]
    fn verifies_tar_checksum_members_and_ancestor_paths() {
        let root = "test-1.0.0";
        let mut tar = Vec::new();
        header(&mut tar, "test-1.0.0/Cargo.toml", b"[package]\n", b'0');
        let mut valid = tar.clone();
        valid.resize(valid.len() + 2 * BLOCK, 0);
        assert_eq!(entries(&valid, root).unwrap()["Cargo.toml"], b"[package]\n");
        valid[1] ^= 1;
        assert!(entries(&valid, root).unwrap_err().contains("header checksum"));
        for (path, kind) in
            [("test-1.0.0/cargo.toml/child", b'0'), ("test-1.0.0/Cargo.toml", b'0'), ("test-1.0.0/lib", b'2')]
        {
            let mut invalid = tar.clone();
            header(&mut invalid, path, b"", kind);
            invalid.resize(invalid.len() + 2 * BLOCK, 0);
            assert!(entries(&invalid, root).is_err(), "{path}");
        }
    }

    #[test]
    fn path_boundaries_match_portable_directory_source() {
        assert_eq!(relative("lib-1.0.0/src/lib.rs", "lib-1.0.0").unwrap(), Some("src/lib.rs"));
        for name in [
            "lib-1.0.0a/Cargo.toml",
            "lib-1.0.0/../Cargo.toml",
            "lib-1.0.0//Cargo.toml",
            "lib-1.0.0/./Cargo.toml",
            r"lib-1.0.0/back\\slash",
            "lib-1.0.0/nul.txt",
            "lib-1.0.0/nested/COM¹",
            "lib-1.0.0/stream:source",
            "lib-1.0.0/.cargo-checksum.json",
        ] {
            assert!(relative(name, "lib-1.0.0").is_err(), "{name}");
        }
    }
}
