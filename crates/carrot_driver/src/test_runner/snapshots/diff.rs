//! Lazy, pure snapshot rendering with the official Carrot diff package (#585).
//! Only the fixed sources built into the compiler are checked or interpreted.

use carrot_query::package::{ModuleFile, PackageFiles, in_memory};
use carrot_query::{Db, Edition, Options};
use carrot_tir::{FuncId, Program};
use std::borrow::Cow;
use std::path::PathBuf;

const SOURCES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/snapshot_diff_sources.rs"));
const ADAPTER: &str = include_str!("snapshot_diff.ct");
// Keep both renderers bounded; the Rust compatibility renderer retains a quadratic Myers trace.
const MAX_BYTES: usize = 256 * 1024;
const MAX_LINES: usize = 2048;
const OMITTED: &str = "snapshot diff omitted: too large to display (limit: 256 KiB and 2048 lines combined)\n";

struct PackageRenderer {
    program: Program,
    render: FuncId,
}

impl PackageRenderer {
    fn new() -> Option<Self> {
        if SOURCES.is_empty() {
            return None;
        }
        // Open a blank workspace first: implicit imports must not resolve anything from disk.
        let mut workspace = in_memory([("main.ct", "")]).ok()?;
        let root = workspace.entry_package;
        let std = workspace.packages.iter().position(|pkg| pkg.name == "std")?;
        let diff = workspace.packages.len();
        workspace.packages[root].deps.push(("diff".to_string(), diff));
        workspace.packages[root].modules[workspace.entry_module].text = Some(Cow::Borrowed(ADAPTER));
        let modules = SOURCES
            .iter()
            .map(|&(name, text)| ModuleFile {
                path: vec![name.trim_end_matches(".ct").to_owned()],
                file: PathBuf::from(format!("<snapshot-diff>/{name}")),
                text: Some(Cow::Borrowed(text)),
            })
            .collect();
        workspace.packages.push(PackageFiles {
            name: "diff".to_owned(),
            version: None,
            dir: None,
            modules,
            deps: vec![("std".to_string(), std)],
            build_allow: Vec::new(),
            link_libs: Vec::new(),
            executable: Default::default(),
            root_module: SOURCES.iter().position(|(name, _)| *name == "diff.ct"),
            lint: Vec::new(),
            lib: Vec::new(),
            rust: Default::default(),
            edition: Edition::E2027,
        });
        // Do not load any on-disk bundle or let build scripts participate.
        let mut db = Db::from_workspace(
            &workspace,
            &Default::default(),
            Options { no_cache: true, lazy_methods: false, every_const: false, jobs: 1, ..Options::default() },
        )
        .ok()?;
        let analysis = db.analyze().ok()?;
        if analysis.diagnostics.has_errors() {
            return None;
        }
        let program = analysis.program?;
        let (render, _) = program
            .functions
            .made()
            .find(|(_, f)| f.name == "render_snapshot_diff" || f.name.ends_with(".render_snapshot_diff"))?;
        Some(Self { program, render: FuncId(render) })
    }

    fn render(&self, before: &str, after: &str) -> Option<String> {
        carrot_interp::eval_text_call(&self.program, self.render, &[before, after], Default::default())
    }
}

/// One renderer per snapshot pass; checking is deferred until the first displayed mismatch, and a
/// failed initialization is remembered. Matching snapshots and `--bless` never initialize it.
#[derive(Default)]
pub(super) struct Renderer {
    official: Option<Option<PackageRenderer>>,
}

impl Renderer {
    pub(super) fn render(&mut self, before: Option<&str>, after: &str) -> String {
        if before.unwrap_or_default().len().saturating_add(after.len()).saturating_add(2) > MAX_BYTES
            || before.map_or(0, |text| text.bytes().filter(|&b| b == b'\n').count() + 1)
                + after.bytes().filter(|&b| b == b'\n').count()
                + 1
                > MAX_LINES
        {
            return OMITTED.to_string();
        }
        // Exact snapshot content is unchanged. Add one display-only LF as the previous renderer did.
        let before = before.map(|text| format!("{text}\n")).unwrap_or_default();
        let after = format!("{after}\n");
        self.official
            .get_or_insert_with(PackageRenderer::new)
            .as_ref()
            .and_then(|renderer| renderer.render(&before, &after))
            .unwrap_or_else(|| carrot_lint::unified_diff("snapshot", &before, &after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_official_snapshot_diff_renders_with_stable_headers() {
        if SOURCES.is_empty() {
            return;
        }
        let renderer = PackageRenderer::new().expect("check the embedded official diff package");
        let text = renderer.render("old\n", "new\n").expect("interpret its renderer");
        assert_eq!(text, "--- a/snapshot\n+++ b/snapshot\n@@ -1,1 +1,1 @@\n-old\n+new\n");
        assert_eq!(
            renderer.render("", "é {{value}}\n").unwrap(),
            "--- a/snapshot\n+++ b/snapshot\n@@ -0,0 +1,1 @@\n+é {{value}}\n"
        );
    }

    #[test]
    fn snapshot_diff_fallback_preserves_display_and_skips_oversize_input() {
        let mut renderer = Renderer { official: Some(None) };
        let text = renderer.render(Some("old"), "new");
        assert_eq!(text, "--- a/snapshot\n+++ b/snapshot\n@@ -1,1 +1,1 @@\n-old\n+new\n");
        let mut lazy = Renderer::default();
        assert_eq!(lazy.render(None, &"a\n".repeat(MAX_LINES)), OMITTED);
        assert_eq!(lazy.render(None, &"é".repeat(MAX_BYTES / 2)), OMITTED);
        assert!(lazy.official.is_none());
    }
}
