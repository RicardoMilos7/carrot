//! SwiftPM source-library interop. Original package manifests execute only
//! inside a restricted read-only sandbox; the build consumes a reconstructed
//! graph of pinned local source packages and a static symbol-graph bridge.

mod binding;
mod manifest;
mod resolve;
mod sandbox;

use super::{Artifact, Context, Dependency, OptionValue, Prepared, atomic_write, cache_dir, read_bounded};
use carrot_lsp::json::Json;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

const CACHE_ABI: &str = "swiftpm-source-bridge-v5";
const SOURCE_LIMIT: usize = 4 * 1024 * 1024;
const SYMBOL_LIMIT: usize = 32 * 1024 * 1024;
const LIBRARY_LIMIT: usize = 256 * 1024 * 1024;
const DEFERRED: &str =
    "// SwiftPM package pinned. Run a trusted native carrot add or build to generate its ABI binding.\n";

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("SwiftPM build path is not UTF-8: {}", path.display()))
}

fn swift_build(
    swift: &sandbox::Toolchain,
    work: &Path,
    args: &[&str],
    timeout: Duration,
    cap: usize,
) -> Result<Vec<u8>, String> {
    let args = args.iter().map(|arg| std::ffi::OsStr::new(arg)).collect::<Vec<_>>();
    swift.build(work, &args, timeout, cap)
}

fn stage_graph(graph: &resolve::Graph, work: &Path) -> Result<PathBuf, String> {
    let packages = cache_dir(work, Path::new("packages"))?;
    let dirs = graph.nodes.keys().map(|name| (name.clone(), format!("../{name}"))).collect::<BTreeMap<_, _>>();
    for (name, node) in &graph.nodes {
        let staged = packages.join(name);
        if fs::symlink_metadata(&staged).is_ok() {
            fs::remove_dir_all(&staged).map_err(|e| e.to_string())?;
        }
        let mut bytes = 0;
        resolve::copy_plain(&node.tree, &staged, &mut bytes)?;
        // SwiftPM may prefer a toolchain-specific manifest over Package.swift.
        // Remove every alternative manifest before invoking the compiler.
        for entry in fs::read_dir(&staged).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.file_name().to_str().is_some_and(|s| s.starts_with("Package@swift-") && s.ends_with(".swift")) {
                if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                    return Err("invalid alternate SwiftPM manifest".into());
                }
                fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
            }
        }
        atomic_write(&staged.join("Package.swift"), node.manifest.render(&dirs)?.as_bytes())?;
    }
    Ok(packages.join(&graph.root))
}

fn receipt(work: &Path) -> Result<Json, String> {
    let data = read_bounded(&work.join("receipt.json"), SOURCE_LIMIT)?;
    Json::parse_strict(std::str::from_utf8(&data).map_err(|_| "Swift binding receipt is not UTF-8")?)
        .map_err(|e| format!("invalid Swift binding receipt: {e}"))
}

fn verified(work: &Path, file: &str, hash: &str, max: usize) -> Result<Vec<u8>, String> {
    let bytes = read_bounded(&work.join(file), max)?;
    if super::digest(&bytes) != hash {
        return Err(format!("SwiftPM cached {file} checksum mismatch"));
    }
    Ok(bytes)
}

fn hash<'a>(json: &'a Json, field: &str) -> Result<&'a str, String> {
    json.get(field).as_str().ok_or_else(|| format!("SwiftPM receipt missing {field}"))
}

fn binding_receipt(work: &Path, generated: &binding::Generated, prefix: &str) -> Result<(), String> {
    let origins = generated
        .origins
        .iter()
        .map(|o| {
            let relative =
                o.path.strip_prefix(work).map_err(|_| "symbol graph origin is not in the Swift build cache")?;
            let path = path_text(relative)?;
            manifest::safe_relative(path)?;
            let bytes = read_bounded(&o.path, SOURCE_LIMIT)?;
            Ok(Json::obj()
                .with("item", o.item.as_str())
                .with("path", path)
                .with("line", o.line)
                .with("column", o.column)
                .with("sha256", super::digest(&bytes)))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let header = format!(
        "#ifndef {prefix}_H\n#define {prefix}_H\n#include <stddef.h>\n#include <stdint.h>\n#ifdef __cplusplus\nextern \"C\" {{\n#endif\nint32_t {prefix}_invoke(uint32_t route, const uint8_t *input, size_t count, uint8_t *output, size_t capacity, size_t *written);\nvoid {prefix}_release(uint64_t id);\n#ifdef __cplusplus\n}}\n#endif\n#endif\n"
    );
    let data = Json::obj()
        .with("header_sha256", super::digest(header.as_bytes()))
        .with("source_sha256", super::digest(generated.carrot.as_bytes()))
        .with("swift_sha256", super::digest(generated.swift.as_bytes()))
        .with("origins", Json::Arr(origins))
        .with("notes", Json::Arr(generated.notes.iter().cloned().map(Json::from).collect()))
        .to_text();
    atomic_write(&work.join("bridge.h"), header.as_bytes())?;
    atomic_write(&work.join("generated.ct"), generated.carrot.as_bytes())?;
    atomic_write(&work.join("bridge.swift"), generated.swift.as_bytes())?;
    atomic_write(&work.join("receipt.json"), data.as_bytes())
}

fn load_bindings(work: &Path, prepared: &mut Prepared) -> Result<String, String> {
    let metadata = receipt(work)?;
    prepared.source =
        String::from_utf8(verified(work, "generated.ct", hash(&metadata, "source_sha256")?, SOURCE_LIMIT)?)
            .map_err(|_| "invalid generated Swift binding UTF-8")?;
    verified(work, "bridge.h", hash(&metadata, "header_sha256")?, SOURCE_LIMIT)?;
    let swift = String::from_utf8(verified(work, "bridge.swift", hash(&metadata, "swift_sha256")?, SOURCE_LIMIT)?)
        .map_err(|_| "invalid Swift bridge UTF-8")?;
    for entry in metadata.get("origins").as_array() {
        let item = hash(entry, "item")?.to_owned();
        let path = manifest::safe_relative(hash(entry, "path")?)?;
        verified(work, &path, hash(entry, "sha256")?, SOURCE_LIMIT)?;
        let line = entry.get("line").as_i64().and_then(|v| u32::try_from(v).ok()).ok_or("invalid origin line")?;
        let column = entry.get("column").as_i64().and_then(|v| u32::try_from(v).ok()).ok_or("invalid origin column")?;
        prepared.origins.push(super::Origin { item, path: work.join(path), line, column });
    }
    let notes = metadata.get("notes").as_array().iter().filter_map(Json::as_str).collect::<Vec<_>>();
    if !notes.is_empty() {
        let detail =
            notes.iter().take(16).map(|note| note.replace(char::is_control, " ")).collect::<Vec<_>>().join("; ");
        let note = format!(
            "SwiftPM skipped {} unsupported declarations: {detail}; see generated binding comments",
            notes.len()
        );
        prepared.warning_note = Some(note.chars().take(950).collect());
    }
    Ok(swift)
}

pub(super) fn prepare(dep: &Dependency, cx: &Context<'_>) -> Result<Prepared, String> {
    for (name, value) in &dep.options {
        if !matches!(
            (name.as_str(), value),
            ("toolchain" | "url" | "path" | "product" | "module", OptionValue::Text(_))
        ) {
            return Err(format!("unsupported SwiftPM dependency option {name:?}"));
        }
    }
    let swift = sandbox::Toolchain::find(dep.text("toolchain"), cx.target)?;
    let graph = resolve::resolve(dep, cx, &swift)?;
    let artifacts = graph.artifacts();
    let root = graph.nodes.get(&graph.root).ok_or("missing Swift package graph root")?;
    let (product, module) = root.manifest.choose_product(dep.text("product"), dep.text("module"))?;
    let semantic = super::digest(
        format!(
            "{CACHE_ABI}\n{}\n{}\n{artifacts:?}\n{}\n{module}\n{}",
            swift.version(),
            cx.target,
            product.name,
            dep.alias
        )
        .as_bytes(),
    );
    let key =
        super::digest(format!("{semantic}\n{}\n{}", cx.project.display(), swift.runtime_lib().display()).as_bytes());
    let work = cache_dir(cx.cache, Path::new(&key))?;
    let prefix = format!("carrot_swift_{}", &semantic[..20]);
    let mut prepared = Prepared { artifacts, inputs: graph.inputs()?, ..Default::default() };
    if !work.join("receipt.json").is_file() {
        if !cx.generate_swift {
            prepared.source = DEFERRED.into();
            prepared.diagnostic_note = Some("SwiftPM dependency pinned; run an explicit native carrot add --foreign swiftpm or build to generate its bindings".into());
            return Ok(prepared);
        }
        let root_path = stage_graph(&graph, &work)?;
        let scratch = cache_dir(&work, Path::new("symbol-build"))?;
        let args = [
            "package",
            "--package-path",
            path_text(&root_path)?,
            "--scratch-path",
            path_text(&scratch)?,
            "--jobs",
            "2",
            "--build-system",
            "native",
            "dump-symbol-graph",
            "--minimum-access-level",
            "public",
            "--skip-synthesized-members",
        ];
        swift_build(&swift, &work, &args, Duration::from_secs(300), SYMBOL_LIMIT)?;
        let file = scratch.join(cx.target).join("symbolgraph").join(format!("{module}.symbols.json"));
        let data = read_bounded(&file, SYMBOL_LIMIT)?;
        let json = Json::parse_strict(std::str::from_utf8(&data).map_err(|_| "invalid Swift symbol graph UTF-8")?)
            .map_err(|e| format!("read Swift symbol graph: {e}"))?;
        let mut generated = binding::generate(module, &json, &prefix)?;
        generated.carrot = carrot_fmt::format_source(&generated.carrot, &Default::default()).map_err(|e| match e {
            carrot_fmt::FormatError::Syntax(_) => "invalid generated Swift binding syntax".into(),
            carrot_fmt::FormatError::Internal(why) => format!("format Swift binding: {why}"),
        })?;
        binding_receipt(&work, &generated, &prefix)?;
    }
    let bridge = load_bindings(&work, &mut prepared)?;
    if cx.build {
        let profile = if cx.release { "release" } else { "debug" };
        let final_dir = cache_dir(&work, Path::new(profile))?;
        let name = format!("lib{prefix}.so");
        let final_lib = final_dir.join(&name);
        let final_receipt = final_dir.join("library.sha256");
        if final_receipt.is_file() {
            let checksum =
                String::from_utf8(read_bounded(&final_receipt, 64)?).map_err(|_| "invalid Swift shim checksum")?;
            verified(&final_dir, &name, &checksum, LIBRARY_LIMIT)?;
        } else {
            stage_graph(&graph, &work)?;
            let shim = cache_dir(&work, Path::new("shim"))?;
            let source = cache_dir(&shim, Path::new("Sources/CarrotSwiftShim"))?;
            let manifest = format!(
                "// swift-tools-version: 6.0\nimport PackageDescription\nlet package = Package(name: {:?}, products: [.library(name: {:?}, type: .dynamic, targets: [\"CarrotSwiftShim\"])], dependencies: [.package(path: {:?})], targets: [.target(name: \"CarrotSwiftShim\", dependencies: [.product(name: {:?}, package: {:?})])])\n",
                prefix,
                prefix,
                format!("../packages/{}", graph.root),
                product.name,
                graph.root
            );
            atomic_write(&shim.join("Package.swift"), manifest.as_bytes())?;
            atomic_write(&source.join("Bridge.swift"), bridge.as_bytes())?;
            let scratch = cache_dir(&work, Path::new("shim-build"))?;
            let runtime_lib = swift.runtime_lib();
            let args = [
                "build",
                "--package-path",
                path_text(&shim)?,
                "--scratch-path",
                path_text(&scratch)?,
                "--configuration",
                profile,
                "--product",
                &prefix,
                "--jobs",
                "2",
                "--build-system",
                "native",
                "-Xlinker",
                "-soname",
                "-Xlinker",
                path_text(&final_lib)?,
                "-Xlinker",
                "-rpath",
                "-Xlinker",
                path_text(&runtime_lib)?,
            ];
            swift_build(&swift, &work, &args, Duration::from_secs(300), SYMBOL_LIMIT)?;
            let args = [
                "build",
                "--package-path",
                path_text(&shim)?,
                "--scratch-path",
                path_text(&scratch)?,
                "--configuration",
                profile,
                "--build-system",
                "native",
                "--show-bin-path",
            ];
            let out = swift_build(&swift, &work, &args, Duration::from_secs(30), 64 * 1024)?;
            let path = PathBuf::from(std::str::from_utf8(&out).map_err(|_| "invalid Swift product path")?.trim());
            if !path.starts_with(&scratch) {
                return Err("Swift product escaped its build scratch directory".into());
            }
            let bytes = read_bounded(&path.join(&name), LIBRARY_LIMIT)?;
            atomic_write(&final_lib, &bytes)?;
            atomic_write(&final_receipt, super::digest(&bytes).as_bytes())?;
        }
        prepared.inputs.push(final_lib.clone());
        prepared.link_libs.push(path_text(&final_lib)?.into());
    }
    Ok(prepared)
}
