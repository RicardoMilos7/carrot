//! Package-local manifest constants. The generated source participates in the ordinary query,
//! library and object fingerprints, just like a generated features module (PKG32).
use super::{ModuleFile, PackageFiles, imports, lockfile};
use std::borrow::Cow;
use std::path::{Path, PathBuf};

pub(super) const MODULE: &str = "package_info";

pub(super) fn module(name: &str, version: Option<&str>) -> ModuleFile {
    let value = match version {
        None => "Option.None".to_owned(),
        Some(version) => {
            // TOML and Carrot share quote/backslash escapes, but braces in a Carrot literal must
            // also be doubled: manifest contents are data, never interpolation or executable code.
            let literal = lockfile::quote(version).replace('{', "{{").replace('}', "}}").replace('\r', "\\r");
            format!("Option.Some({literal})")
        }
    };
    ModuleFile {
        path: vec![MODULE.to_owned()],
        file: PathBuf::from(format!("<metadata of {name}>/package_info.ct")),
        text: Some(Cow::Owned(format!(
            "/// The declaring package's resolved manifest version; None if it has no version.\nconst version: Option<str> = {value}\n"
        ))),
    }
}

impl PackageFiles {
    /// True only for the compiler's generated PKG65 module, never a user's same-named source
    /// module, dependency or generated binding.
    pub fn uses_manifest_version(&self) -> bool {
        self.modules.iter().any(|m| self.is_version_module(m))
    }

    fn is_version_module(&self, m: &ModuleFile) -> bool {
        m.path == [MODULE]
            && m.text.is_some()
            && m.file == Path::new(&format!("<metadata of {}>/package_info.ct", self.name))
    }

    /// Build output can be the first source to import `package_info` or can supply its own module
    /// of that name. Keep the loader's precedence without moving any previously assigned indices.
    pub fn prepare_generated_metadata(&mut self, generated: &mut Vec<ModuleFile>) {
        if generated.is_empty() {
            return;
        }
        if let Some(at) = generated.iter().position(|m| m.path == [MODULE]) {
            if let Some(slot) = self.modules.iter().position(|m| self.is_version_module(m)) {
                self.modules[slot] = generated.remove(at);
            }
            return;
        }
        if self.name == MODULE
            || self.deps.iter().any(|(name, _)| name == MODULE)
            || self.modules.iter().chain(generated.iter()).any(|m| m.path.first().is_some_and(|p| p == MODULE))
        {
            return;
        }
        let Some(dir) = self.dir.as_deref() else { return };
        let files = generated.iter().map(|m| imports::SourceFile::new(m.file.clone())).collect::<Vec<_>>();
        if imports::of_package(dir, &files).into_iter().flatten().any(|names| names.iter().any(|s| s == MODULE)) {
            self.modules.push(module(&self.name, self.version.as_deref()));
        }
    }
}
