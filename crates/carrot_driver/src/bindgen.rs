//! `carrot bindgen`: C headers to Carrot declarations (raw by default, with opt-in `--ownership` managed wrappers),
//! Carrot exports to a C header (`--export`), target-specific ABI reports & diffs (`--abi-report`, `--abi-diff`),
//! constrained WebAssembly Component Model WIT + Canonical ABI adapters (`--wit`), and Rust crate interop (`--rust`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::DiagnosticOptions;
use crate::abi::DiffFormat;

/// What the command line asked for.
struct Request {
    header: Option<String>,
    export: Option<String>,
    /// `--rust`: a Rust crate directory or `Cargo.toml`.
    rust: Option<String>,
    /// `--shim`: where the shim crate is written.
    shim: Option<String>,
    rust_toolchain: Option<String>,
    rustdoc_json: Option<String>,
    /// `--ownership`: opt-in TOML ownership manifest for managed C wrapper generation (BG13, #1849).
    ownership: Option<String>,
    /// `--abi-report`: target-specific ABI inventory for exported `c fn` symbols and `: C` records (BG14, #1848).
    abi_report: Option<String>,
    /// `--abi-diff <old.json> <new.json>`: compare two same-target ABI reports (BG14, #1848).
    abi_diff: Option<(String, String)>,
    /// `--target`: target triple for `--abi-report`.
    target_triple: Option<String>,
    /// `--format`: `human` or `json` for `--abi-diff`.
    diff_format: Option<DiffFormat>,
    /// `--wit`: generate WIT + optional Canonical ABI adapter from a Carrot target (WA8, #1846).
    wit: Option<String>,
    /// `--wit-adapter`: optional Carrot source path for the Canonical ABI adapter.
    wit_adapter: Option<String>,
    /// `--wit-package`: explicit WIT package identifier (`ns:name@ver`).
    wit_package: Option<String>,
    /// `--wit-module`: Carrot import path used by the generated WIT adapter.
    wit_module: Option<String>,
    out: Option<String>,
    guard: Option<String>,
    clang_args: Vec<String>,
    include_headers: Vec<String>,
    wrappers: Option<String>,
    wrapper_include: Option<String>,
    inputs: Option<String>,
    /// How `--export`, `--abi-report`, and `--wit` render diagnostics.
    diagnostics: DiagnosticOptions,
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let request = match parse(args) {
        Ok(request) => request,
        Err(message) => return usage_error(&message),
    };
    let mode_count = usize::from(request.rust.is_some())
        + usize::from(request.export.is_some())
        + usize::from(request.abi_report.is_some())
        + usize::from(request.abi_diff.is_some())
        + usize::from(request.wit.is_some());
    if mode_count > 1 {
        return usage_error(
            "choose only one mode: C header import, `--export`, `--rust`, `--abi-report`, `--abi-diff`, or `--wit`",
        );
    }

    if let Some((old_path, new_path)) = &request.abi_diff {
        if request.header.is_some()
            || !request.clang_args.is_empty()
            || request.wrappers.is_some()
            || request.wrapper_include.is_some()
            || request.inputs.is_some()
            || request.ownership.is_some()
            || request.guard.is_some()
            || request.target_triple.is_some()
            || request.wit_adapter.is_some()
            || request.wit_package.is_some()
            || request.wit_module.is_some()
            || request.shim.is_some()
            || request.rust_toolchain.is_some()
            || request.rustdoc_json.is_some()
        {
            return usage_error("`--abi-diff` only accepts `--out <file>` and `--format human|json`");
        }
        return crate::abi::run_diff(
            Path::new(old_path),
            Path::new(new_path),
            request.out.as_deref().map(Path::new),
            request.diff_format.unwrap_or(DiffFormat::Human),
        );
    }
    if request.diff_format.is_some() {
        return usage_error("`--format` only applies to `--abi-diff`");
    }

    let Some(out) = request.out.clone() else {
        return usage_error("missing `--out <file>`");
    };

    if let Some(target) = &request.abi_report {
        if request.header.is_some()
            || !request.clang_args.is_empty()
            || request.wrappers.is_some()
            || request.wrapper_include.is_some()
            || request.inputs.is_some()
            || request.ownership.is_some()
            || request.guard.is_some()
            || request.wit_adapter.is_some()
            || request.wit_package.is_some()
            || request.wit_module.is_some()
            || request.shim.is_some()
            || request.rust_toolchain.is_some()
            || request.rustdoc_json.is_some()
        {
            return usage_error(
                "`--abi-report` only accepts `--out <file>`, `--target <triple>`, and diagnostic options",
            );
        }
        return crate::abi::run_report(
            Path::new(target),
            Path::new(&out),
            request.target_triple.as_deref(),
            &request.diagnostics,
        );
    }
    if request.target_triple.is_some() {
        return usage_error("`--target` only applies to `--abi-report`");
    }

    if let Some(target) = &request.wit {
        if request.header.is_some()
            || !request.clang_args.is_empty()
            || request.wrappers.is_some()
            || request.wrapper_include.is_some()
            || request.inputs.is_some()
            || request.ownership.is_some()
            || request.guard.is_some()
            || request.shim.is_some()
            || request.rust_toolchain.is_some()
            || request.rustdoc_json.is_some()
        {
            return usage_error(
                "`--wit` only accepts `--out <file.wit>`, `--wit-adapter <file.ct>`, `--wit-package <pkg>`, `--wit-module <mod>`, and diagnostic options",
            );
        }
        return crate::wit::run(
            Path::new(target),
            Path::new(&out),
            request.wit_adapter.as_deref().map(Path::new),
            request.wit_package.as_deref(),
            request.wit_module.as_deref(),
            &request.diagnostics,
        );
    }
    if request.wit_adapter.is_some() || request.wit_package.is_some() || request.wit_module.is_some() {
        return usage_error("`--wit-adapter`, `--wit-package`, and `--wit-module` only apply to `--wit`");
    }

    if let Some(krate) = &request.rust {
        if request.header.is_some() || request.export.is_some() {
            return usage_error("`--rust` takes a crate, not a header or `--export`");
        }
        if !request.clang_args.is_empty()
            || request.wrappers.is_some()
            || request.wrapper_include.is_some()
            || request.inputs.is_some()
            || request.ownership.is_some()
        {
            return usage_error("`--rust` takes no C compiler options and no wrapper options");
        }
        let Some(shim) = request.shim.clone() else {
            return usage_error("`--rust` needs `--shim <dir>`, where the shim crate is written");
        };
        return rust(&request, krate, &out, &shim);
    }
    if request.shim.is_some() || request.rust_toolchain.is_some() || request.rustdoc_json.is_some() {
        return usage_error("`--shim`, `--rust-toolchain`, and `--rustdoc-json` only apply to `--rust`");
    }
    if let Some(target) = &request.export {
        if request.header.is_some() {
            return usage_error("`--export` takes a package or file, not a header");
        }
        if !request.clang_args.is_empty()
            || request.wrappers.is_some()
            || request.wrapper_include.is_some()
            || request.inputs.is_some()
            || request.ownership.is_some()
        {
            return usage_error("`--export` takes no C compiler options and no wrapper options");
        }
        return crate::export::run(Path::new(target), Path::new(&out), request.guard.as_deref(), &request.diagnostics);
    }
    if request.guard.is_some() {
        return usage_error("`--guard` only applies to `--export`");
    }
    let Some(header) = request.header.clone() else {
        return usage_error("missing the header path");
    };
    import(&request, &header, &out)
}

/// `carrot bindgen --rust <crate>`: rustdoc's JSON for the crate (run here, or read from `--rustdoc-json`), then the
/// Carrot module and the shim crate. Exit 1 when the crate or its JSON cannot be read, 2 for a usage or I/O error.
fn rust(request: &Request, krate: &str, out: &str, shim: &str) -> ExitCode {
    let info = match crate::rust_interop::locate(Path::new(krate)) {
        Ok(info) => info,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    let pinned = request.rust_toolchain.as_deref();
    if let Some(version) = pinned
        && !crate::rust_interop::is_exact_version(version)
    {
        return usage_error("`--rust-toolchain` takes an exact version such as `1.100.0`");
    }
    let toolchain = match crate::rust_interop::verify_toolchain(pinned) {
        Ok(version) => version,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
    };
    let json = match &request.rustdoc_json {
        Some(path) => match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                eprintln!("error: cannot read {path}: {e}");
                return ExitCode::from(2);
            }
        },
        None => match crate::rust_interop::rustdoc_json(&info, pinned) {
            Ok(text) => text,
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(1);
            }
        },
    };
    let generated = match crate::rust_interop::generate(&info, &toolchain, &json, Path::new(shim)) {
        Ok(generated) => generated,
        Err(message) => {
            eprintln!("error: {message}");
            return ExitCode::from(1);
        }
    };
    for note in &generated.notes {
        eprintln!("warning: {note}");
    }
    if let Err(code) = write_file(out, &generated.module) {
        return code;
    }
    if let Err(message) = crate::rust_interop::write_shim(Path::new(shim), &generated) {
        eprintln!("error: {message}");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}

fn import(request: &Request, header: &str, out: &str) -> ExitCode {
    if let Err(e) = std::fs::metadata(header) {
        eprintln!("error: cannot read {header}: {e}");
        return ExitCode::from(2);
    }
    let ownership = match &request.ownership {
        Some(path) => {
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(e) => {
                    eprintln!("error: cannot read ownership manifest `{path}`: {e}");
                    return ExitCode::from(2);
                }
            };
            match carrot_bindgen::ownership::parse_manifest(&text) {
                Ok(manifest) => Some((path.replace('\\', "/"), manifest)),
                Err(message) => {
                    eprintln!("error: invalid ownership manifest `{path}`: {message}");
                    return ExitCode::from(1);
                }
            }
        }
        None => None,
    };
    let wrapper_include = request.wrapper_include.clone().unwrap_or_else(|| header.replace('\\', "/"));
    let options = carrot_bindgen::Options {
        header: PathBuf::from(header),
        clang_args: request.clang_args.clone(),
        wrappers: request.wrappers.as_ref().map(|_| wrapper_include),
        include_headers: request.include_headers.clone(),
        ownership,
    };
    let generated = match carrot_bindgen::generate(&options) {
        Ok(generated) => generated,
        Err(carrot_bindgen::Error::Load(message)) | Err(carrot_bindgen::Error::Clang(message)) => {
            eprintln!("error: {message}");
            return ExitCode::from(2);
        }
        Err(carrot_bindgen::Error::Ownership(message)) => {
            eprintln!("error: ownership annotation validation failed: {message}");
            return ExitCode::from(1);
        }
        Err(carrot_bindgen::Error::Parse(errors)) => {
            for error in &errors {
                eprintln!("error: {error}");
            }
            let plural = if errors.len() == 1 { "" } else { "s" };
            eprintln!("error: could not parse {header} ({} error{plural})", errors.len());
            return ExitCode::from(1);
        }
    };
    for warning in &generated.warnings {
        eprintln!("warning: {warning}");
    }
    if let Err(code) = write_file(out, &generated.module) {
        return code;
    }
    if let (Some(path), Some(text)) = (&request.wrappers, &generated.wrappers)
        && let Err(code) = write_file(path, text)
    {
        return code;
    }
    if let Some(path) = &request.inputs {
        let mut previous = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                eprintln!("error: cannot read {path}: {e}");
                return ExitCode::from(2);
            }
        };
        if !previous.is_empty() && !previous.ends_with('\n') {
            previous.push('\n');
        }
        for input in &generated.inputs {
            let Some(text) = input.to_str() else {
                eprintln!("error: cannot record a non-UTF-8 bindgen input");
                return ExitCode::from(2);
            };
            if text.contains(['\n', '\r']) || text.trim() != text || text.starts_with('#') {
                eprintln!("error: cannot record bindgen input as a build-script input line: {text:?}");
                return ExitCode::from(2);
            }
            if !previous.lines().any(|line| line == text) {
                previous.push_str(text);
                previous.push('\n');
            }
        }
        if let Err(code) = write_file(path, &previous) {
            return code;
        }
    }
    ExitCode::SUCCESS
}

/// Writes `text` to `path`, creating its directory. Exit code 2 on failure, like every I/O error of the command.
pub(crate) fn write_file(path: &str, text: &str) -> Result<(), ExitCode> {
    if let Some(parent) = Path::new(path).parent().filter(|parent| !parent.as_os_str().is_empty())
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        eprintln!("error: cannot create {}: {e}", parent.display());
        return Err(ExitCode::from(2));
    }
    if let Err(e) = std::fs::write(path, text) {
        eprintln!("error: cannot write {path}: {e}");
        return Err(ExitCode::from(2));
    }
    Ok(())
}

/// Reads the arguments; `carrot bindgen --help` is printed from the command tree (`cli.rs`).
fn parse(args: &[String]) -> Result<Request, String> {
    let mut request = Request {
        header: None,
        export: None,
        rust: None,
        shim: None,
        rust_toolchain: None,
        rustdoc_json: None,
        ownership: None,
        abi_report: None,
        abi_diff: None,
        target_triple: None,
        diff_format: None,
        wit: None,
        wit_adapter: None,
        wit_package: None,
        wit_module: None,
        out: None,
        guard: None,
        clang_args: Vec::new(),
        include_headers: Vec::new(),
        wrappers: None,
        wrapper_include: None,
        inputs: None,
        diagnostics: DiagnosticOptions::default(),
    };
    let mut iterator = args.iter();
    while let Some(raw) = iterator.next() {
        let (option, inline) = match raw.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_string())),
            _ => (raw.as_str(), None),
        };
        // The `[diagnostics]` group is the one `build`, `run`, `test`, `check`, `lint`, and `doc` take, parsed by the
        // same function so the two can never disagree.
        if crate::parse_diagnostic_option(&mut iterator, inline.as_deref(), option, &mut request.diagnostics)? {
            continue;
        }
        let mut value = |name: &str| -> Result<String, String> {
            match &inline {
                Some(value) => Ok(value.clone()),
                None => iterator.next().cloned().ok_or_else(|| format!("`{name}` needs a value")),
            }
        };
        match option {
            "--out" | "-o" => request.out = Some(value("--out")?),
            "--export" => request.export = Some(value("--export")?),
            "--rust" => request.rust = Some(value("--rust")?),
            "--shim" => request.shim = Some(value("--shim")?),
            "--rust-toolchain" => request.rust_toolchain = Some(value("--rust-toolchain")?),
            "--rustdoc-json" => request.rustdoc_json = Some(value("--rustdoc-json")?),
            "--ownership" => request.ownership = Some(value("--ownership")?),
            "--abi-report" => request.abi_report = Some(value("--abi-report")?),
            "--abi-diff" => {
                let old = value("--abi-diff")?;
                let new = iterator
                    .next()
                    .cloned()
                    .ok_or_else(|| "`--abi-diff` needs two report paths: `<old.json> <new.json>`".to_string())?;
                request.abi_diff = Some((old, new));
            }
            "--target" => request.target_triple = Some(value("--target")?),
            "--format" => {
                let raw_fmt = value("--format")?;
                request.diff_format = Some(match raw_fmt.as_str() {
                    "human" => DiffFormat::Human,
                    "json" => DiffFormat::Json,
                    other => return Err(format!("unknown `--format` `{other}` (expected `human` or `json`)")),
                });
            }
            "--wit" => request.wit = Some(value("--wit")?),
            "--wit-adapter" => request.wit_adapter = Some(value("--wit-adapter")?),
            "--wit-package" => request.wit_package = Some(value("--wit-package")?),
            "--wit-module" => request.wit_module = Some(value("--wit-module")?),
            "--guard" => request.guard = Some(value("--guard")?),
            "--inputs" => request.inputs = Some(value("--inputs")?),
            "--wrappers" => request.wrappers = Some(value("--wrappers")?),
            "--wrapper-include" => request.wrapper_include = Some(value("--wrapper-include")?),
            "--clang-arg" => request.clang_args.push(value("--clang-arg")?),
            "--include-header" => request.include_headers.push(value("--include-header")?),
            "-I" => request.clang_args.push(format!("-I{}", value("-I")?)),
            "-D" => request.clang_args.push(format!("-D{}", value("-D")?)),
            _ if option.starts_with("-I") || option.starts_with("-D") => request.clang_args.push(raw.clone()),
            _ if option.starts_with('-') => return Err(format!("unknown option `{option}`")),
            _ if request.header.is_none() => request.header = Some(raw.clone()),
            _ => return Err(format!("unexpected argument `{option}`")),
        }
    }
    Ok(request)
}

fn usage_error(message: &str) -> ExitCode {
    crate::cli::usage_error("bindgen", message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_header_and_an_output_are_read() {
        let request = parse(&args(&["a.h", "--out", "a.ct"])).unwrap();
        assert_eq!(request.header.as_deref(), Some("a.h"));
        assert_eq!(request.out.as_deref(), Some("a.ct"));
    }

    #[test]
    fn c_compiler_options_are_collected_in_order() {
        let request = parse(&args(&["a.h", "-I", "inc", "-Dx=1", "-I=ignored", "--clang-arg=-std=c99"])).unwrap();
        assert_eq!(request.clang_args, ["-Iinc", "-Dx=1", "-I=ignored", "-std=c99"]);
    }

    #[test]
    fn the_rust_options_are_read() {
        let request = parse(&args(&[
            "--rust",
            "crates/geometry",
            "--out",
            "geometry.ct",
            "--shim=shim",
            "--rust-toolchain",
            "1.100.0",
            "--rustdoc-json",
            "doc.json",
        ]))
        .unwrap();
        assert_eq!(request.rust.as_deref(), Some("crates/geometry"));
        assert_eq!(request.shim.as_deref(), Some("shim"));
        assert_eq!(request.rust_toolchain.as_deref(), Some("1.100.0"));
        assert_eq!(request.rustdoc_json.as_deref(), Some("doc.json"));
    }

    #[test]
    fn export_and_wrapper_options_are_read() {
        let request = parse(&args(&["--export", "pkg", "--out", "pkg.h", "--guard=PKG_H"])).unwrap();
        assert_eq!(request.export.as_deref(), Some("pkg"));
        assert_eq!(request.guard.as_deref(), Some("PKG_H"));
        let request = parse(&args(&["a.h", "--wrappers", "w.c", "--wrapper-include", "a.h"])).unwrap();
        assert_eq!(request.wrappers.as_deref(), Some("w.c"));
        assert_eq!(request.wrapper_include.as_deref(), Some("a.h"));
    }

    #[test]
    fn the_diagnostic_options_are_the_same_group_as_every_other_command() {
        let request = parse(&args(&["--export", "pkg", "--out", "pkg.h", "--diagnostic-format=json"])).unwrap();
        assert_eq!(request.diagnostics.format, crate::DiagnosticFormat::Json);
        let request = parse(&args(&["--export", "pkg", "--out", "pkg.h", "--no-color", "--width", "100"])).unwrap();
        assert_eq!(request.diagnostics.color, crate::ColorChoice::Never);
        assert_eq!(request.diagnostics.width, Some(100));
        assert!(parse(&args(&["--export", "pkg", "--out", "pkg.h", "--diagnostic-format=xml"])).is_err());
    }

    #[test]
    fn bad_command_lines_are_usage_errors() {
        assert!(parse(&args(&["a.h", "--bogus"])).is_err());
        assert!(parse(&args(&["a.h", "b.h"])).is_err());
        assert!(parse(&args(&["a.h", "--out"])).is_err());
        // `--help` never reaches this parser: the command tree answers it first.
        assert!(parse(&args(&["--help"])).is_err());
    }

    #[test]
    fn ownership_abi_and_wit_options_are_read() {
        let req = parse(&args(&["a.h", "--out", "a.ct", "--ownership", "a.toml"])).unwrap();
        assert_eq!(req.ownership.as_deref(), Some("a.toml"));

        let req = parse(&args(&["--abi-report", "pkg", "--out", "abi.json", "--target", "x86_64-unknown-linux-gnu"]))
            .unwrap();
        assert_eq!(req.abi_report.as_deref(), Some("pkg"));
        assert_eq!(req.target_triple.as_deref(), Some("x86_64-unknown-linux-gnu"));

        let req = parse(&args(&["--abi-diff", "old.json", "new.json", "--format=json"])).unwrap();
        assert_eq!(req.abi_diff, Some(("old.json".to_string(), "new.json".to_string())));
        assert_eq!(req.diff_format, Some(DiffFormat::Json));

        let req = parse(&args(&[
            "--wit",
            "api.ct",
            "--out",
            "api.wit",
            "--wit-adapter",
            "adapter.ct",
            "--wit-package",
            "carrot:demo@0.1.0",
            "--wit-module",
            "api",
        ]))
        .unwrap();
        assert_eq!(req.wit.as_deref(), Some("api.ct"));
        assert_eq!(req.wit_adapter.as_deref(), Some("adapter.ct"));
        assert_eq!(req.wit_package.as_deref(), Some("carrot:demo@0.1.0"));
        assert_eq!(req.wit_module.as_deref(), Some("api"));
    }
}
