//! Non-executing, bounded reading of the Python wheel distribution format.
use std::collections::{BTreeMap, BTreeSet};

pub(super) const MAX_ARCHIVE: usize = 64 * 1024 * 1024;
const MAX_MEMBER: usize = 64 * 1024 * 1024;
const MAX_EXPANDED: usize = 128 * 1024 * 1024;
const MAX_FILES: usize = 32_768;

pub(super) struct Wheel {
    pub files: BTreeMap<String, Vec<u8>>,
    pub metadata: BTreeMap<String, Vec<String>>,
}

impl Wheel {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        let files = zip(bytes)?;
        let names = files.keys().filter(|s| is_dist(s, "RECORD")).collect::<Vec<_>>();
        let [record] = names.as_slice() else {
            return Err("wheel must have exactly one top-level .dist-info/RECORD".into());
        };
        let prefix = record.strip_suffix("/RECORD").unwrap();
        let metadata = metadata(&files, prefix, "METADATA")?;
        let description = self::metadata(&files, prefix, "WHEEL")?;
        if !single(&description, "wheel-version")?.starts_with("1.") {
            return Err("only wheel format 1.x is supported".into());
        }
        let root = single(&description, "root-is-purelib")?;
        if root != "true" && root != "false" {
            return Err("wheel has invalid Root-Is-Purelib metadata".into());
        }
        verify_record(&files, record)?;
        Ok(Self { files, metadata })
    }

    /// The installed import roots are normalized before they are exposed to Python.
    /// Non-import installation schemes and interpreter startup hooks are not copied.
    pub fn import_files(&self) -> Result<BTreeMap<&str, &[u8]>, String> {
        let mut paths = BTreeMap::new();
        let mut portable = BTreeSet::new();
        for (path, data) in &self.files {
            let name = match path.split_once('/') {
                Some((top, rest)) if top.ends_with(".data") => match rest.split_once('/') {
                    Some(("purelib" | "platlib", name)) => name,
                    Some(("scripts" | "headers" | "data", _)) => continue,
                    _ => return Err(format!("unsupported wheel installation scheme: {path}")),
                },
                _ => path,
            };
            // -I -S independently prevent site processing. Do not copy startup hooks into this layout at all.
            if name.split('/').any(|p| p.to_ascii_lowercase().ends_with(".pth")) {
                continue;
            }
            if !portable.insert(name.to_lowercase()) {
                return Err(format!("wheel import-file collision at {name}"));
            }
            paths.insert(name, data.as_slice());
        }
        Ok(paths)
    }
}

fn is_dist(path: &str, file: &str) -> bool {
    path.split_once('/').is_some_and(|(directory, name)| directory.ends_with(".dist-info") && name == file)
}

fn metadata(files: &BTreeMap<String, Vec<u8>>, dir: &str, file: &str) -> Result<BTreeMap<String, Vec<String>>, String> {
    let path = format!("{dir}/{file}");
    let bytes = files.get(&path).ok_or_else(|| format!("wheel is missing {path}"))?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(format!("wheel metadata {path} exceeds 2 MiB"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("wheel metadata {path} is not UTF-8"))?;
    let mut result = BTreeMap::<String, Vec<String>>::new();
    let mut field: Option<String> = None;
    for line in text.lines() {
        if line.is_empty() {
            break; // Free-form description is not a header.
        }
        if line.starts_with([' ', '\t']) {
            let Some(name) = field.as_ref() else { return Err(format!("orphan continuation line in {path}")) };
            let value = result.get_mut(name).unwrap().last_mut().unwrap();
            value.push(' ');
            value.push_str(line.trim());
            continue;
        }
        let (key, value) = line.split_once(':').ok_or_else(|| format!("malformed metadata header in {path}"))?;
        if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') || key.is_empty() {
            return Err(format!("invalid metadata header in {path}"));
        }
        let key = key.to_ascii_lowercase();
        result.entry(key.clone()).or_default().push(value.trim().to_owned());
        field = Some(key);
    }
    Ok(result)
}

pub(super) fn single<'a>(fields: &'a BTreeMap<String, Vec<String>>, name: &str) -> Result<&'a str, String> {
    match fields.get(name).map(Vec::as_slice) {
        Some([value]) if !value.is_empty() => Ok(value),
        _ => Err(format!("wheel metadata needs exactly one {name} value")),
    }
}

fn zip(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>, String> {
    if bytes.len() < 22 || bytes.len() > MAX_ARCHIVE {
        return Err("wheel archive size is outside the limit".into());
    }
    let end = (bytes.len().saturating_sub(65_557)..=bytes.len() - 22)
        .rev()
        .find(|&at| {
            bytes[at..].starts_with(b"PK\x05\x06") && at + 22 + usize::from(u16_at(bytes, at + 20)) == bytes.len()
        })
        .ok_or("missing ZIP directory")?;
    let count = usize::from(u16_at(bytes, end + 10));
    let dir = u32_at(bytes, end + 16) as usize;
    let size = u32_at(bytes, end + 12) as usize;
    if count > MAX_FILES
        || u16_at(bytes, end + 4) != 0
        || u16_at(bytes, end + 6) != 0
        || usize::from(u16_at(bytes, end + 8)) != count
        || dir.checked_add(size) != Some(end)
    {
        return Err("unsupported or malformed wheel ZIP directory (ZIP64/split archives are unsupported)".into());
    }
    let mut at = dir;
    let mut expanded = 0usize;
    let mut files = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for _ in 0..count {
        let head = bytes
            .get(at..at.saturating_add(46))
            .filter(|h| h.starts_with(b"PK\x01\x02"))
            .ok_or("malformed ZIP central entry")?;
        let flags = u16_at(head, 8);
        let method = u16_at(head, 10);
        let crc = u32_at(head, 16);
        let packed = u32_at(head, 20) as usize;
        let size = u32_at(head, 24) as usize;
        let name_len = usize::from(u16_at(head, 28));
        let extra = usize::from(u16_at(head, 30));
        let comment = usize::from(u16_at(head, 32));
        let attributes = u32_at(head, 38);
        let local = u32_at(head, 42) as usize;
        let start = at + 46;
        at = start + name_len + extra + comment;
        if at > end
            || name_len == 0
            || name_len > 4096
            || size > MAX_MEMBER
            || u16_at(head, 34) != 0
            || flags & !0x080e != 0
            || !matches!(method, 0 | 8)
        {
            return Err("unsupported ZIP wheel entry (type, compression, flags, or size)".into());
        }
        let raw_name = &bytes[start..start + name_len];
        let name = std::str::from_utf8(raw_name).map_err(|_| "wheel paths must be UTF-8")?;
        let directory = name.ends_with('/');
        let trimmed = name.strip_suffix('/').unwrap_or(name);
        safe_path(trimmed)?;
        if head[5] == 3 {
            let kind = (attributes >> 16) & 0xf000;
            if !matches!((directory, kind), (_, 0) | (true, 0x4000) | (false, 0x8000)) {
                return Err(format!("wheel entry {name} is not a regular file or directory"));
            }
        }
        if !names.insert(trimmed.to_lowercase()) {
            return Err(format!("duplicate wheel path {name}"));
        }
        let header = bytes
            .get(local..local.saturating_add(30))
            .filter(|h| h.starts_with(b"PK\x03\x04"))
            .ok_or("malformed ZIP local entry")?;
        let data = local + 30;
        let local_name_len = usize::from(u16_at(header, 26));
        let payload = data + local_name_len + usize::from(u16_at(header, 28));
        let limit = payload.checked_add(packed).filter(|&p| p <= dir).ok_or("ZIP member extends outside file area")?;
        if local_name_len != name_len
            || &bytes[data..data + local_name_len] != raw_name
            || method != u16_at(header, 8)
            || flags != u16_at(header, 6)
            || (flags & 8 == 0
                && (crc != u32_at(header, 14)
                    || packed != u32_at(header, 18) as usize
                    || size != u32_at(header, 22) as usize))
        {
            return Err(format!("wheel local header disagrees with central directory for {name}"));
        }
        ranges.push((local, limit));
        if directory {
            if packed != 0 || size != 0 || crc != 0 {
                return Err(format!("wheel directory {name} contains data"));
            }
            continue;
        }
        expanded = expanded.checked_add(size).filter(|&n| n <= MAX_EXPANDED).ok_or("wheel exceeds 128 MiB expanded")?;
        let content = match method {
            0 if packed == size => bytes[payload..limit].to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(&bytes[payload..limit], size)
                .map_err(|_| format!("wheel member {name} has malformed or oversize DEFLATE data"))?,
            _ => return Err(format!("invalid ZIP payload length for {name}")),
        };
        if content.len() != size || crc32(&content) != crc {
            return Err(format!("wheel ZIP length or CRC mismatch for {name}"));
        }
        files.insert(name.to_owned(), content);
    }
    if at != end {
        return Err("wheel ZIP directory has trailing or missing entries".into());
    }
    ranges.sort_unstable();
    if ranges.windows(2).any(|w| w[0].1 > w[1].0) {
        return Err("overlapping wheel ZIP entries".into());
    }
    Ok(files)
}

pub(super) fn safe_path(path: &str) -> Result<(), String> {
    if path.len() > 4096
        || path.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '|' | '"' | '?' | '*'))
    {
        return Err(format!("unsafe wheel path {path:?}"));
    }
    for part in path.split('/') {
        let basename = part.split('.').next().unwrap().to_ascii_uppercase();
        if part.is_empty()
            || matches!(part, "." | "..")
            || part.ends_with(['.', ' '])
            || matches!(basename.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || ["COM", "LPT"].into_iter().any(|prefix| {
                basename.strip_prefix(prefix).is_some_and(|number| {
                    matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
                })
            })
        {
            return Err(format!("unsafe wheel path {path:?}"));
        }
    }
    Ok(())
}

fn u16_at(s: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(s[at..at + 2].try_into().unwrap())
}
fn u32_at(s: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(s[at..at + 4].try_into().unwrap())
}

fn crc32(bytes: &[u8]) -> u32 {
    const fn table() -> [u32; 256] {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    }
    const TABLE: [u32; 256] = table();
    !bytes.iter().fold(!0, |crc, &b| (crc >> 8) ^ TABLE[((crc ^ u32::from(b)) & 255) as usize])
}

fn verify_record(files: &BTreeMap<String, Vec<u8>>, record: &str) -> Result<(), String> {
    let text = std::str::from_utf8(&files[record]).map_err(|_| "wheel RECORD is not UTF-8")?;
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let cols = csv(line)?;
        let [path, hash, size] = cols.as_slice() else { return Err("wheel RECORD row must have three columns".into()) };
        if !seen.insert(path.clone()) {
            return Err(format!("duplicate entry in wheel RECORD: {path}"));
        }
        let raw = files.get(path).ok_or_else(|| format!("wheel RECORD names absent member {path}"))?;
        if path == record {
            if !hash.is_empty() || !size.is_empty() {
                return Err("wheel RECORD cannot declare its own hash or size".into());
            }
        } else {
            let mut hasher = carrot_sha256::Sha256::new();
            hasher.update(raw);
            let actual = base64_url(&hasher.finish());
            if hash.strip_prefix("sha256=") != Some(&actual) || size.parse::<usize>().ok() != Some(raw.len()) {
                return Err(format!("wheel RECORD hash/size mismatch or unsupported digest for {path}"));
            }
        }
    }
    if files.keys().any(|path| !seen.contains(path)) {
        return Err("wheel RECORD is missing one or more files".into());
    }
    Ok(())
}

fn csv(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        if out.len() == 3 {
            return Err("too many wheel RECORD columns".into());
        }
        let mut field = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next() {
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        field.push('"');
                    }
                    Some('"') => break,
                    Some(c) => field.push(c),
                    None => return Err("unterminated quoted wheel RECORD field".into()),
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c == ',' {
                    break;
                }
                if c == '"' {
                    return Err("unexpected quote in wheel RECORD".into());
                }
                field.push(c);
                chars.next();
            }
        }
        out.push(field);
        match chars.next() {
            Some(',') => {}
            None => return Ok(out),
            _ => return Err("malformed wheel RECORD separator".into()),
        }
    }
}

fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = usize::from(chunk[0]);
        let b = usize::from(*chunk.get(1).unwrap_or(&0));
        let c = usize::from(*chunk.get(2).unwrap_or(&0));
        output.push(char::from(ALPHABET[a >> 2]));
        output.push(char::from(ALPHABET[(a << 4 | b >> 4) & 63]));
        if chunk.len() > 1 {
            output.push(char::from(ALPHABET[(b << 2 | c >> 6) & 63]));
        }
        if chunk.len() > 2 {
            output.push(char::from(ALPHABET[c & 63]));
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zip_paths_and_record_are_strict() {
        for path in ["../bad", "/bad", "a//b", "b/../c", "a\\b", "C:name", "bad\0path", "B/CON.txt", "a/x."] {
            assert!(safe_path(path).is_err(), "{path:?}");
        }
        assert!(safe_path("fastapi-1.0.dist-info/RECORD").is_ok());
        assert_eq!(csv("\"one,dir/name\",sha256=abc,12").unwrap(), ["one,dir/name", "sha256=abc", "12"]);
        assert!(csv("\"bad\"x,h,3").is_err());
        assert_eq!(base64_url(&[0xff, 0xca]), "_8o");
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        for size in 0..512 {
            assert!(zip(&vec![0; size]).is_err());
        }
    }
}
