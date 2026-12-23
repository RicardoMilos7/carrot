//! Versioned, deterministic semantic index for independent Carrot tools (issue #1892).
//!
//! Exports symbols, declarations, references, and call sites with precise package-relative source spans
//! using stable string identifiers tied to `INDEX_SCHEMA_VERSION` rather than internal compiler IDs.
//! Source file contents and unrelated dependencies (including `std`) are excluded by default.

use std::collections::BTreeSet;
use std::path::Path;

use carrot_diag::{Json, SourceMap};

use crate::{Analysis, Db, DefinitionKind, Location};

/// Current schema version of the semantic index JSON format.
pub const INDEX_SCHEMA_VERSION: u64 = 1;

/// One precise, package-relative source span in the semantic index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexSpan {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub end_line: u32,
    pub end_column: u32,
    pub byte_start: u32,
    pub byte_end: u32,
}

/// A declared symbol in the semantic index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexSymbol {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub qualified: String,
    pub signature: String,
    pub span: IndexSpan,
}

/// A resolved symbol reference in the semantic index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexReference {
    pub symbol_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub at: IndexSpan,
    pub definition: Option<IndexSpan>,
}

/// A resolved call site in the semantic index.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IndexCall {
    pub caller: String,
    pub callee: String,
    pub at: IndexSpan,
    pub callee_span: Option<IndexSpan>,
}

/// Complete, deterministic semantic index for a single package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemanticIndex {
    pub schema_version: u64,
    pub package_name: String,
    pub files: Vec<String>,
    pub symbols: Vec<IndexSymbol>,
    pub references: Vec<IndexReference>,
    pub calls: Vec<IndexCall>,
}

fn normalize_rel_path(path: &str, package_root: Option<&Path>) -> Option<String> {
    // Exclude stdlib and external official packages by default.
    if path.starts_with("<std>") || path.starts_with("<packages>") {
        return None;
    }
    let p = Path::new(path);
    if let Some(root) = package_root {
        let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let candidate = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if let Ok(rel) = candidate.strip_prefix(&canonical_root) {
            return Some(rel.to_string_lossy().replace('\\', "/"));
        }
        if let Ok(rel) = p.strip_prefix(root) {
            return Some(rel.to_string_lossy().replace('\\', "/"));
        }
        // Outside package root: exclude unrelated dependency files by default.
        return None;
    }
    Some(path.replace('\\', "/"))
}

fn location_to_span(sources: &SourceMap, loc: &Location, package_root: Option<&Path>) -> Option<IndexSpan> {
    let rel = normalize_rel_path(&loc.path, package_root)?;
    let (line, column, end_line, end_column) = sources
        .iter()
        .find(|(_, sf)| sf.path == loc.path)
        .map(|(_, sf)| {
            let s = sf.position(loc.lo);
            let e = sf.position(loc.hi);
            (s.line, s.column, e.line, e.column)
        })
        .unwrap_or((1, 1, 1, 1));
    Some(IndexSpan { file: rel, line, column, end_line, end_column, byte_start: loc.lo, byte_end: loc.hi })
}

fn kind_name(kind: DefinitionKind) -> &'static str {
    match kind {
        DefinitionKind::Local => "local",
        DefinitionKind::Parameter => "parameter",
        DefinitionKind::Function => "function",
        DefinitionKind::Constant => "constant",
    }
}

fn stable_symbol_id(kind: &str, qualified: &str, span: &IndexSpan) -> String {
    format!("sym:{kind}:{qualified}:{}:{}:{}", span.file, span.line, span.column)
}

/// Builds a deterministic [`SemanticIndex`] for `package_root` from a completed [`Db`] and [`Analysis`].
///
/// Only files under `package_root` (when `Some`) are included; source contents and unrelated dependencies
/// are omitted by default.
pub fn build_index(db: &Db, analysis: &Analysis, package_name: &str, package_root: Option<&Path>) -> SemanticIndex {
    let sources = db.sources();
    let mut files_set = BTreeSet::new();
    for (_, sf) in sources.iter() {
        if let Some(rel) = normalize_rel_path(&sf.path, package_root) {
            files_set.insert(rel);
        }
    }

    let mut symbols = Vec::new();
    for func in analysis.functions() {
        if let Some(span) = location_to_span(sources, &func.location, package_root) {
            let short_name = func.qualified.rsplit('.').next().unwrap_or(&func.qualified).to_string();
            let signature = func.display.clone();
            let id = stable_symbol_id("function", &func.qualified, &span);
            symbols.push(IndexSymbol {
                id,
                kind: "function".to_string(),
                name: short_name,
                qualified: func.qualified.clone(),
                signature,
                span,
            });
        }
    }

    // Include local/parameter declarations per indexed file.
    for (_, sf) in sources.iter() {
        if normalize_rel_path(&sf.path, package_root).is_none() {
            continue;
        }
        for local in analysis.locals(&sf.path) {
            if let Some(span) = location_to_span(sources, &local.at, package_root) {
                let kind = if local.is_parameter { "parameter" } else { "local" };
                let id = stable_symbol_id(kind, &local.name, &span);
                symbols.push(IndexSymbol {
                    id,
                    kind: kind.to_string(),
                    name: local.name.clone(),
                    qualified: local.name.clone(),
                    signature: format!("{}: {}", local.name, local.ty),
                    span,
                });
            }
        }
    }

    // Include module declarations within the package.
    for module in db.modules() {
        if let Some(rel) = normalize_rel_path(&module.path, package_root) {
            let mod_name = if module.module.is_empty() { package_name.to_string() } else { module.module.join(".") };
            let span = IndexSpan {
                file: rel.clone(),
                line: 1,
                column: 1,
                end_line: 1,
                end_column: 1,
                byte_start: 0,
                byte_end: 0,
            };
            let id = stable_symbol_id("module", &mod_name, &span);
            symbols.push(IndexSymbol {
                id,
                kind: "module".to_string(),
                name: mod_name.clone(),
                qualified: mod_name.clone(),
                signature: format!("module {mod_name}"),
                span,
            });
        }
    }

    symbols.sort();
    symbols.dedup();

    let mut references = Vec::new();
    for occ in analysis.occurrences() {
        let Some(at) = location_to_span(sources, &occ.at, package_root) else { continue };
        let definition = occ.definition.as_ref().and_then(|d| location_to_span(sources, d, package_root));
        let kind = kind_name(occ.kind).to_string();
        let symbol_id = definition.as_ref().map(|def| stable_symbol_id(&kind, &occ.name, def));
        references.push(IndexReference { symbol_id, name: occ.name, kind, at, definition });
    }
    references.sort();
    references.dedup();

    let mut calls = Vec::new();
    for call in analysis.calls() {
        let Some(at) = location_to_span(sources, &call.at, package_root) else { continue };
        let callee_span = call.callee_location.as_ref().and_then(|l| location_to_span(sources, l, package_root));
        calls.push(IndexCall { caller: call.caller, callee: call.callee, at, callee_span });
    }
    calls.sort();
    calls.dedup();

    SemanticIndex {
        schema_version: INDEX_SCHEMA_VERSION,
        package_name: package_name.to_string(),
        files: files_set.into_iter().collect(),
        symbols,
        references,
        calls,
    }
}

fn span_json(span: &IndexSpan) -> Json {
    Json::obj([
        ("file", Json::str(span.file.as_str())),
        ("line", Json::Num(span.line.into())),
        ("column", Json::Num(span.column.into())),
        ("end_line", Json::Num(span.end_line.into())),
        ("end_column", Json::Num(span.end_column.into())),
        ("byte_start", Json::Num(span.byte_start.into())),
        ("byte_end", Json::Num(span.byte_end.into())),
    ])
}

impl SemanticIndex {
    /// Serializes this semantic index as deterministic JSON tied to `INDEX_SCHEMA_VERSION`.
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("schema_version", Json::Num(self.schema_version)),
            ("package", Json::str(self.package_name.as_str())),
            ("files", Json::Arr(self.files.iter().map(|f| Json::str(f.as_str())).collect())),
            (
                "symbols",
                Json::Arr(
                    self.symbols
                        .iter()
                        .map(|s| {
                            Json::obj([
                                ("id", Json::str(s.id.as_str())),
                                ("kind", Json::str(s.kind.as_str())),
                                ("name", Json::str(s.name.as_str())),
                                ("qualified", Json::str(s.qualified.as_str())),
                                ("signature", Json::str(s.signature.as_str())),
                                ("span", span_json(&s.span)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "references",
                Json::Arr(
                    self.references
                        .iter()
                        .map(|r| {
                            Json::obj([
                                ("symbol_id", r.symbol_id.as_deref().map_or(Json::Null, Json::str)),
                                ("name", Json::str(r.name.as_str())),
                                ("kind", Json::str(r.kind.as_str())),
                                ("at", span_json(&r.at)),
                                ("definition", r.definition.as_ref().map_or(Json::Null, span_json)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "calls",
                Json::Arr(
                    self.calls
                        .iter()
                        .map(|c| {
                            Json::obj([
                                ("caller", Json::str(c.caller.as_str())),
                                ("callee", Json::str(c.callee.as_str())),
                                ("at", span_json(&c.at)),
                                ("callee_span", c.callee_span.as_ref().map_or(Json::Null, span_json)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;

    #[test]
    fn deterministic_index_exports_symbols_refs_calls_without_source_contents() {
        let src =
            "fn add(a: i32, b: i32): i32 {\n    a + b\n}\n\nfn main() {\n    let x = add(1, 2)\n    let _ = x\n}\n";
        let mut db = Db::from_files(&[("src/main.ct", src)], Options::default()).expect("db");
        let analysis = db.analyze().expect("analysis");
        let idx1 = build_index(&db, &analysis, "demo", None);
        let idx2 = build_index(&db, &analysis, "demo", None);
        assert_eq!(idx1, idx2);

        let json_text = idx1.to_json().to_string();
        assert!(json_text.contains("\"schema_version\":1"));
        assert!(json_text.contains("\"package\":\"demo\""));
        assert!(json_text.contains("\"src/main.ct\""));
        assert!(
            idx1.symbols.iter().any(|s| s.kind == "function" && (s.name == "add" || s.name.ends_with(".add"))),
            "symbols: {:?}",
            idx1.symbols
        );
        assert!(idx1.calls.iter().any(|c| c.callee.ends_with("add")));
        assert!(!idx1.references.is_empty());
        // Source contents and stdlib paths must not be embedded.
        assert!(!json_text.contains("let x = add(1, 2)"));
        assert!(!json_text.contains("<std>"));
    }
}
