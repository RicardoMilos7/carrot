//! Strict local file URLs used by registry mirrors. These are paths, never network mounts or shell input.

use std::path::{Path, PathBuf};

const INVALID: &str = "expected an absolute local file URL (file:///..., with no server, query, or fragment)";

pub(crate) fn file_url_path(url: &str) -> Result<PathBuf, String> {
    let path = decode(url, cfg!(windows))?;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err(INVALID.into());
    }
    Ok(path)
}

pub(crate) fn file_path_url(path: &Path) -> Result<String, String> {
    if !path.is_absolute() || path.to_str().is_none() {
        return Err("local mirror needs an absolute, UTF-8 filesystem path".into());
    }
    let text = carrot_query::package::source_path_text(path);
    encode(&text, cfg!(windows))
}

fn decode(url: &str, windows: bool) -> Result<String, String> {
    let path = url.strip_prefix("file://").filter(|s| s.starts_with('/') && !s.starts_with("//")).ok_or(INVALID)?;
    if path.contains(['?', '#', '\\']) || path.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return Err(INVALID.into());
    }
    let parts: Vec<_> = path[1..].split('/').collect();
    let mut decoded = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() && i + 1 < parts.len() {
            return Err(INVALID.into());
        }
        let text = component(part)?;
        let first = i == 0;
        if windows && first {
            if !drive(&text) || parts.len() == 1 {
                return Err("Windows local mirror URLs require a drive root, for example file:///C:/mirror".into());
            }
        } else if matches!(text.as_str(), "." | "..") || first && drive(&text) || windows && !windows_component(&text) {
            return Err("unsafe path component in local mirror URL".into());
        }
        decoded.push(text);
    }
    let body = decoded.join("/");
    Ok(if windows { body } else { format!("/{body}") })
}

fn component(input: &str) -> Result<String, String> {
    let source = input.as_bytes();
    let mut output = Vec::with_capacity(source.len());
    let mut i = 0;
    while i < source.len() {
        let byte = source[i];
        i += 1;
        let byte = if byte == b'%' {
            let pair = source.get(i..i + 2).ok_or("incomplete percent escape in local mirror URL")?;
            i += 2;
            let hi = hex(pair[0]).ok_or("invalid percent escape in local mirror URL")?;
            let lo = hex(pair[1]).ok_or("invalid percent escape in local mirror URL")?;
            (hi << 4) | lo
        } else {
            byte
        };
        if byte == b'/' || byte == b'\\' || byte.is_ascii_control() {
            return Err("unsafe escaped character in local mirror URL".into());
        }
        output.push(byte);
    }
    let value = String::from_utf8(output).map_err(|_| "local mirror URL must decode to UTF-8")?;
    if value.chars().any(char::is_control) {
        return Err("unsafe control character in local mirror URL".into());
    }
    Ok(value)
}

fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn drive(s: &str) -> bool {
    matches!(s.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic())
}

fn windows_component(s: &str) -> bool {
    if s.contains([':', '*', '?', '"', '<', '>', '|']) || s.ends_with(['.', ' ']) {
        return false;
    }
    let stem = s.split('.').next().unwrap_or("").trim_end_matches(' ').to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$")
        && !(["COM", "LPT"].iter().any(|prefix| stem.starts_with(prefix))
            && stem.get(3..).is_some_and(|suffix| {
                matches!(suffix, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            }))
}

fn encode(path: &str, windows: bool) -> Result<String, String> {
    use std::fmt::Write as _;
    let path = if windows { format!("/{}", path.replace('\\', "/")) } else { path.to_owned() };
    let mut url = String::from("file://");
    for (i, byte) in path.bytes().enumerate() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/')
            || windows && i == 2 && byte == b':'
        {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").expect("writing to a String");
        }
    }
    decode(&url, windows)?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_posix_and_windows_paths() {
        let posix = "/opt/carrot mirrors/café #1%/file.tgz";
        let windows = "C:/mirror space/café #1%/file.jar";
        for (path, want, is_windows) in [
            (posix, "file:///opt/carrot%20mirrors/caf%C3%A9%20%231%25/file.tgz", false),
            (windows, "file:///C:/mirror%20space/caf%C3%A9%20%231%25/file.jar", true),
        ] {
            assert_eq!(encode(path, is_windows).unwrap(), want);
            assert_eq!(decode(want, is_windows).unwrap(), path);
        }
        assert_eq!(decode("file:///", false).unwrap(), "/");
        assert_eq!(decode("file:///C:/", true).unwrap(), "C:/");
        assert_eq!(encode(r"d:\mirror work\pkg", true).unwrap(), "file:///d:/mirror%20work/pkg");
    }

    #[test]
    fn rejects_authority_traversal_and_ambiguous_path_bytes() {
        for tail in [
            "file://attacker/mirror",
            "file://localhost/mirror",
            "file:relative",
            "file:////server/share",
            "file:///mirror/%2f..%2fother",
            "file:///mirror/%5cother",
            "file:///mirror/%2E%2e",
            "file:///mirror/%00",
            "file:///mirror/%C2%85",
            "file:///mirror/%FF",
            "file:///mirror/%",
            "file:///mirror/file#hash",
            "file:///mirror/file?x=y",
            "file:///mirror/foo bar",
        ] {
            assert!(decode(tail, false).is_err(), "{tail}");
        }
        for tail in [
            "file:///C:",
            "file:///c:/outside/..",
            "file:///C:/copy%3Astream",
            "file:///C:/NUL.txt",
            "file:///C:/COM%C2%B9",
            "file:///C:/file%2E",
            "file:///C:/file%20",
            "file:///C:/file%3F",
            "file:///tmp/no-drive",
            "file:////server/share",
        ] {
            assert!(decode(tail, true).is_err(), "{tail}");
        }
        assert!(encode(r"\\server\share\src", true).is_err());
    }
}
