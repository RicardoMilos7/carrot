//! Compile generated entry glue in an authored module without copying it out of its package.
//! The appended source is deliberately not a replacement file: source-relative embeds,
//! projections, package dependencies and diagnostics still belong to the unchanged entry.
use crate::{EntryMode, package};
use carrot_diag::{Diagnostics, FileId, SourceMap, Span};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

pub(crate) struct Entry {
    source: PathBuf,
    suffix: PathBuf,
    authored: String,
    generated: String,
    pub(crate) package: Option<PathBuf>,
}

pub(crate) fn package_dir(source: &Path) -> Option<PathBuf> {
    let source = source.canonicalize().ok()?;
    let parent = source.parent()?;
    let dir = parent.ancestors().find(|dir| dir.join("carrot.toml").is_file())?;
    if source.starts_with(dir.join("src")) || dir == parent {
        return Some(dir.to_owned());
    }
    // Also honor a package's explicitly registered binaries outside src/.
    // Other loose examples/fixtures still use their own script manifest.
    let manifest = package::parse_manifest(&dir.join("carrot.toml")).ok()?;
    manifest
        .bins
        .iter()
        .filter_map(|bin| bin.path.as_ref())
        .any(|p| dir.join(p).canonicalize().is_ok_and(|bin| bin == source))
        .then(|| dir.to_owned())
}

impl Entry {
    pub(crate) fn read(source: &Path, suffix: &Path) -> Result<Self, String> {
        let read = |p: &Path, max: u64| -> Result<(PathBuf, String), String> {
            let path = p.canonicalize().map_err(|why| format!("{}: {why}", p.display()))?;
            let metadata = std::fs::metadata(&path).map_err(|why| format!("{}: {why}", path.display()))?;
            if !metadata.is_file() || metadata.len() > max {
                return Err(format!(
                    "--entry-append: expected a regular file of at most {max} bytes: {}",
                    path.display()
                ));
            }
            let text = std::fs::read_to_string(&path).map_err(|why| format!("{}: {why}", path.display()))?;
            Ok((path, text))
        };
        let (source, authored) = read(source, 128 * 1024 * 1024)?;
        let (suffix, generated) = read(suffix, 4 * 1024 * 1024)?;
        if suffix == source || source.extension().is_none_or(|ext| ext != "ct") {
            return Err("--entry-append needs a .ct input and a separate generated file".into());
        }
        let package = package_dir(&source);
        Ok(Self { source, suffix, authored, generated, package })
    }

    pub(crate) fn workspace(
        &self,
        mode: EntryMode,
        features: &package::FeatureRequest,
    ) -> Result<package::Workspace, String> {
        if let Some(dir) = &self.package {
            package::load_generated_entry(dir, &self.source, mode, features)
        } else {
            package::load_selected(&self.source, mode, features)
        }
    }

    pub(crate) fn install(self, ws: &mut package::Workspace) -> Origin {
        let mut joined = self.authored;
        // Parse the input on its own first. A missing brace must point at the
        // authored EOF instead of consuming the first generated declaration.
        let mut syntax = Diagnostics::default();
        let _ = carrot_syntax::parse(FileId(0), &joined, &mut syntax);
        let boundary = joined.len() as u32 + 1;
        if !syntax.has_errors() {
            joined.push('\n');
            joined.push_str(&self.generated);
        }
        let id = ws.packages[..ws.entry_package].iter().map(|p| p.modules.len()).sum::<usize>() + ws.entry_module;
        ws.packages[ws.entry_package].modules[ws.entry_module].text = Some(Cow::Owned(joined));
        Origin { file: FileId(id as u32), boundary, path: self.suffix, text: self.generated }
    }
}

pub(crate) struct Origin {
    file: FileId,
    boundary: u32,
    path: PathBuf,
    text: String,
}

impl Origin {
    pub(crate) fn remap(self, sources: &mut SourceMap, diagnostics: &mut Diagnostics) {
        if diagnostics.iter().next().is_none() {
            return;
        }
        let mut synthetic = None;
        for diagnostic in diagnostics.iter_mut() {
            diagnostic.for_each_span_mut(&mut |span| {
                if span.file == self.file && span.lo >= self.boundary {
                    let id = *synthetic
                        .get_or_insert_with(|| sources.add(package::source_path_text(&self.path), self.text.clone()));
                    *span = Span::new(id, span.lo - self.boundary, span.hi.saturating_sub(self.boundary));
                }
            });
        }
    }
}
