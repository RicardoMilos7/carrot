//! Offline panic-trace call-site symbolizer (issue #1856).
//!
//! Resolves hexadecimal PC addresses in panic traces against DWARF/PDB debug info via `llvm-symbolizer`
//! (with `addr2line` fallback) so nested callers and inlined frames report their real call-site file and
//! line instead of declaration-level frames. When debug info is absent (stripped binaries or normal
//! release builds without `-g`), the original fallback line is preserved unchanged and zero extra metadata
//! is added to release binaries.

use std::path::Path;
use std::process::Command;

/// One resolved call-site frame returned by an offline symbolizer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedFrame {
    pub(crate) function: String,
    pub(crate) file: String,
    pub(crate) line: u32,
    pub(crate) column: u32,
    pub(crate) inlined: bool,
}

/// Extracts the first `0x<hex>` address from a panic backtrace line, if present.
pub(crate) fn extract_hex_address(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'0' && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let start = i;
            let mut end = i + 2;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end > start + 2 {
                return Some(&line[start..end]);
            }
        }
        i += 1;
    }
    None
}

/// Parses `llvm-symbolizer --inlines --output-style=GNU` (or `addr2line -f -i`) output into frames.
///
/// Each frame is a pair of lines:
/// ```text
/// function_name
/// /path/to/file.ct:42:12
/// ```
/// Entries with `??` or line `0` are treated as unknown/stripped and omitted so the caller preserves its
/// fallback line.
pub(crate) fn parse_symbolizer_output(output: &str) -> Vec<ResolvedFrame> {
    let mut frames = Vec::new();
    let mut lines = output.lines().filter(|l| !l.trim().is_empty());
    let mut index = 0usize;
    while let (Some(func), Some(loc)) = (lines.next(), lines.next()) {
        let func = func.trim();
        let loc = loc.trim();
        if func == "??" || loc.starts_with("??") {
            index += 1;
            continue;
        }
        let (file, line, column) = parse_file_line_col(loc);
        if file.is_empty() || file == "??" || line == 0 {
            index += 1;
            continue;
        }
        frames.push(ResolvedFrame {
            function: func.to_string(),
            file: file.to_string(),
            line,
            column,
            inlined: index > 0,
        });
        index += 1;
    }
    frames
}

fn parse_file_line_col(loc: &str) -> (&str, u32, u32) {
    // Handle optional discriminator suffix like " (discriminator 1)" and Windows drive letters `C:\...`.
    let loc = loc.split(" (discriminator").next().unwrap_or(loc).trim();
    let mut parts = loc.rsplitn(3, ':');
    let last = parts.next().unwrap_or("");
    let mid = parts.next();
    let rest = parts.next();
    match (rest, mid) {
        (Some(file), Some(line_s)) => {
            if let (Ok(line), Ok(col)) = (line_s.parse::<u32>(), last.parse::<u32>()) {
                return (file, line, col);
            }
            // Only file:line (the extra ':' belonged to a Windows drive prefix).
            if let Ok(line) = last.parse::<u32>() {
                let split = loc.rfind(':').unwrap_or(loc.len());
                return (&loc[..split], line, 0);
            }
            ("", 0, 0)
        }
        (None, Some(file)) => {
            if let Ok(line) = last.parse::<u32>() {
                (file, line, 0)
            } else {
                ("", 0, 0)
            }
        }
        _ => ("", 0, 0),
    }
}

/// Resolves a single PC address in `binary` using `llvm-symbolizer` (or `addr2line`).
/// Returns an empty vector when debug info is missing/stripped or no tool is installed.
pub(crate) fn resolve_address(binary: &Path, address: &str) -> Vec<ResolvedFrame> {
    let tools: &[(&str, &[&str])] =
        &[("llvm-symbolizer", &["--inlines", "--output-style=GNU", "-e"]), ("addr2line", &["-f", "-i", "-C", "-e"])];
    for (tool, args) in tools {
        let mut cmd = Command::new(tool);
        cmd.args(*args).arg(binary).arg(address);
        if let Ok(out) = cmd.output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            return parse_symbolizer_output(&text);
        }
    }
    Vec::new()
}

/// Symbolizes a multi-line panic trace using a custom resolver function (used by CLI and unit tests).
pub(crate) fn symbolize_trace_with<F>(trace: &str, mut resolve: F) -> String
where
    F: FnMut(&str) -> Vec<ResolvedFrame>,
{
    let mut out = String::new();
    for line in trace.lines() {
        if let Some(addr) = extract_hex_address(line) {
            let frames = resolve(addr);
            if !frames.is_empty() {
                for frame in frames {
                    let prefix = if frame.inlined { "  (inlined) at " } else { "  at " };
                    if frame.column > 0 {
                        out.push_str(&format!(
                            "{}{}:{}:{} in {} ({})\n",
                            prefix, frame.file, frame.line, frame.column, frame.function, addr
                        ));
                    } else {
                        out.push_str(&format!(
                            "{}{}:{} in {} ({})\n",
                            prefix, frame.file, frame.line, frame.function, addr
                        ));
                    }
                }
                continue;
            }
        }
        // Stripped binary, unknown address, or non-frame line: preserve fallback verbatim.
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Symbolizes a panic trace against `binary`, preserving fallback lines for stripped/unknown frames.
pub(crate) fn symbolize_trace(binary: &Path, trace: &str) -> String {
    symbolize_trace_with(trace, |addr| resolve_address(binary, addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_nested_callers_and_inlined_frames_and_preserves_stripped_fallback() {
        let input = "\
panic: boom at src/app.ct:10:5
  at 0x401234
  at 0x401500
  at 0x999999
";
        let out = symbolize_trace_with(input, |addr| match addr {
            "0x401234" => parse_symbolizer_output("leaf\nsrc/app.ct:14:9\nmiddle\nsrc/app.ct:22:5\n"),
            "0x401500" => parse_symbolizer_output("outer\nC:\\work\\src\\app.ct:35:3\n"),
            // Stripped / unknown frame returns ?? -> fallback preserved.
            _ => parse_symbolizer_output("??\n??:0\n"),
        });

        assert!(out.contains("panic: boom at src/app.ct:10:5\n"));
        assert!(out.contains("  at src/app.ct:14:9 in leaf (0x401234)\n"));
        assert!(out.contains("  (inlined) at src/app.ct:22:5 in middle (0x401234)\n"));
        assert!(out.contains("  at C:\\work\\src\\app.ct:35:3 in outer (0x401500)\n"));
        assert!(out.contains("  at 0x999999\n"));
    }
}
