//! Registry crates grow the existing Rust-to-Carrot interface; it remains a
//! C-ABI projection, not a way to invoke arbitrary Rust generics or Futures.

mod archive;
mod index;
mod registry;
mod solve;

use super::{Artifact, Context, Dependency, OptionValue, Origin, Prepared, cache_dir, read_bounded};
use crate::rust_interop::{self, Vendor};
use carrot_lsp::json::Json;
use carrot_query::semver::Version;
use carrot_tir::target::Target;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

const MAX_SOURCE: usize = 8 * 1024 * 1024;
const CACHE_ABI: &str = "rust-registry-v6";
const DEFERRED: &str =
    "// The Rust dependency is pinned. Run a trusted native carrot build to generate its ABI binding.\n";

struct Options<'a> {
    registry: &'a str,
    features: BTreeSet<String>,
    default_features: bool,
    instances: Vec<carrot_rustgen::Instantiation>,
    asynchronous: Vec<carrot_rustgen::AsyncBinding>,
    async_runtime: carrot_rustgen::AsyncRuntime,
}

impl<'a> Options<'a> {
    fn new(dep: &'a Dependency) -> Result<Self, String> {
        for (key, value) in &dep.options {
            match (key.as_str(), value) {
                ("registry" | "async-runtime", OptionValue::Text(_))
                | ("features" | "instantiate" | "async", OptionValue::List(_))
                | ("default-features", OptionValue::Flag(_)) => {}
                _ => return Err(format!("unsupported Rust registry dependency option or type `{key}`")),
            }
        }
        let features = dep.list("features").iter().cloned().collect::<BTreeSet<_>>();
        for feature in &features {
            if feature.is_empty()
                || feature.len() > 128
                || feature.contains(['\n', '\r', '\0', ' ', '\t'])
                || feature.starts_with("dep:")
            {
                return Err(format!("invalid Rust registry feature `{feature}`"));
            }
        }
        let async_runtime = match dep.text("async-runtime").unwrap_or("caller") {
            "caller" => carrot_rustgen::AsyncRuntime::Caller,
            "tokio" if !dep.list("async").is_empty() => carrot_rustgen::AsyncRuntime::Tokio,
            "tokio" => return Err("`async-runtime = \"tokio\"` requires at least one async binding".into()),
            runtime => return Err(format!("unsupported Rust async runtime `{runtime}`; expected `caller` or `tokio`")),
        };
        Ok(Self {
            registry: dep.text("registry").unwrap_or(registry::OFFICIAL_INDEX),
            features,
            default_features: dep.flag("default-features").unwrap_or(true),
            instances: dep
                .list("instantiate")
                .iter()
                .map(|request| carrot_rustgen::Instantiation::parse(request))
                .collect::<Result<Vec<_>, _>>()?,
            async_runtime,
            asynchronous: dep
                .list("async")
                .iter()
                .map(|request| carrot_rustgen::AsyncBinding::parse(request))
                .collect::<Result<Vec<_>, _>>()?,
        })
    }

    fn cargo(&self, alias: &str, package: &str, version: &str) -> String {
        let quoted = |s: &str| Json::Str(s.to_string()).to_text();
        let features = self.features.iter().map(|f| quoted(f)).collect::<Vec<_>>().join(", ");
        format!(
            "{alias} = {{ package = {}, version = {}, default-features = {}, features = [{features}] }}",
            quoted(package),
            quoted(&format!("={version}")),
            self.default_features,
        )
    }
}

pub(super) fn prepare(dep: &Dependency, cx: &Context<'_>) -> Result<Prepared, String> {
    let opts = Options::new(dep)?;
    index::validate_name(&dep.package)?;
    let manifest = carrot_query::package::parse_manifest(&cx.project.join("carrot.toml"))?;
    let toolchain = manifest.rust.toolchain.ok_or("add an exact `[rust] toolchain` pin (for example 1.100.0)")?;
    if !rust_interop::is_exact_version(&toolchain) {
        return Err(format!("Rust registry toolchain `{toolchain}` must be an exact major.minor.patch pin"));
    }
    let rust_version = Version::parse(&toolchain)?;
    if cx.build && cx.target != Target::host().triple() {
        return Err(format!(
            "Rust registry shims must be built on a native `{}` host; cross-linking from `{}` is not supported",
            cx.target,
            Target::host().triple()
        ));
    }
    let registry_cache = cache_dir(cx.project, Path::new("target/carrot/foreign/v1/crates-artifacts"))?;
    let mut registry = registry::Registry::new(opts.registry, &registry_cache, cx.offline, !cx.previous.is_empty())?;
    let pins = cx
        .previous
        .iter()
        .map(|a| {
            let name = a.package.split('@').next().unwrap_or(&a.package).to_ascii_lowercase();
            ((name, a.version.clone()), a.sha256.clone())
        })
        .collect();
    let plan = solve::resolve(
        solve::Root {
            name: dep.package.clone(),
            requirement: index::requirement(&dep.version)?,
            features: opts.features.clone(),
            default_features: opts.default_features,
        },
        rust_version,
        pins,
        |name| registry.releases(name),
    )?;
    let tokio = if opts.async_runtime == carrot_rustgen::AsyncRuntime::Tokio {
        let runtimes = plan.nodes.iter().filter(|n| n.release.name == "tokio").collect::<Vec<_>>();
        let [runtime] = runtimes.as_slice() else {
            return Err("caller-owned Tokio requires exactly one Tokio version in the pinned Rust crate graph".into());
        };
        if !runtime.features.contains("rt") && !runtime.features.contains("rt-multi-thread") {
            return Err(
                "caller-owned Tokio requires a pinned Tokio dependency with its rt feature already enabled".into()
            );
        }
        Some(runtime.release.version.to_string())
    } else {
        None
    };
    let mut artifacts = Vec::new();
    for item in &plan.nodes {
        artifacts.push(Artifact {
            package: solve::Plan::identity(&item.release),
            version: item.release.version.to_string(),
            source: registry.archive_url(&item.release)?,
            sha256: item.release.checksum.clone(),
            dependencies: item.dependencies.clone(),
        });
    }
    artifacts.sort();
    if (cx.locked || !cx.previous.is_empty()) && cx.previous != artifacts {
        return Err("resolved Rust registry graph does not match the pinned lockfile graph".into());
    }
    let features = plan.nodes.iter().map(|n| (&n.release.name, &n.features)).collect::<Vec<_>>();
    let input_key = format!("{CACHE_ABI}\n{toolchain}\n{}\n{artifacts:?}\n{features:?}", cx.target);
    let work = cx.cache.join(carrot_sha256::hex(input_key.as_bytes()));
    let generated = work.join("generated.ct");
    let vendor_dest = work.join("vendor");
    let root_dir = vendor_dest.join(format!("{}-{}", plan.root.name, plan.root.version));
    let origins_path = work.join("source-locations.json");
    let has_vendor = match fs::symlink_metadata(&vendor_dest) {
        Ok(info) if info.is_dir() => true,
        Ok(_) => return Err(format!("{} is not a plain Cargo vendor directory", vendor_dest.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("opening {}: {e}", vendor_dest.display())),
    };
    let roots = artifacts
        .iter()
        .map(|artifact| {
            let name = artifact.package.rsplit_once('@').expect("resolved crate identity").0;
            format!("{name}-{}", artifact.version)
        })
        .collect::<BTreeSet<_>>();
    if cx.build && has_vendor {
        for entry in fs::read_dir(&vendor_dest).map_err(|e| format!("reading {}: {e}", vendor_dest.display()))? {
            let entry = entry.map_err(|e| format!("reading {}: {e}", vendor_dest.display()))?;
            if !entry.file_name().to_str().is_some_and(|name| roots.contains(name)) {
                return Err(format!("unverified Rust crate directory {}", entry.path().display()));
            }
        }
    }
    let build_vendor = cx.build && !has_vendor;
    let stage = build_vendor.then(|| registry::Stage::new(&work)).transpose()?;
    let mut inputs = Vec::new();
    // Bound the entire compressed graph too. At most one bounded expanded
    // crate is in memory at a time; the directory source is on disk.
    let mut download_total: usize = 0;
    let mut expand_total: usize = 0;
    for artifact in &artifacts {
        let (archive_path, bytes) = registry.verified(&artifact.source, &artifact.sha256)?;
        download_total += bytes.len();
        if download_total > 256 * 1024 * 1024 {
            return Err("Rust registry graph exceeds 256 MiB of compressed archives".into());
        }
        if cx.build {
            let name = artifact.package.rsplit_once('@').expect("resolved crate identity").0;
            let root = format!("{name}-{}", artifact.version);
            let remaining = 512 * 1024 * 1024 - expand_total;
            expand_total += if let Some(stage) = &stage {
                archive::expand(&bytes, &root, &artifact.sha256, &stage.path.join(&root), remaining)?
            } else {
                archive::verify_expansion(&bytes, &root, &artifact.sha256, &vendor_dest.join(&root), remaining)?
            };
        }
        inputs.push(archive_path);
    }
    if let Some(stage) = stage {
        stage.commit(&vendor_dest)?;
    }
    let origin = if opts.registry.trim_end_matches('/') == registry::OFFICIAL_INDEX {
        format!("https://docs.rs/{}/{}", plan.root.name, plan.root.version)
    } else {
        format!("Rust crate {}", solve::Plan::identity(&plan.root))
    };
    let mut result = Prepared { artifacts, origin: Some(origin), inputs, ..Prepared::default() };
    let cached = read_bounded(&generated, MAX_SOURCE).ok().and_then(|bytes| String::from_utf8(bytes).ok());
    if !cx.build {
        if cached.is_some() {
            result.origins = load_origins(&origins_path, &root_dir);
        } else {
            result.diagnostic_note = Some(format!(
                "Rust crate `{}` is pinned but its bindings have not been generated. Run a trusted native `carrot build` with Rust {toolchain}; `carrot check` never runs Cargo.",
                plan.root.name,
            ));
        }
        result.source = cached.unwrap_or_else(|| DEFERRED.to_string());
        return Ok(result);
    }

    rust_interop::verify_toolchain(Some(&toolchain))?;
    let version = plan.root.version.to_string();
    let vendor = Vendor { dir: &vendor_dest, target: cx.target };
    let shim = work.join("shim");
    let (source, shim_package) = match cached {
        Some(source) if shim.join("src/lib.rs").is_file() => (source, read_string(&work.join("shim-package"), 256)?),
        _ => {
            let probe = work.join("probe");
            // Root manifest, docs and shim all depend on the exact same
            // registry package and feature set. The contents of Cargo.toml
            // from the archive don't become the workspace root.
            write_if_changed(&probe.join("src/lib.rs"), "// Rust documentation probe\n")?;
            let cargo = format!(
                "[package]\nname = \"carrot_registry_probe\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[workspace]\n\n[dependencies]\n{}\n",
                opts.cargo("carrot_registry_input", &plan.root.name, &version)
            );
            write_if_changed(&probe.join("Cargo.toml"), &cargo)?;
            let json = rust_interop::rustdoc_vendor_json(
                &probe,
                &plan.root.name,
                &version,
                &toolchain,
                &vendor,
                &shim.join("target"),
            )?;
            let info = rust_interop::locate(&root_dir)?;
            if info.package != plan.root.name {
                return Err(format!(
                    "Rust archive manifest has package `{}`, expected `{}`",
                    info.package, plan.root.name
                ));
            }
            let mut output = carrot_rustgen::generate_registry_with_runtime(
                &json,
                &carrot_rustgen::Options {
                    dependency_path: rust_interop::relative_path(&shim, &info.dir),
                    package: info.package,
                    toolchain: toolchain.clone(),
                },
                &opts.instances,
                &opts.asynchronous,
                opts.async_runtime,
            )?;
            let old = output
                .shim_manifest
                .lines()
                .find(|line| line.contains(" = { path = "))
                .ok_or("generated shim has no dependency")?;
            let library = old.split_once(" = ").expect("generated dependency assignment").0;
            let mut dependency = opts.cargo(library, &plan.root.name, &version);
            if let Some(tokio) = &tokio {
                if library == "tokio" && plan.root.name != "tokio" {
                    return Err("the Rust library name `tokio` collides with the caller runtime".into());
                }
                if library != "tokio" {
                    dependency.push_str(&format!(
                        "\ntokio = {{ version = \"={tokio}\", default-features = false, features = [\"rt\"] }}"
                    ));
                }
            }
            output.shim_manifest = output.shim_manifest.replace(old, &dependency);
            for note in output.notes.iter().take(20) {
                eprintln!("warning: {note}");
            }
            if output.notes.len() > 20 {
                eprintln!(
                    "warning: {} more Rust items skipped; see the generated binding header",
                    output.notes.len() - 20
                );
            }
            if output.module.len() > MAX_SOURCE {
                return Err("generated Rust bindings exceed the source size limit".into());
            }
            rust_interop::write_shim(&shim, &output)?;
            write_origins(&origins_path, &root_dir, &output.origins)?;
            result.origins = load_origins(&origins_path, &root_dir);
            write_if_changed(&work.join("shim-package"), &output.shim_package)?;
            (output.module, output.shim_package)
        }
    };
    let built = rust_interop::build_vendor_shim(&shim, &shim_package, cx.release, &toolchain, &vendor)?;
    result.link_libs = std::iter::once(built.archive.display().to_string()).chain(built.native_libs).collect();
    write_if_changed(&generated, &source)?;
    result.inputs.push(generated);
    result.source = source;
    Ok(result)
}

fn read_string(path: &Path, max: usize) -> Result<String, String> {
    String::from_utf8(read_bounded(path, max)?).map_err(|_| format!("invalid UTF-8 in {}", path.display()))
}

fn write_if_changed(path: &Path, content: &str) -> Result<(), String> {
    if read_bounded(path, content.len()).is_ok_and(|bytes| bytes == content.as_bytes()) {
        return Ok(());
    }
    registry::write_atomic(path, content.as_bytes())
}

/// Prefer the package source as go-to-definition when rustdoc provided a
/// usable span. Macro expansions pointing outside this verified crate do not
/// become source links. Shared indexing verifies file checksums and paths.
fn write_origins(
    output: &Path,
    root: &Path,
    origins: &[(String, carrot_rustgen::rustdoc::SourceLocation)],
) -> Result<(), String> {
    let source_file = |item: &str, span: &carrot_rustgen::rustdoc::SourceLocation| {
        let path = Path::new(&span.file);
        let relative = if path.is_absolute() { path.strip_prefix(root).ok()? } else { path };
        let text = relative.to_str()?;
        if text.is_empty()
            || text.contains(['\\', ':'])
            || !relative.components().all(|c| matches!(c, std::path::Component::Normal(_)))
            || !fs::symlink_metadata(root.join(relative)).is_ok_and(|m| m.is_file())
        {
            return None;
        }
        Some(Json::obj().with("item", item).with("file", text).with("line", span.line).with("column", span.column))
    };
    let origins = origins.iter().filter_map(|(name, span)| source_file(name, span)).take(256).collect();
    write_if_changed(output, &Json::Arr(origins).to_text())
}

fn load_origins(path: &Path, root: &Path) -> Vec<Origin> {
    let Ok(data) = read_string(path, 512 * 1024) else { return Vec::new() };
    let Ok(data) = Json::parse(&data) else { return Vec::new() };
    data.as_array()
        .iter()
        .take(256)
        .filter_map(|row| {
            let item = row.get("item").as_str()?.to_string();
            let relative = Path::new(row.get("file").as_str()?);
            if relative.as_os_str().is_empty()
                || !relative.components().all(|c| matches!(c, std::path::Component::Normal(_)))
            {
                return None;
            }
            Some(Origin {
                item,
                path: root.join(relative),
                line: row.get("line").as_u32()?,
                column: row.get("column").as_u32()?,
            })
        })
        .collect()
}
