//! Package-owned source overlays for the freestanding browser target.

use super::{ModuleFile, is_ident};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(super) const DIRECTORY: &str = "src-browser";
const EXCLUSIONS: &str = "exclude.txt";

#[derive(Default)]
pub(super) struct Overlay {
    excluded: BTreeSet<Vec<String>>,
    files: BTreeMap<Vec<String>, PathBuf>,
}

impl Overlay {
    pub(super) fn load(package: &Path) -> Result<Self, String> {
        let root = package.join(DIRECTORY);
        let mut overlay = Self::default();
        let kind = match std::fs::symlink_metadata(&root) {
            Ok(info) => info.file_type(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(overlay),
            Err(e) => return Err(format!("cannot inspect {}: {e}", root.display())),
        };
        if !kind.is_dir() {
            return Err(format!("{} must be a regular source directory, not a symlink", root.display()));
        }
        let exclusions = root.join(EXCLUSIONS);
        match std::fs::symlink_metadata(&exclusions) {
            Ok(info) if info.is_file() => {
                let text = std::fs::read_to_string(&exclusions)
                    .map_err(|e| format!("cannot read {}: {e}", exclusions.display()))?;
                for (line, entry) in text.lines().enumerate() {
                    let entry = entry.split('#').next().unwrap_or_default().trim();
                    if entry.is_empty() {
                        continue;
                    }
                    let parts = entry.split('.').map(str::to_string).collect::<Vec<_>>();
                    validate(&parts).map_err(|e| format!("{}:{}: {e}", exclusions.display(), line + 1))?;
                    let source = parts.iter().fold(package.join("src"), |dir, part| dir.join(part));
                    if !source.with_extension("ct").is_file() {
                        return Err(format!("{}:{}: no baseline module `{entry}`", exclusions.display(), line + 1));
                    }
                    if !overlay.excluded.insert(parts) {
                        return Err(format!("{}:{}: duplicate module `{entry}`", exclusions.display(), line + 1));
                    }
                }
            }
            Ok(_) => return Err(format!("{} must be a regular file, not a symlink", exclusions.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("cannot inspect {}: {e}", exclusions.display())),
        }
        read_sources(&root, &mut Vec::new(), &mut overlay.files)?;
        Ok(overlay)
    }

    pub(super) fn apply(self, modules: &mut Vec<ModuleFile>) {
        modules.retain(|module| self.includes(&module.path));
        modules.extend(self.files.into_iter().map(|(path, file)| ModuleFile { path, file, text: None }));
        modules.sort_by(|a, b| a.path.cmp(&b.path));
    }

    pub(super) fn includes(&self, name: &[String]) -> bool {
        !self.excluded.contains(name) && !self.files.contains_key(name)
    }

    pub(super) fn files(&self) -> impl Iterator<Item = &PathBuf> {
        self.files.values()
    }
}

fn validate(path: &[String]) -> Result<(), String> {
    if path.iter().any(|part| !is_ident(part)) || matches!(path[0].as_str(), "bin" | "main") {
        return Err(format!(
            "invalid browser module path `{}`: use dotted module identifiers, not a binary target",
            path.join(".")
        ));
    }
    Ok(())
}

fn read_sources(
    dir: &Path,
    prefix: &mut Vec<String>,
    files: &mut BTreeMap<Vec<String>, PathBuf>,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
        if kind.is_symlink() {
            return Err(format!("browser source {} must not be a symlink", path.display()));
        }
        let file_name = entry.file_name();
        let name = file_name.to_str().ok_or_else(|| format!("{} is not valid UTF-8", path.display()))?;
        if kind.is_dir() {
            prefix.push(name.to_string());
            validate(prefix)?;
            read_sources(&path, prefix, files)?;
            prefix.pop();
        } else if let Some(stem) = name.strip_suffix(".ct") {
            if !kind.is_file() {
                return Err(format!("browser source {} must be a regular file", path.display()));
            }
            prefix.push(stem.to_string());
            validate(prefix)?;
            files.insert(prefix.clone(), path);
            prefix.pop();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Package(PathBuf);

    impl Package {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "carrot-browser-sources-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::create_dir(dir.join("src")).unwrap();
            fs::create_dir(dir.join(DIRECTORY)).unwrap();
            Self(dir)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    impl Drop for Package {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn overlay_replaces_adds_and_excludes_by_exact_module_name() {
        let p = Package::new();
        p.write("src/desktop.ct", "");
        p.write("src/desktop_extra.ct", "");
        p.write("src/pkg.ct", "");
        p.write("src-browser/pkg.ct", "");
        p.write("src-browser/widget/drawing.ct", "");
        p.write("src-browser/exclude.txt", "# comment\ndesktop # native only\n");
        let mut files = super::super::discover_modules_under(&p.0.join("src")).unwrap();
        let was = files.iter().map(|m| m.path.join(".")).collect::<Vec<_>>();
        assert_eq!(was, ["desktop", "desktop_extra", "pkg"]);
        Overlay::load(&p.0).unwrap().apply(&mut files);
        let now = files.iter().map(|m| m.path.join(".")).collect::<Vec<_>>();
        assert_eq!(now, ["desktop_extra", "pkg", "widget.drawing"]);
        assert_eq!(files[1].file, p.0.join("src-browser/pkg.ct"));
    }

    #[test]
    fn exclusion_list_refuses_bad_unknown_and_duplicate_module_names() {
        let p = Package::new();
        p.write("src/nested/native.ct", "");
        for (text, reason) in [
            ("../native\n", "invalid browser module path"),
            ("bin.native\n", "not a binary target"),
            ("nested.missing\n", "no baseline module"),
            ("nested.native\nnested.native\n", "duplicate module"),
        ] {
            p.write("src-browser/exclude.txt", text);
            let error = Overlay::load(&p.0).err().unwrap();
            assert!(error.contains(reason) && error.contains("exclude.txt:"), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn overlay_does_not_follow_symlinks() {
        let p = Package::new();
        p.write("src/shared.ct", "");
        std::os::unix::fs::symlink(p.0.join("src/shared.ct"), p.0.join("src-browser/shadow.ct")).unwrap();
        let error = Overlay::load(&p.0).err().unwrap();
        assert!(error.contains("must not be a symlink"), "{error}");
    }
}
