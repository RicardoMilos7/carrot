//! Static NuGet resolution and binding preparation. Direct SDK csc invocation never imports MSBuild assets.
mod generate;

use super::{
    Artifact, Context, Dependency, NugetPin, OptionValue, Prepared, atomic_write, cache_dir, digest, json_array,
    json_text, locked_artifact, read_bounded,
};
use carrot_lsp::json::Json;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const DEFAULT_SDK: &str = "8.0.428";
const DEFAULT_FEED: &str = "https://api.nuget.org/v3/index.json";
const RESOLVER: &str = include_str!("nuget/Resolver.cs");
const METADATA: &str = include_str!("nuget/Metadata.cs");
const HOST: &str = include_str!("nuget/Host.cs");
const RUNTIME_CONFIG: &[u8] = br#"{"runtimeOptions":{"tfm":"net8.0","framework":{"name":"Microsoft.NETCore.App","version":"8.0.0"},"rollForward":"LatestPatch"}}"#;
const JSON_LIMIT: usize = 4 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

fn text<'a>(dep: &'a Dependency, name: &str) -> Result<Option<&'a str>, String> {
    match dep.options.get(name) {
        None => Ok(None),
        Some(OptionValue::Text(v)) => Ok(Some(v)),
        _ => Err(format!("NuGet option {name:?} must be a string")),
    }
}
fn list<'a>(dep: &'a Dependency, name: &str) -> Result<&'a [String], String> {
    match dep.options.get(name) {
        None => Ok(&[]),
        Some(OptionValue::List(v)) => Ok(v),
        _ => Err(format!("NuGet option {name:?} must be a string array")),
    }
}
fn str_array(value: &[String]) -> Json {
    Json::Arr(value.iter().map(|s| Json::from(s.as_str())).collect())
}
fn array(value: &Json, name: &str, limit: usize) -> Result<Vec<String>, String> {
    json_array(value, name, limit)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or_else(|| format!("invalid NuGet {name} item")))
        .collect()
}
fn hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 15) as usize] as char);
    }
    result
}
fn safe_asset(value: &str) -> bool {
    value.len() <= 1024
        && value.split('/').count() == 3
        && value.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && !part.ends_with(['.', ' '])
                && !part.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '|' | '"' | '?' | '*'))
        })
        && (value.starts_with("ref/") || value.starts_with("lib/"))
        && value.to_ascii_lowercase().ends_with(".dll")
}

pub(super) fn parse_pin(value: &Json) -> Result<NugetPin, String> {
    let sha512 = json_text(value, "sha512")?;
    if sha512.len() != 128 || !sha512.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("invalid NuGet SHA-512 lock hash".into());
    }
    let reference_assets = array(value, "reference_assets", 1024)?;
    let runtime_assets = array(value, "runtime_assets", 1024)?;
    for assets in [&reference_assets, &runtime_assets] {
        if assets.iter().any(|a| !safe_asset(a))
            || assets.iter().collect::<BTreeSet<_>>().len() != assets.len()
            || !assets.windows(2).all(|w| w[0] < w[1])
        {
            return Err("invalid or unordered NuGet lock assets".into());
        }
    }
    let feed = json_text(value, "feed")?;
    let reference_framework = json_text(value, "reference_framework")?;
    let runtime_framework = json_text(value, "runtime_framework")?;
    if feed.len() > 4096
        || !(feed.starts_with("file:") || feed.starts_with("https://"))
        || feed.chars().any(char::is_control)
        || [reference_framework, runtime_framework]
            .iter()
            .any(|s| s.len() > 128 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')))
    {
        return Err("invalid NuGet lock feed or framework".into());
    }
    Ok(NugetPin {
        feed: feed.into(),
        sha512: sha512.into(),
        reference_framework: reference_framework.into(),
        runtime_framework: runtime_framework.into(),
        reference_assets,
        runtime_assets,
    })
}

fn parse_tool_artifacts(value: &Json) -> Result<Vec<Artifact>, String> {
    let mut artifacts = Vec::new();
    for item in json_array(value, "artifacts", 128)? {
        // The helper uses camelCase for its wire fields; the lock has stable snake_case metadata keys.
        let meta = item.get("nuget");
        let pin = Json::obj()
            .with("feed", meta.get("feed").clone())
            .with("sha512", meta.get("sha512").clone())
            .with("reference_framework", meta.get("referenceFramework").clone())
            .with("runtime_framework", meta.get("runtimeFramework").clone())
            .with("reference_assets", meta.get("referenceAssets").clone())
            .with("runtime_assets", meta.get("runtimeAssets").clone());
        artifacts.push(Artifact {
            package: json_text(item, "package")?.into(),
            version: json_text(item, "version")?.into(),
            source: json_text(item, "source")?.into(),
            sha256: json_text(item, "sha256")?.into(),
            dependencies: array(item, "dependencies", 4096)?,
            nuget: Some(parse_pin(&pin)?),
        });
    }
    Ok(artifacts)
}
fn tool_pin(a: &Artifact) -> Json {
    let mut value = locked_artifact(a);
    if let Some(n) = &a.nuget {
        value.set(
            "nuget",
            Json::obj()
                .with("feed", n.feed.as_str())
                .with("sha512", n.sha512.as_str())
                .with("referenceFramework", n.reference_framework.as_str())
                .with("runtimeFramework", n.runtime_framework.as_str())
                .with("referenceAssets", str_array(&n.reference_assets))
                .with("runtimeAssets", str_array(&n.runtime_assets)),
        );
    }
    value
}

struct Tools {
    dotnet: PathBuf,
    sdk: PathBuf,
    references: Vec<PathBuf>,
    version: String,
    reference_version: String,
}
fn find_dotnet() -> Result<PathBuf, String> {
    let executable = format!("dotnet{}", std::env::consts::EXE_SUFFIX);
    if let Some(explicit) = std::env::var_os("CARROT_DOTNET") {
        let path = PathBuf::from(explicit);
        if !path.is_absolute() || !path.is_file() {
            return Err("CARROT_DOTNET must name an absolute installed dotnet executable".into());
        }
        return path.canonicalize().map_err(|e| e.to_string());
    }
    if let Some(root) = std::env::var_os("DOTNET_ROOT") {
        let path = PathBuf::from(root).join(&executable);
        if path.is_file() {
            return path.canonicalize().map_err(|e| e.to_string());
        }
    }
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).filter(|p| p.is_absolute()) {
        let path = dir.join(&executable);
        if path.is_file() {
            return path.canonicalize().map_err(|e| e.to_string());
        }
    }
    Err("NuGet dependencies need a locally installed pinned .NET 8 SDK; set CARROT_DOTNET to dotnet (the compiler does not install it)".into())
}
impl Tools {
    fn new(version: &str) -> Result<Self, String> {
        if !version.starts_with("8.0.")
            || version.split('.').count() != 3
            || !version.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("NuGet sdk must be an exact .NET 8.0.xxx SDK version".into());
        }
        let dotnet = find_dotnet()?;
        let root = dotnet.parent().ok_or("dotnet has no installation directory")?;
        let sdk = root.join("sdk").join(version);
        if !sdk.join("Roslyn/bincore/csc.dll").is_file() {
            return Err(format!("NuGet requires SDK {version}; not installed beside {}", dotnet.display()));
        }
        let bundles = read_bounded(&sdk.join("Microsoft.NETCoreSdk.BundledVersions.props"), JSON_LIMIT)?;
        let text = std::str::from_utf8(&bundles).map_err(|_| "invalid SDK framework pack metadata")?;
        let reference_version = text
            .split("<KnownFrameworkReference Include=\"Microsoft.NETCore.App\"")
            .skip(1)
            .filter_map(|s| s.split_once("/>").map(|(entry, _)| entry))
            .find(|s| s.contains("TargetFramework=\"net8.0\""))
            .and_then(|s| {
                s.split_once("TargetingPackVersion=\"").and_then(|(_, v)| v.split_once('"').map(|(version, _)| version))
            })
            .ok_or("SDK has no pinned net8.0 targeting pack")?;
        if !reference_version.starts_with("8.0.")
            || !reference_version.split('.').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("SDK requested invalid net8.0 targeting pack version".into());
        }
        let dir = root.join("packs/Microsoft.NETCore.App.Ref").join(reference_version).join("ref/net8.0");
        let mut references = fs::read_dir(&dir)
            .map_err(|e| format!("SDK targeting pack {} unavailable: {e}", dir.display()))?
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        references.retain(|p| p.extension().is_some_and(|e| e == "dll"));
        references.sort();
        if references.len() < 50 || references.len() > 512 || !references.iter().all(|p| p.is_file()) {
            return Err("incomplete SDK net8.0 reference pack".into());
        }
        Ok(Self { dotnet, sdk, references, version: version.into(), reference_version: reference_version.into() })
    }
    fn run(&self, args: &[OsString], cwd: &Path, credential_env: Option<&str>, timeout: u64) -> Result<(), String> {
        let mut command = Command::new(&self.dotnet);
        command.args(args).current_dir(cwd).env_clear();
        for name in [
            "PATH",
            "SystemRoot",
            "SYSTEMROOT",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "no_proxy",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(name) = credential_env {
            if !name.starts_with("CARROT_NUGET_TOKEN")
                || name.len() > 128
                || !name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            {
                return Err("NuGet token-env must name a CARROT_NUGET_TOKEN[_...] environment variable".into());
            }
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("DOTNET_CLI_HOME", cwd)
            .env("HOME", cwd)
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
            .env("DOTNET_NOLOGO", "1")
            .env("DOTNET_ROOT", self.dotnet.parent().unwrap())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("cannot run pinned .NET SDK: {e}"))?;
        let collect = |pipe: Box<dyn Read + Send>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                pipe.take(OUTPUT_LIMIT as u64 + 1).read_to_end(&mut bytes).map(|_| bytes)
            })
        };
        let out = collect(Box::new(child.stdout.take().unwrap()));
        let err = collect(Box::new(child.stderr.take().unwrap()));
        let end = Instant::now() + Duration::from_secs(timeout);
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            if Instant::now() >= end {
                let _ = child.kill();
                let _ = child.wait();
                return Err("pinned .NET tool exceeded its deadline".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let join = |thread: std::thread::JoinHandle<std::io::Result<Vec<u8>>>| {
            thread.join().map_err(|_| "managed tool reader panicked".to_owned())?.map_err(|e| e.to_string())
        };
        let out = join(out)?;
        let err = join(err)?;
        if out.len() > OUTPUT_LIMIT || err.len() > OUTPUT_LIMIT {
            return Err("managed tool output exceeded bound".into());
        }
        if !status.success() {
            let message = if err.is_empty() { out } else { err };
            return Err(format!(
                "pinned .NET tool failed ({status}): {}",
                String::from_utf8_lossy(&message).chars().take(4000).collect::<String>()
            ));
        }
        Ok(())
    }
    fn compile(
        &self,
        cwd: &Path,
        sources: &[PathBuf],
        output: &Path,
        tools: bool,
        release: bool,
    ) -> Result<(), String> {
        let mut args = vec![
            "/nologo".to_string(),
            "/target:exe".into(),
            "/langversion:12".into(),
            "/nullable:enable".into(),
            "/deterministic+".into(),
            "/warnaserror+".into(),
            if release { "/optimize+".into() } else { "/optimize-".into() },
            format!("/out:{}", portable(output)?),
        ];
        for reference in &self.references {
            args.push(format!("/reference:{}", portable(reference)?));
        }
        if tools {
            for library in ["NuGet.Frameworks.dll", "NuGet.Versioning.dll"] {
                args.push(format!("/reference:{}", portable(&self.sdk.join(library))?));
            }
        }
        for source in sources {
            args.push(portable(source)?.to_owned());
        }
        if args.iter().any(|a| a.contains(['"', '\n', '\r', '\0'])) {
            return Err("unsupported character in .NET compiler input path".into());
        }
        let response = cwd.join("managed.rsp");
        atomic_write(&response, args.iter().map(|a| format!("\"{a}\"\n")).collect::<String>().as_bytes())?;
        self.run(
            &[self.sdk.join("Roslyn/bincore/csc.dll").into_os_string(), format!("@{}", portable(&response)?).into()],
            cwd,
            None,
            120,
        )
    }
}
fn portable(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("non-UTF8 managed path {}", path.display()))
}
fn checked_path(value: &str, root: &Path) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute()
        || !path.starts_with(root)
        || !path.strip_prefix(root).unwrap().components().all(|p| matches!(p, std::path::Component::Normal(_)))
    {
        return Err("managed helper returned a path outside its cache".into());
    }
    let mut current = root.to_path_buf();
    for part in path.strip_prefix(root).unwrap().components() {
        current.push(part);
        if fs::symlink_metadata(&current).map_err(|e| e.to_string())?.file_type().is_symlink() {
            return Err("managed cache contains a symlink".into());
        }
    }
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        return Err("managed helper input is not a regular file".into());
    }
    Ok(path)
}

pub(super) fn prepare(dep: &Dependency, cx: &Context<'_>) -> Result<Prepared, String> {
    if cx.target != carrot_tir::target::Target::host().triple() {
        return Err("NuGet's generated managed adapter must be prepared on its native desktop host target".into());
    }
    let allowed = ["sdk", "framework", "feeds", "exclusions", "classes", "token-env"];
    if let Some(key) = dep.options.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("unknown NuGet option {key:?}"));
    }
    let tools = Tools::new(text(dep, "sdk")?.unwrap_or(DEFAULT_SDK))?;
    let data_root = cache_dir(cx.cache, Path::new("package-data"))?;
    // Fresh trusted helper executable; never execute an arbitrary cached tool from a workspace/LSP.
    let temp = crate::TempDir::new().map_err(|e| e.to_string())?;
    let helper = temp.path.join("Helper.dll");
    let resolver = temp.path.join("Resolver.cs");
    let metadata = temp.path.join("Metadata.cs");
    atomic_write(&resolver, RESOLVER.as_bytes())?;
    atomic_write(&metadata, METADATA.as_bytes())?;
    tools.compile(&temp.path, &[resolver, metadata], &helper, true, true)?;
    for library in ["NuGet.Frameworks.dll", "NuGet.Versioning.dll"] {
        fs::copy(tools.sdk.join(library), temp.path.join(library)).map_err(|e| e.to_string())?;
    }
    atomic_write(&temp.path.join("Helper.runtimeconfig.json"), RUNTIME_CONFIG)?;
    let default_feeds = [DEFAULT_FEED.to_owned()];
    let feeds = match list(dep, "feeds")? {
        [] => default_feeds.as_slice(),
        other => other,
    };
    let token_env = text(dep, "token-env")?;
    let request = Json::obj()
        .with("project", portable(cx.project)?)
        .with("cache", portable(&data_root)?)
        .with("package", dep.package.as_str())
        .with("requirement", dep.version.as_str())
        .with("framework", text(dep, "framework")?.unwrap_or("net8.0"))
        .with("feeds", str_array(feeds))
        .with("exclusions", str_array(list(dep, "exclusions")?))
        .with("classes", str_array(list(dep, "classes")?))
        .with("tokenEnv", token_env.map_or(Json::Null, Json::from))
        .with("offline", cx.offline)
        .with("previous", Json::Arr(cx.previous.iter().map(tool_pin).collect()));
    let req = temp.path.join("request.json");
    let reply = temp.path.join("reply.json");
    atomic_write(&req, request.to_text().as_bytes())?;
    tools.run(
        &[helper.into_os_string(), req.into_os_string(), reply.clone().into_os_string()],
        &temp.path,
        token_env,
        180,
    )?;
    let bytes = read_bounded(&reply, JSON_LIMIT)?;
    let result = Json::parse_strict(std::str::from_utf8(&bytes).map_err(|_| "NuGet helper reply is not UTF-8")?)?;
    let artifacts = parse_tool_artifacts(&result)?;
    let mut inputs = array(&result, "inputs", 8192)?
        .iter()
        .map(|value| checked_path(value, &data_root))
        .collect::<Result<Vec<_>, _>>()?;
    let runtime = array(&result, "runtime", 1024)?;
    let mut runtime_assets = Vec::new();
    for value in runtime {
        let path = checked_path(&value, &data_root)?;
        let hash = digest(&read_bounded(&path, 64 * 1024 * 1024)?);
        runtime_assets.push(Json::obj().with("path", portable(&path)?).with("sha256", hash));
    }
    let data = Json::obj()
        .with("assemblies", Json::Arr(runtime_assets))
        .with("types", result.get("types").clone())
        .with("operations", result.get("operations").clone());
    let data_cs = format!(
        "internal static class GeneratedData {{ internal const string Hex = \"{}\"; }}\n",
        hex(data.to_text().as_bytes())
    );
    let key = digest(
        format!(
            "nuget-v1\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            tools.version,
            tools.reference_version,
            cx.target,
            cx.release,
            HOST,
            data_cs,
            portable(&tools.dotnet)?
        )
        .as_bytes(),
    );
    let host_dir = cache_dir(cx.cache, &Path::new("host").join(&key))?;
    let host = host_dir.join("Adapter.dll");
    let host_source = host_dir.join("Host.cs");
    let generated = host_dir.join("GeneratedData.cs");
    let config = host_dir.join("Adapter.runtimeconfig.json");
    atomic_write(&host_source, HOST.as_bytes())?;
    atomic_write(&generated, data_cs.as_bytes())?;
    atomic_write(&config, RUNTIME_CONFIG)?;
    if cx.build {
        let receipt = host_dir.join("adapter.sha256");
        let existing = read_bounded(&host, 64 * 1024 * 1024).ok();
        if !existing.as_ref().is_some_and(|data| read_bounded(&receipt, 64).is_ok_and(|h| h == digest(data).as_bytes()))
        {
            let compiled = temp.path.join("Adapter.dll");
            tools.compile(&temp.path, &[host_source.clone(), generated.clone()], &compiled, false, cx.release)?;
            let bytes = read_bounded(&compiled, 64 * 1024 * 1024)?;
            atomic_write(&host, &bytes)?;
            atomic_write(&receipt, digest(&bytes).as_bytes())?;
        }
        inputs.push(host.clone());
    }
    inputs.extend([host_source.clone(), generated.clone(), config]);
    let out = generate::bindings(&result, &tools.dotnet, &host, &data_root)?;
    let mut notes = array(&result, "notes", 4096)?;
    notes.extend(array(&result, "skipped", 4096)?);
    notes.extend(out.notes);
    let note_file = cx.cache.join("nuget-notes.txt");
    notes.sort();
    notes.dedup();
    atomic_write(&note_file, notes.join("\n").as_bytes())?;
    inputs.push(note_file.clone());
    let warning_note = (!notes.is_empty()).then(|| {
        format!(
            "NuGet: {} unsupported or non-runtime declarations/assets; details: {}",
            notes.len(),
            note_file.display()
        )
    });
    if let Some(note) = &warning_note {
        eprintln!("note: {note}");
    }
    Ok(Prepared {
        source: carrot_fmt::format_source(&out.source, &carrot_fmt::Options::default())
            .map_err(|e| format!("invalid generated NuGet binding: {e:?}"))?,
        artifacts,
        origins: out.origins,
        warning_note,
        inputs,
        ..Prepared::default()
    })
}
