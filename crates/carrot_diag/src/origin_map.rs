//! Validated source-origin sidecar maps for generated Carrot files (issue #1893).
//!
//! A build script or template generator emitting `foo.ct` may emit a companion sidecar file `foo.ct.map.json`
//! mapping generated line/column ranges back to their original template files. Every mapping is validated
//! against the real line/column bounds of both the generated file and the template file; malformed or
//! out-of-range sidecars are rejected with `Code::BUILD_OUTPUT` (`E0262`).
//!
//! Applying an origin map remaps a diagnostic's primary span to the original template location while preserving
//! the generated Carrot location as a spanned related note so neither location is hidden in CLI or JSON output.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{Code, Diagnostic, Diagnostics, FileId, SourceFile, SourceMap, Span};

/// Maximum sidecar JSON size (4 MiB) to keep parsing bounded.
const MAX_SIDECAR_BYTES: usize = 4 * 1024 * 1024;
/// Maximum mappings per sidecar file.
const MAX_MAPPINGS: usize = 65_536;
/// Note prefix used to preserve generated locations and make application idempotent.
const GENERATED_NOTE_PREFIX: &str = "generated Carrot code here";

/// Suffix appended to a generated `.ct` path to locate its companion sidecar map.
pub const SIDECAR_SUFFIX: &str = ".map.json";

/// One validated mapping between a generated Carrot range and an original template range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginMapping {
    pub generated_lo: u32,
    pub generated_hi: u32,
    pub source_path: PathBuf,
    pub source_display: String,
    pub source_lo: u32,
    pub source_hi: u32,
    pub label: Option<String>,
}

/// A parsed and bounds-checked origin map for one generated file.
#[derive(Clone, Debug)]
pub struct ValidatedOriginMap {
    pub mappings: Vec<OriginMapping>,
    pub loaded_sources: HashMap<PathBuf, (String, Arc<str>)>,
}

/// Why a sidecar origin map was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OriginMapError {
    pub message: String,
}

impl std::fmt::Display for OriginMapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl OriginMapError {
    fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }
}

/// Companion sidecar path for a generated file path (`foo.ct` -> `foo.ct.map.json`).
pub fn sidecar_path_for(generated_path: &str) -> PathBuf {
    PathBuf::from(format!("{generated_path}{SIDECAR_SUFFIX}"))
}

/// Parses and validates a version-1 sidecar map against `generated_file` and the referenced template files.
///
/// `read_template` resolves a template path to its UTF-8 contents; callers working on disk pass a filesystem
/// reader, while unit tests can supply an in-memory map.
pub fn parse_and_validate_origin_map<F>(
    sidecar_text: &str,
    generated_file: &SourceFile,
    sidecar_dir: Option<&Path>,
    mut read_template: F,
) -> Result<ValidatedOriginMap, OriginMapError>
where
    F: FnMut(&Path) -> Result<Arc<str>, String>,
{
    if sidecar_text.len() > MAX_SIDECAR_BYTES {
        return Err(OriginMapError::new(format!(
            "source-origin map exceeds maximum size of {MAX_SIDECAR_BYTES} bytes"
        )));
    }
    let root = parse_json(sidecar_text)?;
    let obj = root.as_object().ok_or_else(|| OriginMapError::new("source-origin map must be a JSON object"))?;

    let version = get_required_u64(obj, "version", "top-level")?;
    if version != 1 {
        return Err(OriginMapError::new(format!("unsupported source-origin map version {version} (expected 1)")));
    }
    if let Some(generated_val) = obj.get("generated") {
        let Some(name) = generated_val.as_str() else {
            return Err(OriginMapError::new("`generated` field must be a string"));
        };
        if name.trim().is_empty() {
            return Err(OriginMapError::new("`generated` field must not be empty"));
        }
    }
    for key in obj.keys() {
        if !matches!(key.as_str(), "version" | "generated" | "mappings") {
            return Err(OriginMapError::new(format!("unknown top-level field `{key}` in source-origin map")));
        }
    }

    let mappings_arr = obj
        .get("mappings")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| OriginMapError::new("`mappings` field must be an array"))?;
    if mappings_arr.len() > MAX_MAPPINGS {
        return Err(OriginMapError::new(format!(
            "source-origin map has {} mappings (limit is {MAX_MAPPINGS})",
            mappings_arr.len()
        )));
    }

    let mut loaded_files: HashMap<PathBuf, (String, SourceFile)> = HashMap::new();
    let mut validated = Vec::with_capacity(mappings_arr.len());

    for (idx, item) in mappings_arr.iter().enumerate() {
        let ctx = format!("mapping #{idx}");
        let entry = item.as_object().ok_or_else(|| OriginMapError::new(format!("{ctx}: expected a JSON object")))?;
        for key in entry.keys() {
            if !matches!(
                key.as_str(),
                "generated_line"
                    | "generated_column"
                    | "generated_end_line"
                    | "generated_end_column"
                    | "source"
                    | "source_line"
                    | "source_column"
                    | "source_end_line"
                    | "source_end_column"
                    | "label"
            ) {
                return Err(OriginMapError::new(format!("{ctx}: unknown field `{key}`")));
            }
        }

        let gen_line = get_required_u32(entry, "generated_line", &ctx)?;
        let gen_col = get_required_u32(entry, "generated_column", &ctx)?;
        let gen_end_line = get_optional_u32(entry, "generated_end_line", &ctx)?.unwrap_or(gen_line);
        let gen_end_col = get_optional_u32(entry, "generated_end_column", &ctx)?;

        let (generated_lo, generated_hi) = validate_range(
            generated_file,
            gen_line,
            gen_col,
            gen_end_line,
            gen_end_col,
            &format!("{ctx} (generated)"),
        )?;

        let raw_source = entry
            .get("source")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| OriginMapError::new(format!("{ctx}: `source` must be a non-empty string")))?;
        if raw_source.trim().is_empty() || raw_source.contains('\0') {
            return Err(OriginMapError::new(format!("{ctx}: `source` path is empty or invalid")));
        }

        let resolved_source = resolve_template_path(raw_source, sidecar_dir);
        let display_source = resolved_source.to_string_lossy().replace('\\', "/");
        if !loaded_files.contains_key(&resolved_source) {
            let text = read_template(&resolved_source).map_err(|err| {
                OriginMapError::new(format!("{ctx}: could not read template `{}`: {err}", resolved_source.display()))
            })?;
            loaded_files.insert(
                resolved_source.clone(),
                (display_source.clone(), SourceFile::shared(display_source.clone(), text)),
            );
        }
        let (_, src_file) = loaded_files.get(&resolved_source).expect("just inserted");

        let src_line = get_required_u32(entry, "source_line", &ctx)?;
        let src_col = get_required_u32(entry, "source_column", &ctx)?;
        let src_end_line = get_optional_u32(entry, "source_end_line", &ctx)?.unwrap_or(src_line);
        let src_end_col = get_optional_u32(entry, "source_end_column", &ctx)?;

        let (source_lo, source_hi) = validate_range(
            src_file,
            src_line,
            src_col,
            src_end_line,
            src_end_col,
            &format!("{ctx} (source `{raw_source}`)"),
        )?;

        let label = match entry.get("label") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::Str(s)) => Some(s.clone()),
            Some(_) => return Err(OriginMapError::new(format!("{ctx}: `label` must be a string"))),
        };

        validated.push(OriginMapping {
            generated_lo,
            generated_hi,
            source_path: resolved_source,
            source_display: display_source,
            source_lo,
            source_hi,
            label,
        });
    }

    let loaded_sources = loaded_files.into_iter().map(|(path, (display, sf))| (path, (display, sf.text))).collect();
    Ok(ValidatedOriginMap { mappings: validated, loaded_sources })
}

impl ValidatedOriginMap {
    /// Finds the tightest mapping covering `span` (in byte offsets of the generated file).
    pub fn find(&self, lo: u32, hi: u32) -> Option<&OriginMapping> {
        let target_hi = hi.max(lo);
        // Prefer mappings that fully enclose `[lo, target_hi]`, choosing the narrowest one.
        let enclosed = self
            .mappings
            .iter()
            .filter(|m| m.generated_lo <= lo && target_hi <= m.generated_hi)
            .min_by_key(|m| (m.generated_hi - m.generated_lo, m.generated_lo));
        if enclosed.is_some() {
            return enclosed;
        }
        // Fallback: any mapping containing the start offset `lo`.
        self.mappings
            .iter()
            .filter(|m| m.generated_lo <= lo && lo <= m.generated_hi)
            .min_by_key(|m| (m.generated_hi - m.generated_lo, m.generated_lo))
    }
}

fn resolve_template_path(raw: &str, sidecar_dir: Option<&Path>) -> PathBuf {
    let p = Path::new(raw);
    if p.is_absolute() {
        return p.to_path_buf();
    }
    match sidecar_dir {
        Some(dir) if !dir.as_os_str().is_empty() => normalize_join(dir, p),
        _ => p.to_path_buf(),
    }
}

fn normalize_join(base: &Path, rel: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in base.join(rel).components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn validate_range(
    file: &SourceFile,
    line: u32,
    col: u32,
    end_line: u32,
    end_col: Option<u32>,
    ctx: &str,
) -> Result<(u32, u32), OriginMapError> {
    let total_lines = file.line_count();
    if line == 0 || line > total_lines {
        return Err(OriginMapError::new(format!(
            "{ctx}: line {line} is out of range (file has {total_lines} line(s))"
        )));
    }
    if end_line == 0 || end_line > total_lines {
        return Err(OriginMapError::new(format!(
            "{ctx}: end_line {end_line} is out of range (file has {total_lines} line(s))"
        )));
    }
    if end_line < line {
        return Err(OriginMapError::new(format!("{ctx}: end_line {end_line} precedes line {line}")));
    }

    let start_offset = line_col_to_byte(file, line, col, ctx, "column")?;
    let end_offset = match end_col {
        Some(ec) => {
            if end_line == line && ec < col {
                return Err(OriginMapError::new(format!(
                    "{ctx}: end_column {ec} precedes column {col} on line {line}"
                )));
            }
            line_col_to_byte(file, end_line, ec, ctx, "end_column")?
        }
        None => {
            let (_, line_end) = file.line_byte_range(end_line);
            line_end as u32
        }
    };
    if end_offset < start_offset {
        return Err(OriginMapError::new(format!("{ctx}: mapped end offset precedes start offset")));
    }
    Ok((start_offset, end_offset))
}

fn line_col_to_byte(file: &SourceFile, line: u32, col: u32, ctx: &str, field: &str) -> Result<u32, OriginMapError> {
    if col == 0 {
        return Err(OriginMapError::new(format!("{ctx}: {field} must be >= 1")));
    }
    let (line_start, line_end) = file.line_byte_range(line);
    let line_str = &file.text[line_start..line_end];
    let char_len = line_str.chars().count() as u32;
    // Columns are 1-based; `char_len + 1` is the exclusive end-of-line position.
    if col > char_len + 1 {
        return Err(OriginMapError::new(format!(
            "{ctx}: {field} {col} is out of range for line {line} (line has {char_len} character(s))"
        )));
    }
    let rel_byte = if col == char_len + 1 {
        line_str.len()
    } else {
        line_str.char_indices().nth((col - 1) as usize).map(|(idx, _)| idx).unwrap_or(line_str.len())
    };
    Ok((line_start + rel_byte) as u32)
}

/// Applies sidecar source-origin maps to all diagnostics in `diags`, mutating `sources` to include referenced
/// template files. Also validates any sidecar map present for any file in `sources` so malformed or
/// out-of-range mappings are always rejected even when the generated file itself has no other errors.
pub(crate) fn apply_origin_maps_in_place(diags: &mut Diagnostics, sources: &mut SourceMap) {
    let file_count = sources.len();
    let mut maps: HashMap<FileId, ValidatedOriginMap> = HashMap::new();
    let mut errors: Vec<(FileId, PathBuf, OriginMapError)> = Vec::new();

    for idx in 0..file_count {
        let file_id = FileId(idx as u32);
        let (sidecar_text, sidecar_dir, sidecar_path) = {
            if let Some(in_mem) = sources.origin_map_text(file_id) {
                let p = PathBuf::from(&sources.get(file_id).path);
                let dir = p.parent().map(Path::to_path_buf);
                (in_mem.to_string(), dir, sidecar_path_for(&sources.get(file_id).path))
            } else {
                let path = sidecar_path_for(&sources.get(file_id).path);
                if !path.is_file() {
                    continue;
                }
                match std::fs::read_to_string(&path) {
                    Ok(text) => (text, path.parent().map(Path::to_path_buf), path),
                    Err(err) => {
                        errors.push((file_id, path, OriginMapError::new(format!("could not read sidecar map: {err}"))));
                        continue;
                    }
                }
            }
        };

        let parsed = {
            let gen_file = sources.get(file_id);
            parse_and_validate_origin_map(&sidecar_text, gen_file, sidecar_dir.as_deref(), |tpl_path| {
                // Allow in-memory template files already present in SourceMap (for tests) before reading disk.
                let normalized = tpl_path.to_string_lossy().replace('\\', "/");
                if let Some((_, existing)) = sources.iter().find(|(_, sf)| sf.path.replace('\\', "/") == normalized) {
                    return Ok(existing.text.clone());
                }
                std::fs::read_to_string(tpl_path).map(Arc::<str>::from).map_err(|e| e.to_string())
            })
        };

        match parsed {
            Ok(valid) => {
                maps.insert(file_id, valid);
            }
            Err(err) => {
                errors.push((file_id, sidecar_path, err));
            }
        }
    }

    if maps.is_empty() && errors.is_empty() {
        return;
    }

    // Add loaded template files to `sources` (reusing existing FileIds if already present).
    let mut template_ids: HashMap<PathBuf, FileId> = HashMap::new();
    for map in maps.values() {
        for (path, (display, text)) in &map.loaded_sources {
            if !template_ids.contains_key(path) {
                let existing = sources.iter().find(|(_, sf)| sf.path.replace('\\', "/") == *display).map(|(id, _)| id);
                let id = existing.unwrap_or_else(|| sources.add_shared(display.clone(), text.clone()));
                template_ids.insert(path.clone(), id);
            }
        }
    }

    for d in diags.iter_mut() {
        remap_diagnostic(d, &maps, &template_ids);
    }

    for (file_id, sidecar_path, err) in errors {
        let span = Span::new(file_id, 0, 0);
        let msg = format!("invalid source-origin map `{}`: {}", sidecar_path.display(), err.message);
        if !diags
            .iter()
            .any(|existing| existing.code == Code::BUILD_OUTPUT && existing.span == span && existing.message == msg)
        {
            diags
                .error(Code::BUILD_OUTPUT, span, msg)
                .help("ensure the `.map.json` sidecar uses version 1 and valid 1-based line/column ranges");
        }
    }
}

/// Checks whether any file in `sources` has an on-disk or registered sidecar map so `render_with` can apply
/// origin mapping on demand without overhead for normal unmapped compilations.
pub(crate) fn has_any_origin_map(sources: &SourceMap) -> bool {
    sources.iter().any(|(id, sf)| sources.origin_map_text(id).is_some() || sidecar_path_for(&sf.path).is_file())
}

fn remap_diagnostic(
    d: &mut Diagnostic,
    maps: &HashMap<FileId, ValidatedOriginMap>,
    template_ids: &HashMap<PathBuf, FileId>,
) {
    // Idempotence: skip if already remapped.
    if d.notes.iter().any(|n| n.message.starts_with(GENERATED_NOTE_PREFIX)) {
        return;
    }
    if let Some(map) = maps.get(&d.span.file)
        && let Some(entry) = map.find(d.span.lo, d.span.hi)
        && let Some(&tpl_file) = template_ids.get(&entry.source_path)
    {
        let generated_span = d.span;
        let template_span = Span::new(tpl_file, entry.source_lo, entry.source_hi);
        d.span = template_span;
        for label in &mut d.labels {
            if label.span == generated_span {
                label.span = template_span;
            }
        }
        let note_msg = match &entry.label {
            Some(label) if !label.is_empty() => format!("{GENERATED_NOTE_PREFIX} ({label})"),
            _ => GENERATED_NOTE_PREFIX.to_string(),
        };
        d.note(generated_span, note_msg);
    }
    for child in &mut d.children {
        remap_diagnostic(child, maps, template_ids);
    }
}

// --- Minimal strict JSON parser (keeps `carrot_diag` dependency-free) ---

#[derive(Debug, Clone)]
enum JsonValue {
    Null,
    Bool,
    Num(u64),
    Str(String),
    Arr(Vec<JsonValue>),
    Obj(HashMap<String, JsonValue>),
}

impl JsonValue {
    fn as_object(&self) -> Option<&HashMap<String, JsonValue>> {
        match self {
            JsonValue::Obj(o) => Some(o),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Arr(a) => Some(a),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::Str(s) => Some(s),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            JsonValue::Num(n) => Some(*n),
            _ => None,
        }
    }
}

fn get_required_u64(obj: &HashMap<String, JsonValue>, key: &str, ctx: &str) -> Result<u64, OriginMapError> {
    obj.get(key)
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| OriginMapError::new(format!("{ctx}: `{key}` must be a non-negative integer")))
}

fn get_required_u32(obj: &HashMap<String, JsonValue>, key: &str, ctx: &str) -> Result<u32, OriginMapError> {
    let val = get_required_u64(obj, key, ctx)?;
    u32::try_from(val).map_err(|_| OriginMapError::new(format!("{ctx}: `{key}` value {val} overflows u32")))
}

fn get_optional_u32(obj: &HashMap<String, JsonValue>, key: &str, ctx: &str) -> Result<Option<u32>, OriginMapError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(v) => {
            let n = v
                .as_u64()
                .ok_or_else(|| OriginMapError::new(format!("{ctx}: `{key}` must be a non-negative integer")))?;
            u32::try_from(n)
                .map(Some)
                .map_err(|_| OriginMapError::new(format!("{ctx}: `{key}` value {n} overflows u32")))
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

fn parse_json(input: &str) -> Result<JsonValue, OriginMapError> {
    let mut p = JsonParser { bytes: input.as_bytes(), pos: 0, depth: 0 };
    let val = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(OriginMapError::new(format!("malformed JSON: unexpected trailing content at byte {}", p.pos)));
    }
    Ok(val)
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n') {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonValue, OriginMapError> {
        self.skip_ws();
        self.depth += 1;
        if self.depth > 32 {
            return Err(OriginMapError::new("malformed JSON: nesting depth exceeds 32"));
        }
        let res = match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonValue::Str),
            Some(b'0'..=b'9') => self.parse_uint().map(JsonValue::Num),
            Some(b't') => self.expect_literal(b"true", JsonValue::Bool),
            Some(b'f') => self.expect_literal(b"false", JsonValue::Bool),
            Some(b'n') => self.expect_literal(b"null", JsonValue::Null),
            Some(b'-') => Err(OriginMapError::new(format!(
                "negative number at byte {} is not valid in source-origin map",
                self.pos
            ))),
            Some(other) => Err(OriginMapError::new(format!(
                "malformed JSON: unexpected byte '{}' at byte {}",
                other as char, self.pos
            ))),
            None => Err(OriginMapError::new("malformed JSON: unexpected end of input")),
        };
        self.depth -= 1;
        res
    }

    fn expect_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, OriginMapError> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(OriginMapError::new(format!("malformed JSON: invalid literal at byte {}", self.pos)))
        }
    }

    fn parse_uint(&mut self) -> Result<u64, OriginMapError> {
        let start = self.pos;
        if self.bytes[self.pos] == b'0' {
            self.pos += 1;
            if matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(OriginMapError::new(format!("malformed JSON: leading zero at byte {start}")));
            }
        } else {
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'.' | b'e' | b'E')) {
            return Err(OriginMapError::new(format!(
                "malformed JSON: fractional/exponent number at byte {start} is not allowed"
            )));
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| OriginMapError::new("invalid UTF-8 in number"))?;
        s.parse::<u64>().map_err(|_| OriginMapError::new(format!("integer overflow at byte {start}")))
    }

    fn parse_string(&mut self) -> Result<String, OriginMapError> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| OriginMapError::new("malformed JSON: unterminated escape"))?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = self
                            .bytes
                            .get(self.pos..self.pos + 4)
                            .ok_or_else(|| OriginMapError::new("malformed JSON: truncated \\u escape"))?;
                        let s = std::str::from_utf8(hex)
                            .map_err(|_| OriginMapError::new("malformed JSON: invalid \\u escape"))?;
                        let code = u32::from_str_radix(s, 16)
                            .map_err(|_| OriginMapError::new("malformed JSON: invalid hex in \\u escape"))?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| OriginMapError::new("malformed JSON: invalid Unicode scalar in \\u"))?;
                        out.push(ch);
                        self.pos += 4;
                    }
                    _ => {
                        return Err(OriginMapError::new(format!("malformed JSON: unknown escape '\\{}'", esc as char)));
                    }
                }
            } else if b < 0x20 {
                return Err(OriginMapError::new(format!(
                    "malformed JSON: unescaped control character at byte {}",
                    self.pos
                )));
            } else {
                let rest = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| OriginMapError::new("malformed JSON: invalid UTF-8"))?;
                let ch = rest.chars().next().expect("non-empty");
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(OriginMapError::new("malformed JSON: unterminated string"))
    }

    fn parse_array(&mut self) -> Result<JsonValue, OriginMapError> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Arr(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Arr(items));
                }
                _ => {
                    return Err(OriginMapError::new(format!(
                        "malformed JSON: expected ',' or ']' at byte {}",
                        self.pos
                    )));
                }
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, OriginMapError> {
        self.pos += 1; // '{'
        let mut map = HashMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Obj(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(OriginMapError::new(format!("malformed JSON: expected string key at byte {}", self.pos)));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(OriginMapError::new(format!(
                    "malformed JSON: expected ':' after key `{key}` at byte {}",
                    self.pos
                )));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            if map.insert(key.clone(), val).is_some() {
                return Err(OriginMapError::new(format!("malformed JSON: duplicate key `{key}` in object")));
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Obj(map));
                }
                _ => {
                    return Err(OriginMapError::new(format!(
                        "malformed JSON: expected ',' or '}}' at byte {}",
                        self.pos
                    )));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DiagnosticFormat, RenderOptions};

    #[test]
    fn valid_origin_map_remaps_cli_and_json_while_preserving_generated_location() {
        let mut sources = SourceMap::default();
        let tpl_text = "route \"/home\" {\n    count = \"oops\"\n}\n";
        let gen_text = "fn handler() {\n    let count: i32 = \"oops\"\n}\n";
        let _tpl_id = sources.add("templates/home.tpl".into(), tpl_text.into());
        let gen_id = sources.add("gen/home.ct".into(), gen_text.into());
        let sidecar = r#"{
            "version": 1,
            "generated": "gen/home.ct",
            "mappings": [
                {
                    "generated_line": 2,
                    "generated_column": 22,
                    "generated_end_line": 2,
                    "generated_end_column": 28,
                    "source": "../templates/home.tpl",
                    "source_line": 2,
                    "source_column": 13,
                    "source_end_line": 2,
                    "source_end_column": 19,
                    "label": "route field `count`"
                }
            ]
        }"#;
        sources.add_origin_map(gen_id, sidecar.into());

        let mut diags = Diagnostics::default();
        let lo = gen_text.find("\"oops\"").unwrap() as u32;
        let hi = lo + "\"oops\"".len() as u32;
        diags
            .error(Code::TYPE_MISMATCH, Span::new(gen_id, lo, hi), "expected `i32`, found `str`")
            .label(Span::new(gen_id, lo, hi), "expected `i32`");

        diags.apply_origin_maps(&mut sources);

        let human = diags
            .render_with(&sources, &RenderOptions { format: DiagnosticFormat::Human, width: 0, ..Default::default() })
            .text;
        assert!(human.contains("templates/home.tpl:2:13"), "human output missing original template location:\n{human}");
        assert!(human.contains("gen/home.ct:2:22"), "human output hid generated location:\n{human}");
        assert!(human.contains("route field `count`"), "human output missing mapping label:\n{human}");

        let json =
            diags.render_with(&sources, &RenderOptions { format: DiagnosticFormat::Json, ..Default::default() }).text;
        assert!(json.contains("\"file\":\"templates/home.tpl\""), "JSON missing template file:\n{json}");
        assert!(json.contains("\"file\":\"gen/home.ct\""), "JSON missing generated related file:\n{json}");
        assert!(json.contains("\"related\":[{"), "JSON missing related array:\n{json}");
    }

    #[test]
    fn rejects_malformed_and_out_of_range_mappings() {
        let gen_file = SourceFile::new("gen/a.ct".into(), "fn main() {}\n".into());

        // Malformed JSON
        let err = parse_and_validate_origin_map("{bad json", &gen_file, None, |_| Ok(Arc::from(""))).unwrap_err();
        assert!(err.message.contains("malformed JSON"));

        // Unsupported version
        let err =
            parse_and_validate_origin_map(r#"{"version":2,"mappings":[]}"#, &gen_file, None, |_| Ok(Arc::from("")))
                .unwrap_err();
        assert!(err.message.contains("unsupported source-origin map version 2"));

        // Out-of-range generated line
        let bad_gen = r#"{"version":1,"mappings":[{"generated_line":99,"generated_column":1,"source":"a.tpl","source_line":1,"source_column":1}]}"#;
        let err = parse_and_validate_origin_map(bad_gen, &gen_file, None, |_| Ok(Arc::from("hi\n"))).unwrap_err();
        assert!(err.message.contains("line 99 is out of range"), "got: {}", err.message);

        // Out-of-range source column
        let bad_src = r#"{"version":1,"mappings":[{"generated_line":1,"generated_column":1,"source":"a.tpl","source_line":1,"source_column":50}]}"#;
        let err = parse_and_validate_origin_map(bad_src, &gen_file, None, |_| Ok(Arc::from("hi\n"))).unwrap_err();
        assert!(err.message.contains("column 50 is out of range"), "got: {}", err.message);
    }
}
