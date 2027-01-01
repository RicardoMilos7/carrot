//! The npm resolver runs only the compiler's embedded scanner in Node, never npm scripts.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use carrot_lsp::json::Json;

use super::{
    Artifact, Context, Dependency, OptionValue, Origin, Prepared, cache_dir, json_array, json_text, locked_artifact,
    read_bounded,
};

const SOURCES: &[(&str, &[u8])] = &[
    ("prepare.mjs", include_bytes!("../../../../packages/javascript/npm/prepare.mjs")),
    ("adapter.mjs", include_bytes!("../../../../packages/javascript/npm/adapter.mjs")),
    ("bindings.mjs", include_bytes!("../../../../packages/javascript/npm/bindings.mjs")),
    ("registry.mjs", include_bytes!("../../../../packages/javascript/npm/registry.mjs")),
    ("semver.mjs", include_bytes!("../../../../packages/javascript/npm/semver.mjs")),
];

fn node() -> Result<PathBuf, String> {
    let configured = std::env::var_os("CARROT_NPM_NODE");
    let program = match configured.as_deref().filter(|s| !s.is_empty()) {
        None => ["node", "nodejs"].iter().find_map(|name| crate::linker::find_on_path(name)),
        Some(name) => {
            let path = PathBuf::from(name);
            if path.components().count() > 1 || path.is_absolute() {
                path.is_file().then_some(path)
            } else {
                name.to_str().and_then(crate::linker::find_on_path)
            }
        }
    }
    .ok_or("npm binding generation requires Node.js 20+ (set CARROT_NPM_NODE to its executable)")?;
    std::path::absolute(program).map_err(|e| format!("resolving npm Node.js executable: {e}"))
}

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("npm path is not UTF-8: {}", path.display()))
}

fn checked_file(path: &str, root: &Path) -> Result<PathBuf, String> {
    let candidate = PathBuf::from(path);
    let rel = candidate.strip_prefix(root).map_err(|_| "npm generated file outside the cache")?;
    let parts: Vec<_> = rel.components().collect();
    if parts.is_empty() {
        return Err("missing npm generated file name".into());
    }
    let mut at = root.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        let std::path::Component::Normal(name) = part else {
            return Err("unsafe npm generated path".into());
        };
        at.push(name);
        let m = fs::symlink_metadata(&at).map_err(|err| format!("cannot inspect {}: {err}", at.display()))?;
        if if i + 1 == parts.len() { !m.is_file() } else { !m.is_dir() } {
            return Err(format!("npm cache path is not a plain file or directory: {}", at.display()));
        }
    }
    Ok(candidate)
}

fn text_value(value: &Json) -> Result<&str, String> {
    value.as_str().ok_or_else(|| "invalid npm response value".to_owned())
}

pub(super) fn prepare(dep: &Dependency, cx: &Context<'_>) -> Result<Prepared, String> {
    let mut options = Json::obj();
    for (key, value) in &dep.options {
        if !matches!(key.as_str(), "registry" | "types" | "export") {
            return Err(format!("unknown npm dependency option `{key}`; expected registry, types or export"));
        }
        match value {
            OptionValue::Text(value) => options.set(key, value.as_str()),
            OptionValue::Flag(false) if key == "types" => options.set(key, false),
            _ => {
                return Err(format!(
                    "npm option `{key}` must be a string{}",
                    if key == "types" { " or false" } else { "" }
                ));
            }
        }
    }
    let artifacts_cache = cache_dir(cx.project, Path::new("target/carrot/foreign/v1/artifacts/npm"))?;
    let temp = crate::TempDir::new().map_err(|e| format!("staging npm manifest tools: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temp.path, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("securing npm manifest tools: {e}"))?;
    }
    for (name, body) in SOURCES {
        fs::write(temp.path.join(name), body).map_err(|e| format!("staging npm compiler helper {name}: {e}"))?;
    }
    let spec = temp.path.join("request.json");
    let answer = temp.path.join("response.json");
    let request = Json::obj()
        .with("alias", dep.alias.as_str())
        .with("package", dep.package.as_str())
        .with("version", dep.version.as_str())
        .with("target", cx.target)
        .with("options", options)
        .with("locked", cx.locked)
        .with("offline", cx.offline)
        .with("build", cx.build)
        .with("bundle", super::bundle::enabled() && cx.build)
        .with("artifacts", path_text(&artifacts_cache)?)
        .with("output", path_text(cx.cache)?)
        .with("previous", Json::Arr(cx.previous.iter().map(locked_artifact).collect()));
    fs::write(&spec, request.to_text()).map_err(|e| format!("writing npm resolver request: {e}"))?;
    let node = node()?;
    let status = Command::new(&node)
        // Preloads may execute arbitrary code, defeating a static prepare/check.
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .env_remove("NODE_V8_COVERAGE")
        .current_dir(&temp.path)
        .stdin(Stdio::null())
        .arg("--")
        .arg(temp.path.join("prepare.mjs"))
        .arg(&spec)
        .arg(&answer)
        .output()
        .map_err(|e| format!("starting {}: {e}", node.display()))?;
    if !status.status.success() {
        let stderr = String::from_utf8_lossy(&status.stderr[..status.stderr.len().min(4096)]);
        return Err(format!("npm preparation failed ({}): {}", status.status, stderr.trim()));
    }
    let answer = read_bounded(&answer, 8 * 1024 * 1024)?;
    let response = Json::parse(std::str::from_utf8(&answer).map_err(|_| "npm generated response must be UTF-8")?)?;
    if super::bundle::enabled() && cx.build {
        let bundle = response.get("bundle");
        let stamp = json_text(bundle, "stamp")?;
        if stamp.len() != 64 || !stamp.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid npm bundle stamp".into());
        }
        let mut files = std::collections::BTreeMap::new();
        for row in json_array(bundle, "files", 65536)? {
            if files.insert(json_text(row, "path")?.to_owned(), json_text(row, "sha256")?.to_owned()).is_some() {
                return Err("duplicate npm bundle asset".into());
            }
        }
        let base = cache_dir(cx.cache, Path::new(stamp))?;
        super::bundle::stage(&format!("npm-{}-{stamp}", dep.alias), &base, &files)?;
    }
    let mut artifacts = vec![];
    for item in json_array(&response, "artifacts", 512)? {
        artifacts.push(Artifact {
            package: json_text(item, "package")?.to_owned(),
            version: json_text(item, "version")?.to_owned(),
            source: json_text(item, "source")?.to_owned(),
            sha256: json_text(item, "sha256")?.to_owned(),
            dependencies: json_array(item, "dependencies", 512)?
                .iter()
                .map(|j| text_value(j).map(str::to_owned))
                .collect::<Result<_, _>>()?,
            nuget: None,
        });
    }
    let inputs = json_array(&response, "inputs", 769)?
        .iter()
        .map(|j| {
            let path = text_value(j)?;
            let root = if Path::new(path).starts_with(&artifacts_cache) { &artifacts_cache } else { cx.cache };
            checked_file(path, root)
        })
        .collect::<Result<_, _>>()?;
    let origin = response
        .get("origin")
        .as_str()
        .map(|file| checked_file(file, cx.cache).map(|p| carrot_query::package::source_path_text(&p)))
        .transpose()?;
    let browser = response.get("browser").as_str().map(|file| checked_file(file, cx.cache)).transpose()?;
    let origins = json_array(&response, "origins", 8192)?
        .iter()
        .map(|record| {
            let item = json_text(record, "item")?.to_owned();
            let path = checked_file(json_text(record, "file")?, cx.cache)?;
            let line = record.get("line").as_u32().filter(|n| *n > 0).ok_or("invalid npm source line")?;
            let column = record.get("column").as_u32().filter(|n| *n > 0).ok_or("invalid npm source column")?;
            Ok::<_, String>(Origin { item, path, line, column })
        })
        .collect::<Result<_, _>>()?;
    Ok(Prepared {
        source: json_text(&response, "source")?.to_owned(),
        artifacts,
        origin,
        origins,
        inputs,
        browser,
        ..Prepared::default()
    })
}
