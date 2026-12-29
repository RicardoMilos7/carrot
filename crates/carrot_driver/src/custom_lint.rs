//! User-defined lints (`spec/lint.md`, LN45-LN53).
//!
//! A package may keep lint scripts under `lints/<name>.ct` next to `carrot.toml`. Each script is a standalone
//! Carrot program exporting `fn lint(package: &lint.LintPackage): List<lint.LintDiagnostic>`; the driver builds a
//! generated reflection model of the package being linted, inserts it into the script's driver, compiles and runs
//! it, and reads its structured report. A dependency's scripts run only when the entry package's `[lint] allow`
//! names that dependency, like `[build] allow`.
//!
//! Everything here is separate from `carrot_lint`'s built-in passes and cache: custom lints are compiled and
//! executed only by `carrot lint` (and `carrot fix`), after the built-in findings have been computed.

use crate::{CompileOptions, EntryMode, FrontEnd};
use carrot_diag::{FileId, SourceMap, Span};
use carrot_lint::{Input, NamedFinding};
use carrot_syntax::ast::{self, Item, ParamKind, TypeKind, VariantKind};
use carrot_syntax::walk::{self, Visit};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A custom lint script that takes part in this run.
#[derive(Clone, Debug)]
pub(crate) struct LintScript {
    /// The name used in `[lint]`, on the command line, and in the diagnostic's code.
    pub name: String,
    pub file: PathBuf,
}

/// Reads the package's `lints/*.ct` scripts and checks the `[lint] allow` grants.
pub(crate) fn plan(workspace: &carrot_query::package::Workspace) -> Result<Vec<LintScript>, String> {
    let entry = &workspace.packages[workspace.entry_package];
    let entry_dir = entry.dir.clone();
    let lint_allow = match &entry_dir {
        Some(dir) => carrot_query::package::parse_manifest(&dir.join("carrot.toml"))?.lint_allow,
        None => Vec::new(),
    };
    let mut scripts = Vec::new();
    for (index, package) in workspace.packages.iter().enumerate() {
        let Some(dir) = &package.dir else { continue };
        let lints_dir = dir.join("lints");
        if !lints_dir.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&lints_dir)
            .map_err(|e| format!("cannot read {}: {e}", lints_dir.display()))?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("ct"))
            .map(|entry| entry.path())
            .collect();
        files.sort();
        if files.is_empty() {
            continue;
        }
        if index != workspace.entry_package && !lint_allow.contains(&package.name) {
            let manifest = entry_dir
                .as_ref()
                .map(|d| carrot_query::package::source_path_text(&d.join("carrot.toml")))
                .unwrap_or_else(|| "carrot.toml".to_string());
            return Err(format!(
                "{manifest}: the custom lints of dependency `{}` are not allowed by this package's manifest; add \
                 `{}` to `[lint] allow = [\"...\"]` in carrot.toml",
                package.name, package.name
            ));
        }
        for file in files {
            let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
                return Err(format!("{}: a custom lint file name is not valid UTF-8", file.display()));
            };
            if !carrot_query::package::is_ident(stem) {
                return Err(format!(
                    "{}: `{stem}` is not a valid lint name: a lint name is an identifier",
                    file.display()
                ));
            }
            let name =
                if index == workspace.entry_package { stem.to_string() } else { format!("{}.{}", package.name, stem) };
            if carrot_lint::Lint::from_name(stem).is_some()
                || carrot_lint::Lint::from_code(&stem.to_ascii_uppercase()).is_some()
                || matches!(stem, "all" | "warnings" | "unknown_lint")
            {
                return Err(format!(
                    "{}: `{stem}` is a built-in lint name; choose another name for the custom lint",
                    file.display()
                ));
            }
            if scripts.iter().any(|s: &LintScript| s.name == name) {
                return Err(format!("custom lint `{name}` is declared twice from {}", file.display()));
            }
            scripts.push(LintScript { name, file });
        }
    }
    for name in &lint_allow {
        if name == &entry.name {
            continue;
        }
        let known = workspace
            .packages
            .iter()
            .enumerate()
            .any(|(index, package)| index != workspace.entry_package && &package.name == name);
        if !known {
            let where_ = entry_dir
                .as_ref()
                .map(|d| carrot_query::package::source_path_text(&d.join("carrot.toml")))
                .unwrap_or_else(|| "carrot.toml".to_string());
            return Err(format!(
                "{where_}: `[lint] allow` names `{name}`, but no dependency of that name is in this build"
            ));
        }
    }
    Ok(scripts)
}

/// Compiles and runs one custom lint on the checked entry package.
pub(crate) fn run_script(
    front: &FrontEnd,
    entry: &[(FileId, Vec<String>)],
    options: &CompileOptions,
    script: &LintScript,
) -> Result<Vec<NamedFinding>, String> {
    let entry_package = &front.loaded.packages[front.loaded.entry_package];
    let package_dir = entry_package.dir.clone().ok_or_else(|| "a one-file target has no custom lints".to_string())?;
    let root_module = entry_package
        .root_module
        .and_then(|index| entry_package.modules.get(index))
        .map(|m| m.path.join("."))
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| entry_package.name.clone());
    let package_source = metadata_source(front, entry, &root_module);
    let main_source = driver_source(&package_source);

    // Concurrent lint runs must never clear another run's sources or read its report.
    let work = crate::TempDir::new().map_err(|e| format!("cannot create custom lint directory: {e}"))?;
    let work_root = &work.path;
    let src_dir = work_root.join("src");
    std::fs::create_dir_all(&src_dir).map_err(|e| format!("cannot create {}: {e}", src_dir.display()))?;
    std::fs::write(work_root.join("carrot.toml"), "[package]\nname = \"carrot_lint_program\"\nversion = \"0.0.0\"\n")
        .map_err(|e| format!("cannot write the custom lint manifest: {e}"))?;
    let body =
        std::fs::read_to_string(&script.file).map_err(|e| format!("cannot read {}: {e}", script.file.display()))?;
    std::fs::write(src_dir.join("lint_impl.ct"), body)
        .map_err(|e| format!("cannot write the custom lint source: {e}"))?;
    std::fs::write(src_dir.join("main.ct"), main_source)
        .map_err(|e| format!("cannot write the custom lint driver: {e}"))?;

    let out_dir = work_root.join("out");
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let exe = work_root.join("lint-script").with_extension(std::env::consts::EXE_EXTENSION);
    let nested = CompileOptions {
        profile: options.profile.clone(),
        debug: false,
        profile_alloc: false,
        profile_cpu: false,
        strip: false,
        lto: false,
        pgo_generate: false,
        pgo_use: None,
        emit_ir: None,
        emit: None,
        check_only: false,
        entry_append: None,
        incremental: false,
        link_libs: &[],
        mode: EntryMode::Build,
        diagnostics: options.diagnostics,
        const_steps: options.const_steps,
        instantiation_depth: options.instantiation_depth,
        emit_deps: None,
        report_clean: false,
        run_build_scripts: false,
        locked: false,
        features: Default::default(),
        offline: false,
        jobs: options.jobs,
        sanitize: Default::default(),
        fuzz_target: None,
        verbose: false,
        status: None,
    };
    // The script runs on this machine, whatever platform `--target` lints the package for (`spec/lint.md`, LN55).
    let linting_for = carrot_tir::target::explicit();
    carrot_tir::target::set(None);
    let compiled = crate::compile(work_root, &out_dir, Some(&exe), &nested);
    carrot_tir::target::set(linting_for);
    if compiled.is_err() {
        return Err(format!("custom lint `{}` did not compile", script.name));
    }

    let report_path = work_root.join("report.txt");
    let _ = std::fs::remove_file(&report_path);
    let mut command = Command::new(&exe);
    command.current_dir(&package_dir);
    command.arg(plain_path(&package_dir));
    command.arg(plain_path(&report_path));
    command.env("CARROT_MANIFEST_DIR", plain_path(&package_dir));
    command.env("CARROT_LINT_REPORT", plain_path(&report_path));
    command.env("CARROT_PROFILE", &options.profile.dir);
    carrot_jobs::pass_to(&mut command);
    if let Ok(current) = std::env::current_exe() {
        command.env("CARROT", &current);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = command.output().map_err(|e| format!("cannot run custom lint `{}`: {e}", script.name))?;
    if !output.stdout.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stdout));
    }
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    if !output.status.success() {
        let how = match output.status.code() {
            Some(code) => format!("exit code {code}"),
            None => "terminated by a signal".to_string(),
        };
        return Err(format!("custom lint `{}` failed ({how})", script.name));
    }
    let report = std::fs::read_to_string(&report_path)
        .map_err(|e| format!("custom lint `{}` did not write its report: {e}", script.name))?;
    let raw = parse_report(&report, &script.name)?;
    let mut findings = Vec::new();
    for diagnostic in raw {
        let (file, path) = entry
            .iter()
            .find_map(|(file, _)| {
                let source = front.sources.get(*file);
                (source.path == diagnostic.file).then_some((*file, source.path.clone()))
            })
            .ok_or_else(|| {
                format!(
                    "custom lint `{}` reported a diagnostic in `{}`, which is not one of the package's source files",
                    script.name, diagnostic.file
                )
            })?;
        let source = front.sources.get(file);
        let span = resolve_span(source, file, &diagnostic, &script.name)
            .map_err(|message| format!("custom lint `{}` in {path}: {message}", script.name))?;
        findings.push(NamedFinding {
            lint: script.name.clone(),
            span,
            message: diagnostic.message,
            notes: diagnostic.notes,
        });
    }
    Ok(findings)
}

struct RawDiagnostic {
    file: String,
    line: usize,
    column: usize,
    length: usize,
    message: String,
    notes: Vec<String>,
}

fn parse_report(text: &str, name: &str) -> Result<Vec<RawDiagnostic>, String> {
    let mut lines = text.lines();
    if lines.next() != Some("carrot-lint-report 1") {
        return Err(format!("custom lint `{name}` wrote an invalid report header"));
    }
    let mut out = Vec::new();
    loop {
        match lines.next() {
            None => break,
            Some("diagnostic") => {}
            Some(other) => return Err(format!("custom lint `{name}` wrote an invalid report line `{other}`")),
        }
        let mut file = None;
        let mut line = None;
        let mut column = None;
        let mut length = None;
        let mut message = None;
        let mut notes = Vec::new();
        loop {
            let Some(entry) = lines.next() else {
                return Err(format!("custom lint `{name}` wrote an incomplete report"));
            };
            match entry {
                "end" => break,
                _ if entry.starts_with("file ") => {
                    file = Some(decode_hex(&entry[5..], name)?);
                }
                _ if entry.starts_with("line ") => {
                    line = Some(entry[5..].parse().map_err(|_| bad_number(name))?);
                }
                _ if entry.starts_with("column ") => {
                    column = Some(entry[7..].parse().map_err(|_| bad_number(name))?);
                }
                _ if entry.starts_with("length ") => {
                    length = Some(entry[7..].parse().map_err(|_| bad_number(name))?);
                }
                _ if entry.starts_with("message ") => {
                    message = Some(decode_hex(&entry[8..], name)?);
                }
                _ if entry.starts_with("note ") => {
                    notes.push(decode_hex(&entry[5..], name)?);
                }
                _ => return Err(format!("custom lint `{name}` wrote an invalid report entry `{entry}`")),
            }
        }
        out.push(RawDiagnostic {
            file: file.ok_or_else(|| format!("custom lint `{name}` omitted a diagnostic's file"))?,
            line: line.ok_or_else(|| format!("custom lint `{name}` omitted a diagnostic's line"))?,
            column: column.ok_or_else(|| format!("custom lint `{name}` omitted a diagnostic's column"))?,
            length: length.ok_or_else(|| format!("custom lint `{name}` omitted a diagnostic's length"))?,
            message: message.ok_or_else(|| format!("custom lint `{name}` omitted a diagnostic's message"))?,
            notes,
        });
    }
    Ok(out)
}

fn bad_number(name: &str) -> String {
    format!("custom lint `{name}` wrote a non-numeric span")
}

fn decode_hex(text: &str, name: &str) -> Result<String, String> {
    if !text.len().is_multiple_of(2) {
        return Err(format!("custom lint `{name}` wrote an odd-length hex field"));
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let raw = text.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        let hi = hex_digit(raw[i]).ok_or_else(|| format!("custom lint `{name}` wrote invalid hex"))?;
        let lo = hex_digit(raw[i + 1]).ok_or_else(|| format!("custom lint `{name}` wrote invalid hex"))?;
        bytes.push(hi * 16 + lo);
        i += 2;
    }
    String::from_utf8(bytes).map_err(|_| format!("custom lint `{name}` wrote a non-UTF-8 field"))
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn resolve_span(
    source: &carrot_diag::SourceFile,
    file: FileId,
    diagnostic: &RawDiagnostic,
    name: &str,
) -> Result<Span, String> {
    if diagnostic.line == 0 || diagnostic.column == 0 {
        return Err(format!("`{name}` reported a span with a zero line or column"));
    }
    let (line_start, _) = source.line_byte_range(diagnostic.line as u32);
    let mut lo = line_start;
    let mut column = 1usize;
    for ch in source.text[line_start..].chars() {
        if column == diagnostic.column {
            break;
        }
        if ch == '\n' {
            return Err(format!("`{name}` reported a column past the end of line {}", diagnostic.line));
        }
        lo += ch.len_utf8();
        column += 1;
    }
    if column != diagnostic.column {
        return Err(format!("`{name}` reported a column past the end of line {}", diagnostic.line));
    }
    let mut hi = lo;
    let mut length = 0usize;
    for ch in source.text[lo..].chars() {
        if length == diagnostic.length {
            break;
        }
        hi += ch.len_utf8();
        length += 1;
    }
    if length != diagnostic.length {
        return Err(format!("`{name}` reported a span past the end of the file"));
    }
    if hi > source.text.len() || lo > hi {
        return Err(format!("`{name}` reported a span outside the file"));
    }
    Ok(Span::new(file, lo as u32, hi as u32))
}

/// Runs every custom lint whose configured level is not `allow` and returns its findings.
pub(crate) fn run_all(
    front: &FrontEnd,
    entry: &[(FileId, Vec<String>)],
    input: &Input<'_>,
    scripts: &[LintScript],
    options: &CompileOptions,
) -> Result<Vec<NamedFinding>, String> {
    let active: Vec<&LintScript> = scripts
        .iter()
        .filter(|script| {
            input.config.custom_level(&script.name).is_some_and(|level| level != carrot_lint::Level::Allow)
        })
        .collect();
    if active.is_empty() {
        return Ok(Vec::new());
    }
    let mut findings = Vec::new();
    for script in active {
        findings.extend(run_script(front, entry, options, script)?);
    }
    Ok(findings)
}

// ----- reflection metadata -----------------------------------------------------------------------------------------

struct MetaPackage {
    name: String,
    root_module: String,
    modules: Vec<MetaModule>,
    unsafe_sites: Vec<MetaUnsafeSite>,
}

struct MetaModule {
    path: String,
    file: String,
    doc: Option<String>,
    items: Vec<MetaItem>,
}

struct MetaItem {
    kind: &'static str,
    name: String,
    owner: Option<String>,
    module: String,
    is_public: bool,
    is_unsafe: bool,
    doc: Option<String>,
    span: Span,
    fields: Vec<MetaField>,
    variants: Vec<MetaVariant>,
    params: Vec<MetaParam>,
    type_name: Option<String>,
    return_type: Option<String>,
}

struct MetaField {
    name: String,
    type_name: String,
    is_public: bool,
    doc: Option<String>,
    span: Span,
}

struct MetaVariant {
    name: String,
    arity: usize,
    is_tuple: bool,
    doc: Option<String>,
    fields: Vec<MetaField>,
    span: Span,
}

struct MetaParam {
    name: String,
    type_name: String,
    has_default: bool,
    span: Span,
}

struct MetaUnsafeSite {
    kind: &'static str,
    module: String,
    item: String,
    span: Span,
}

/// Resolved types from the checked typed tree (`carrot_tir::Program`), looked up by the declaration's span.
/// Syntax text is only a fallback for declarations that have no checked entry (for example an interface method
/// with no body).
#[derive(Default)]
struct TypedIndex {
    functions: std::collections::HashMap<(FileId, u32, u32), TypedFunction>,
    fields: std::collections::HashMap<(FileId, u32, u32), String>,
    constants: std::collections::HashMap<(FileId, u32, u32), String>,
}

struct TypedFunction {
    params: Vec<String>,
    ret: String,
}

fn span_key(span: Span) -> (FileId, u32, u32) {
    (span.file, span.lo, span.hi)
}

fn build_typed_index(front: &FrontEnd) -> TypedIndex {
    let mut index = TypedIndex::default();
    let Some(program) = &front.program else { return index };
    for (id, function) in program.functions.made() {
        let Some(signature) = program.signatures.get(id) else { continue };
        let params: Vec<String> =
            signature.params.iter().filter(|param| param.name.is_some()).map(|param| param.ty.to_string()).collect();
        index
            .functions
            .entry(span_key(function.span))
            .or_insert_with(|| TypedFunction { params, ret: signature.ret.to_string() });
    }
    for (_, definition) in program.structs.made() {
        for field in &definition.fields {
            index.fields.entry(span_key(field.span)).or_insert_with(|| field.ty.to_string());
        }
    }
    for (_, definition) in program.enums.made() {
        for variant in &definition.variants {
            for field in &variant.fields {
                index.fields.entry(span_key(field.span)).or_insert_with(|| field.ty.to_string());
            }
        }
    }
    for value in &program.consts {
        index.constants.entry(span_key(value.span)).or_insert_with(|| value.value.ty.to_string());
    }
    index
}

fn metadata_source(front: &FrontEnd, entry: &[(FileId, Vec<String>)], root_module: &str) -> String {
    let package = build_metadata(front, entry, root_module);
    let sources = &front.sources;
    let mut out = String::from("fn __carrot_lint_package(): lint.LintPackage {\n    lint.LintPackage {\n");
    out.push_str(&format!("        name: {},\n", string_lit(&package.name)));
    out.push_str(&format!("        root_module: {},\n", string_lit(&package.root_module)));
    out.push_str(&format!(
        "        modules: {},\n",
        list_lit("lint.LintModule", package.modules.iter().map(|m| module_lit(sources, m)))
    ));
    out.push_str(&format!(
        "        unsafe_sites: {},\n",
        list_lit(
            "lint.LintUnsafeSite",
            package.unsafe_sites.iter().map(|site| format!(
                "lint.LintUnsafeSite {{ kind: lint.LintUnsafeKind.{}, module: {}, item: {}, span: {} }}",
                site.kind,
                string_lit(&site.module),
                string_lit(&site.item),
                span_lit(sources, site.span)
            ))
        )
    ));
    out.push_str("    }\n}\n");
    out
}

fn build_metadata(front: &FrontEnd, entry: &[(FileId, Vec<String>)], root_module: &str) -> MetaPackage {
    let package = &front.loaded.packages[front.loaded.entry_package];
    let typed = build_typed_index(front);
    let mut modules = Vec::new();
    let mut unsafe_sites = Vec::new();
    for (file, path) in entry {
        let module_path = path.join(".");
        let ast = &front.parsed[file.0 as usize].1;
        let source = front.sources.get(*file);
        let text = source.text.as_ref();
        let module_doc = carrot_syntax::docs::module_docs(*file, text).map(|d| d.text);
        let mut items = Vec::new();
        for item in &ast.items {
            if carrot_syntax::docs::is_generated(text, walk::item_span(item)) {
                continue;
            }
            collect_item(&typed, *file, text, &module_path, item, &mut items, &mut unsafe_sites);
        }
        modules.push(MetaModule { path: module_path, file: source.path.clone(), doc: module_doc, items });
    }
    MetaPackage { name: package.name.clone(), root_module: root_module.to_string(), modules, unsafe_sites }
}

#[allow(clippy::too_many_arguments)]
fn collect_item(
    typed: &TypedIndex,
    file: FileId,
    text: &str,
    module: &str,
    item: &Item,
    items: &mut Vec<MetaItem>,
    unsafe_sites: &mut Vec<MetaUnsafeSite>,
) {
    let docs = |offset: u32| carrot_syntax::docs::doc_before(file, text, offset).map(|d| d.text);
    let doc = |offset: u32| docs(offset);
    match item {
        Item::Fn(f) => {
            if f.is_generated() {
                return;
            }
            let meta = MetaItem {
                kind: "Function",
                name: f.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !f.is_priv,
                is_unsafe: f.is_unsafe,
                doc: doc(f.span.lo),
                span: f.name.span,
                fields: Vec::new(),
                variants: Vec::new(),
                params: params(text, &f.params, f.span, typed),
                type_name: None,
                return_type: return_type(f.ret.as_ref(), f.span, text, typed),
            };
            collect_fn_unsafe(text, module, &meta.name, "Function", f, unsafe_sites);
            items.push(meta);
        }
        Item::Extension(x) => {
            let owner = type_last_name(&x.recv);
            let name = x.func.name.name.clone();
            let display = format!("{owner}.{name}");
            collect_fn_unsafe(text, module, &display, "ExtensionMethod", &x.func, unsafe_sites);
            items.push(MetaItem {
                kind: "ExtensionMethod",
                name,
                owner: Some(owner),
                module: module.to_string(),
                is_public: !x.func.is_priv,
                is_unsafe: x.func.is_unsafe,
                doc: doc(x.func.span.lo),
                span: x.func.name.span,
                fields: Vec::new(),
                variants: Vec::new(),
                params: params(text, &x.func.params, x.func.span, typed),
                type_name: None,
                return_type: return_type(x.func.ret.as_ref(), x.func.span, text, typed),
            });
        }
        Item::Const(c) => {
            let kind = match c.kind {
                ast::ConstKind::Const => "Constant",
                ast::ConstKind::Static => "Static",
                ast::ConstKind::StaticMut => "Static",
            };
            if matches!(c.kind, ast::ConstKind::StaticMut) {
                let marker = keyword_span(text, c.span, "static");
                unsafe_sites.push(MetaUnsafeSite {
                    kind: "Static",
                    module: module.to_string(),
                    item: c.name.name.clone(),
                    span: marker,
                });
            }
            items.push(MetaItem {
                kind,
                name: c.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !c.is_priv,
                is_unsafe: matches!(c.kind, ast::ConstKind::StaticMut),
                doc: doc(c.span.lo),
                span: c.name.span,
                fields: Vec::new(),
                variants: Vec::new(),
                params: Vec::new(),
                type_name: typed
                    .constants
                    .get(&span_key(c.name.span))
                    .cloned()
                    .or_else(|| Some(type_text(&c.ty, text))),
                return_type: None,
            });
        }
        Item::Struct(s) => {
            items.push(MetaItem {
                kind: "Struct",
                name: s.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !s.is_priv,
                is_unsafe: false,
                doc: doc(s.span.lo),
                span: s.name.span,
                fields: fields(file, text, &s.fields, typed),
                variants: Vec::new(),
                params: Vec::new(),
                type_name: None,
                return_type: None,
            });
        }
        Item::Enum(e) => {
            items.push(MetaItem {
                kind: "Enum",
                name: e.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !e.is_priv,
                is_unsafe: false,
                doc: doc(e.span.lo),
                span: e.name.span,
                fields: Vec::new(),
                variants: variants(file, text, &e.variants, typed),
                params: Vec::new(),
                type_name: None,
                return_type: None,
            });
        }
        Item::ErrorEnum(e) => {
            let variants: Vec<MetaVariant> = e
                .variants
                .iter()
                .map(|v| {
                    let (arity, is_tuple, fields) = match &v.kind {
                        VariantKind::Unit => (0, false, Vec::new()),
                        VariantKind::Tuple(types) => (types.len(), true, tuple_fields(text, types, typed)),
                        VariantKind::Struct(fs) => (fs.len(), false, fields(file, text, fs, typed)),
                    };
                    MetaVariant {
                        name: v.name.name.clone(),
                        arity,
                        is_tuple,
                        doc: doc(v.name.span.lo),
                        fields,
                        span: v.name.span,
                    }
                })
                .collect();
            items.push(MetaItem {
                kind: "Enum",
                name: e.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !e.is_priv,
                is_unsafe: false,
                doc: doc(e.span.lo),
                span: e.name.span,
                fields: Vec::new(),
                variants,
                params: Vec::new(),
                type_name: None,
                return_type: None,
            });
        }
        Item::TypeAlias(a) => {
            items.push(MetaItem {
                kind: "TypeAlias",
                name: a.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !a.is_priv,
                is_unsafe: false,
                doc: doc(a.span.lo),
                span: a.name.span,
                fields: Vec::new(),
                variants: Vec::new(),
                params: Vec::new(),
                type_name: Some(type_text(&a.ty, text)),
                return_type: None,
            });
        }
        Item::Interface(i) => {
            items.push(MetaItem {
                kind: "Interface",
                name: i.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !i.is_priv,
                is_unsafe: false,
                doc: doc(i.span.lo),
                span: i.name.span,
                fields: Vec::new(),
                variants: Vec::new(),
                params: Vec::new(),
                type_name: None,
                return_type: None,
            });
            for method in &i.methods {
                let m = &method.decl;
                if m.is_generated() {
                    continue;
                }
                collect_fn_unsafe(text, module, &format!("{}.{}", i.name.name, m.name.name), "Method", m, unsafe_sites);
                items.push(MetaItem {
                    kind: "Method",
                    name: m.name.name.clone(),
                    owner: Some(i.name.name.clone()),
                    module: module.to_string(),
                    is_public: !i.is_priv && !m.is_priv,
                    is_unsafe: m.is_unsafe,
                    doc: doc(m.span.lo),
                    span: m.name.span,
                    fields: Vec::new(),
                    variants: Vec::new(),
                    params: params(text, &m.params, m.span, typed),
                    type_name: None,
                    return_type: return_type(m.ret.as_ref(), m.span, text, typed),
                });
            }
        }
        Item::Impl(b) => {
            let owner = type_last_name(&b.ty);
            if b.is_unsafe {
                unsafe_sites.push(MetaUnsafeSite {
                    kind: "Impl",
                    module: module.to_string(),
                    item: owner.clone(),
                    span: keyword_span(text, b.span, "unsafe"),
                });
            }
            for m in &b.methods {
                if m.is_generated() {
                    continue;
                }
                let display = format!("{owner}.{}", m.name.name);
                collect_fn_unsafe(text, module, &display, "Method", m, unsafe_sites);
                items.push(MetaItem {
                    kind: "Method",
                    name: m.name.name.clone(),
                    owner: Some(owner.clone()),
                    module: module.to_string(),
                    is_public: !m.is_priv,
                    is_unsafe: m.is_unsafe,
                    doc: doc(m.span.lo),
                    span: m.name.span,
                    fields: Vec::new(),
                    variants: Vec::new(),
                    params: params(text, &m.params, m.span, typed),
                    type_name: None,
                    return_type: return_type(m.ret.as_ref(), m.span, text, typed),
                });
            }
        }
        Item::Extern(b) => {
            for d in &b.decls {
                if d.is_generated() {
                    continue;
                }
                items.push(MetaItem {
                    kind: "ExternFunction",
                    name: d.name.name.clone(),
                    owner: None,
                    module: module.to_string(),
                    is_public: !b.is_priv && !d.is_priv,
                    is_unsafe: d.is_unsafe,
                    doc: doc(d.span.lo),
                    span: d.name.span,
                    fields: Vec::new(),
                    variants: Vec::new(),
                    params: params(text, &d.params, d.span, typed),
                    type_name: None,
                    return_type: return_type(d.ret.as_ref(), d.span, text, typed),
                });
            }
        }
        Item::ExternFn(x) => {
            let d = &x.decl;
            if d.is_generated() {
                return;
            }
            items.push(MetaItem {
                kind: "ExternFunction",
                name: d.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !d.is_priv,
                is_unsafe: d.is_unsafe,
                doc: doc(d.span.lo),
                span: d.name.span,
                fields: Vec::new(),
                variants: Vec::new(),
                params: params(text, &d.params, d.span, typed),
                type_name: None,
                return_type: return_type(d.ret.as_ref(), d.span, text, typed),
            });
        }
        Item::Annotation(a) => {
            items.push(MetaItem {
                kind: "Annotation",
                name: a.name.name.clone(),
                owner: None,
                module: module.to_string(),
                is_public: !a.is_priv,
                is_unsafe: false,
                doc: doc(a.span.lo),
                span: a.name.span,
                fields: fields(file, text, &a.value.fields, typed),
                variants: Vec::new(),
                params: Vec::new(),
                type_name: None,
                return_type: None,
            });
        }
        Item::ConstAssert(_) => {}
    }
}

fn collect_fn_unsafe(
    text: &str,
    module: &str,
    item: &str,
    kind: &'static str,
    f: &ast::FnDecl,
    sites: &mut Vec<MetaUnsafeSite>,
) {
    if f.is_unsafe {
        sites.push(MetaUnsafeSite {
            kind,
            module: module.to_string(),
            item: item.to_string(),
            span: keyword_span(text, f.span, "unsafe"),
        });
    }
    struct Blocks<'a> {
        text: &'a str,
        spans: Vec<Span>,
    }
    impl Visit for Blocks<'_> {
        fn expr(&mut self, e: &ast::Expr) {
            if matches!(e.kind, ast::ExprKind::UnsafeBlock(_)) {
                self.spans.push(keyword_span(self.text, e.span, "unsafe"));
            }
            walk::walk_expr(self, e);
        }
    }
    let mut blocks = Blocks { text, spans: Vec::new() };
    walk::walk_block(&mut blocks, &f.body);
    for span in blocks.spans {
        sites.push(MetaUnsafeSite { kind: "Block", module: module.to_string(), item: item.to_string(), span });
    }
}

fn keyword_span(text: &str, within: Span, keyword: &str) -> Span {
    let start = within.lo as usize;
    let end = (within.hi as usize).min(text.len());
    let slice = text.get(start..end).unwrap_or("");
    if let Some(offset) = slice.find(keyword) {
        let lo = (start + offset) as u32;
        Span::new(within.file, lo, lo + keyword.len() as u32)
    } else {
        within
    }
}

fn params(text: &str, list: &[ast::Param], span: Span, typed: &TypedIndex) -> Vec<MetaParam> {
    let resolved = typed.functions.get(&span_key(span)).map(|f| f.params.as_slice());
    let mut out = Vec::new();
    let mut index = 0usize;
    for p in list {
        if let ParamKind::Named { name, ty } = &p.kind {
            let type_name = resolved.and_then(|types| types.get(index)).cloned().unwrap_or_else(|| type_text(ty, text));
            out.push(MetaParam {
                name: name.name.clone(),
                type_name,
                has_default: p.default.is_some(),
                span: name.span,
            });
            index += 1;
        }
    }
    out
}

fn return_type(written: Option<&ast::Type>, span: Span, text: &str, typed: &TypedIndex) -> Option<String> {
    written.map(|ty| typed.functions.get(&span_key(span)).map(|f| f.ret.clone()).unwrap_or_else(|| type_text(ty, text)))
}

fn fields(file: FileId, text: &str, list: &[ast::FieldDecl], typed: &TypedIndex) -> Vec<MetaField> {
    list.iter()
        .map(|f| MetaField {
            name: f.name.name.clone(),
            type_name: typed.fields.get(&span_key(f.name.span)).cloned().unwrap_or_else(|| type_text(&f.ty, text)),
            is_public: !f.is_priv,
            doc: carrot_syntax::docs::doc_before(file, text, f.name.span.lo).map(|d| d.text),
            span: f.name.span,
        })
        .collect()
}

fn tuple_fields(text: &str, types: &[ast::Type], typed: &TypedIndex) -> Vec<MetaField> {
    types
        .iter()
        .enumerate()
        .map(|(i, ty)| MetaField {
            name: i.to_string(),
            type_name: typed.fields.get(&span_key(ty.span)).cloned().unwrap_or_else(|| type_text(ty, text)),
            is_public: true,
            doc: None,
            span: ty.span,
        })
        .collect()
}

fn variants(file: FileId, text: &str, list: &[ast::Variant], typed: &TypedIndex) -> Vec<MetaVariant> {
    list.iter()
        .map(|v| {
            let (arity, is_tuple, fs) = match &v.kind {
                VariantKind::Unit => (0, false, Vec::new()),
                VariantKind::Tuple(types) => (types.len(), true, tuple_fields(text, types, typed)),
                VariantKind::Struct(fs) => (fs.len(), false, fields(file, text, fs, typed)),
            };
            MetaVariant {
                name: v.name.name.clone(),
                arity,
                is_tuple,
                doc: carrot_syntax::docs::doc_before(file, text, v.name.span.lo).map(|d| d.text),
                fields: fs,
                span: v.name.span,
            }
        })
        .collect()
}

fn type_last_name(ty: &ast::Type) -> String {
    match &ty.kind {
        TypeKind::Path(segments) => segments.last().map(|s| s.name.name.clone()).unwrap_or_default(),
        TypeKind::Slice(inner) => format!("[{}]", type_last_name(inner)),
        _ => String::new(),
    }
}

fn type_text(ty: &ast::Type, text: &str) -> String {
    match &ty.kind {
        TypeKind::Path(segments) => segments
            .iter()
            .map(|seg| {
                if seg.args.is_empty() {
                    seg.name.name.clone()
                } else {
                    let args: Vec<String> = seg.args.iter().map(|t| type_text(t, text)).collect();
                    format!("{}<{}>", seg.name.name, args.join(", "))
                }
            })
            .collect::<Vec<_>>()
            .join("."),
        TypeKind::Any(inner) => format!("any {}", type_text(inner, text)),
        TypeKind::Impl(inner) => format!("impl {}", type_text(inner, text)),
        TypeKind::Fn { kind, params, ret, send, sync } => {
            let kind = match kind {
                ast::FnKind::Fn => "Fn",
                ast::FnKind::FnMut => "FnMut",
                ast::FnKind::FnOnce => "FnOnce",
                ast::FnKind::C => "c fn",
                ast::FnKind::CVariadic => "c fn",
            };
            let ps: Vec<String> = params.iter().map(|t| type_text(t, text)).collect();
            let ret = ret.as_ref().map(|t| format!(": {}", type_text(t, text))).unwrap_or_default();
            let send = if *send { " + Send" } else { "" };
            let sync = if *sync { " + Sync" } else { "" };
            format!("{kind}({}){ret}{send}{sync}", ps.join(", "))
        }
        TypeKind::SelfType => "Self".to_string(),
        TypeKind::Projection(p) => match &p.iface {
            Some(iface) => format!("<{} as {}>.{}", type_text(&p.self_ty, text), type_text(iface, text), p.name.name),
            None => format!("{}.{}", type_text(&p.self_ty, text), p.name.name),
        },
        TypeKind::Unit => "()".to_string(),
        TypeKind::Tuple(items) => {
            let items: Vec<String> = items.iter().map(|t| type_text(t, text)).collect();
            format!("({})", items.join(", "))
        }
        TypeKind::Array(inner, len) => format!("[{}; {}]", type_text(inner, text), expr_text(len, text)),
        TypeKind::Const(e) => expr_text(e, text),
        TypeKind::Slice(inner) => format!("[{}]", type_text(inner, text)),
        TypeKind::Ref { mutable, ty } => {
            if *mutable {
                format!("&mut {}", type_text(ty, text))
            } else {
                format!("&{}", type_text(ty, text))
            }
        }
        TypeKind::Never => "!".to_string(),
        TypeKind::Infer => "_".to_string(),
        TypeKind::Decl(_) => "type".to_string(),
    }
}

fn expr_text(e: &ast::Expr, text: &str) -> String {
    text.get(e.span.lo as usize..e.span.hi as usize).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn module_lit(sources: &SourceMap, module: &MetaModule) -> String {
    format!(
        "lint.LintModule {{ path: {}, file: {}, doc: {}, items: {} }}",
        string_lit(&module.path),
        string_lit(&module.file),
        option_string_lit(module.doc.as_deref()),
        list_lit("lint.LintItem", module.items.iter().map(|item| item_lit(sources, item)))
    )
}

fn item_lit(sources: &SourceMap, item: &MetaItem) -> String {
    format!(
        "lint.LintItem {{ kind: lint.LintItemKind.{}, name: {}, owner: {}, module: {}, is_public: {}, \
         is_unsafe: {}, doc: {}, span: {}, fields: {}, variants: {}, params: {}, type_name: {}, \
         return_type: {} }}",
        item.kind,
        string_lit(&item.name),
        option_string_lit(item.owner.as_deref()),
        string_lit(&item.module),
        item.is_public,
        item.is_unsafe,
        option_string_lit(item.doc.as_deref()),
        span_lit(sources, item.span),
        list_lit("lint.LintField", item.fields.iter().map(|f| field_lit(sources, f))),
        list_lit("lint.LintVariant", item.variants.iter().map(|v| variant_lit(sources, v))),
        list_lit("lint.LintParam", item.params.iter().map(|p| param_lit(sources, p))),
        option_string_lit(item.type_name.as_deref()),
        option_string_lit(item.return_type.as_deref())
    )
}

fn field_lit(sources: &SourceMap, field: &MetaField) -> String {
    format!(
        "lint.LintField {{ name: {}, type_name: {}, is_public: {}, doc: {}, span: {} }}",
        string_lit(&field.name),
        string_lit(&field.type_name),
        field.is_public,
        option_string_lit(field.doc.as_deref()),
        span_lit(sources, field.span)
    )
}

fn variant_lit(sources: &SourceMap, variant: &MetaVariant) -> String {
    format!(
        "lint.LintVariant {{ name: {}, arity: {}, is_tuple: {}, doc: {}, fields: {}, span: {} }}",
        string_lit(&variant.name),
        variant.arity,
        variant.is_tuple,
        option_string_lit(variant.doc.as_deref()),
        list_lit("lint.LintField", variant.fields.iter().map(|f| field_lit(sources, f))),
        span_lit(sources, variant.span)
    )
}

fn param_lit(sources: &SourceMap, param: &MetaParam) -> String {
    format!(
        "lint.LintParam {{ name: {}, type_name: {}, has_default: {}, span: {} }}",
        string_lit(&param.name),
        string_lit(&param.type_name),
        param.has_default,
        span_lit(sources, param.span)
    )
}

fn span_lit(sources: &SourceMap, span: Span) -> String {
    let source = sources.get(span.file);
    let pos = source.position(span.lo);
    let length = source.text.get(span.lo as usize..span.hi as usize).map(|s| s.chars().count()).unwrap_or(0);
    format!(
        "lint.LintSpan {{ file: {}, line: {}, column: {}, length: {} }}",
        string_lit(&source.path),
        pos.line,
        pos.column,
        length
    )
}

fn option_string_lit(value: Option<&str>) -> String {
    match value {
        Some(text) => format!("Option.Some({})", string_lit(text)),
        None => "Option.None".to_string(),
    }
}

fn list_lit(type_name: &str, items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.collect();
    if items.is_empty() {
        format!("List<{type_name}>.new()")
    } else {
        format!("List<{type_name}>.from([{}])", items.join(", "))
    }
}

fn string_lit(text: &str) -> String {
    let mut out = String::from("String.from(\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push_str("\")");
    out
}

fn driver_source(package_source: &str) -> String {
    let mut out = String::new();
    out.push_str("use std.lint\n");
    out.push_str("use std.encoding.hex_encode\n");
    out.push_str("use std.io.write_file\n");
    out.push_str("use std.env\n");
    out.push_str("use lint_impl\n\n");
    out.push_str(package_source);
    out.push_str(
        r#"
fn __carrot_lint_write(path: str, diagnostics: &List<lint.LintDiagnostic>) {
    let mut out = String.from("carrot-lint-report 1\n")
    for d in diagnostics.iter() {
        out.push_str("diagnostic\n")
        out.push_str("file ")
        let file = hex_encode(d.span.file.as_bytes())
        out.push_str(file.as_str())
        out.push('\n')
        out.push_str("line ")
        let line = format("{}", d.span.line)
        out.push_str(line.as_str())
        out.push('\n')
        out.push_str("column ")
        let column = format("{}", d.span.column)
        out.push_str(column.as_str())
        out.push('\n')
        out.push_str("length ")
        let length = format("{}", d.span.length)
        out.push_str(length.as_str())
        out.push('\n')
        out.push_str("message ")
        let message = hex_encode(d.message.as_bytes())
        out.push_str(message.as_str())
        out.push('\n')
        for note in d.notes.iter() {
            out.push_str("note ")
            let encoded = hex_encode(note.as_bytes())
            out.push_str(encoded.as_str())
            out.push('\n')
        }
        out.push_str("end\n")
    }
    match write_file(path, out.as_str()) {
        Result.Ok(_) => {}
        Result.Err(_) => panic("cannot write the custom lint report"),
    }
}

fn main() {
    let package = __carrot_lint_package()
    let diagnostics = lint_impl.lint(&package)
    let args = env.args()
    __carrot_lint_write(args[2].as_str(), &diagnostics)
}
"#,
    );
    out
}

fn plain_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.as_os_str().to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return PathBuf::from(rest.to_string());
        }
    }
    path.to_path_buf()
}
