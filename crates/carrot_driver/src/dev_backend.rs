//! Explicit, cache-isolated experimental development backends.

use crate::{Args, CompileOptions, cli};
#[cfg(feature = "cranelift")]
use std::process::Command;
use std::process::ExitCode;

pub(crate) const JIT_CHILD: &str = "__carrot_cranelift_jit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backend {
    Llvm,
    Cranelift,
}

impl Backend {
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        match name {
            "llvm" => Ok(Self::Llvm),
            "cranelift" => Ok(Self::Cranelift),
            _ => Err(format!("unknown codegen backend `{name}`: expected llvm or cranelift")),
        }
    }
}

/// Keep the opt-in leaf cache next to the target's ordinary build artifacts so cleaning the
/// project removes it also. No files are read or written by JIT, and a read-only cache is a miss.
#[cfg(feature = "cranelift")]
fn leaf_cache(target: &std::path::Path, options: &CompileOptions) -> Option<carrot_codegen::ObjectCache> {
    let target = if target.is_file() { target.parent().unwrap_or(target) } else { target };
    (std::env::var_os("CARROT_CRANELIFT_LEAF_CACHE").as_deref() == Some(std::ffi::OsStr::new("1"))).then(|| {
        carrot_codegen::ObjectCache::new(
            carrot_query::workspace::target_dir(target)
                .join("carrot")
                .join(&options.profile.dir)
                .join("objects/cranelift"),
            crate::build::compiler_fingerprint(),
        )
    })
}

/// A package and a standalone file share the checked TIR frontend. Package
/// eligibility is further checked *after* resolution, including every dependency.
fn development_target(path: &std::path::Path) -> bool {
    (path.is_dir() && path.join("carrot.toml").is_file())
        || (path.extension().is_some_and(|ext| ext == "ct") && path.is_file())
}

#[cfg(feature = "cranelift")]
pub(super) fn needs_native_build(loaded: &crate::package::Workspace) -> bool {
    crate::windows_exe::applies(loaded)
        || loaded
            .packages
            .iter()
            .any(|p| !p.link_libs.is_empty() || !p.rust.crates.is_empty() || crate::build::has_script(p))
}

/// Whether the caller may try default AOT selection. Keep the scripts and their existing cache on LLVM;
/// the file cache mixes the policy into its content key before knowing whether this program qualifies.
pub(crate) fn automatic_requested(args: &Args, options: &CompileOptions) -> bool {
    cfg!(all(feature = "cranelift", target_os = "linux", target_arch = "x86_64"))
        && matches!(args.command.as_str(), "build" | "run")
        && args.backend.is_none()
        && !args.jit
        && !args.release
        && options.profile.name == "dev"
        && !options.profile.opt_level.optimized()
        && options.profile.target_cpu == carrot_codegen::CpuBaseline::GENERIC
        && options.profile.packages.is_empty()
        && !carrot_query::library::make_bundle()
        && development_target(&args.target)
        && !args.lib_only
        && !args.tests
        && !args.all_targets
        && args.cross.is_none()
        && !options.debug
        && !options.profile.debug
        && !options.profile_alloc
        && !options.profile_cpu
        && !options.strip
        && !options.lto
        && !options.pgo_generate
        && options.pgo_use.is_none()
        && !options.sanitize.instruments()
        && !options.sanitize.needs_runtime()
        && options.emit.is_none()
        && options.emit_ir.is_none()
        && options.emit_deps.is_none()
        && args.timings.is_none()
        && options.const_steps.is_none()
        && options.instantiation_depth.is_none()
        && args.link_libs.is_empty()
        && args.program_args.is_empty()
        && ["CARROT_CODEGEN_UNITS", "CARROT_WHOLE_MODULE", "CARROT_VERIFY_IR"]
            .iter()
            .all(|name| std::env::var_os(name).is_none())
}

/// Doc examples are checked programs with real executable entry points. Keep eligibility tied to
/// uninstrumented native O0, and let the existing semantic/runtime gate inspect the checked TIR.
/// A doc compile-fail/no-run case never reaches the backend.
#[cfg(feature = "cranelift")]
pub(super) fn doc_profile(options: &CompileOptions) -> bool {
    matches!(options.profile.name.as_str(), "test" | "dev")
        && !options.profile.opt_level.optimized()
        && options.profile.target_cpu == carrot_codegen::CpuBaseline::GENERIC
        && options.profile.packages.is_empty()
        && !options.debug
        && !options.profile.debug
        && !options.strip
        && !options.lto
        && !options.pgo_generate
        && options.pgo_use.is_none()
        && !options.sanitize.instruments()
        && !options.sanitize.needs_runtime()
        && options.link_libs.is_empty()
        && options.const_steps.is_none()
        && options.instantiation_depth.is_none()
        && !carrot_tir::target::is_cross()
        && ["CARROT_CODEGEN_UNITS", "CARROT_WHOLE_MODULE", "CARROT_VERIFY_IR"]
            .iter()
            .all(|name| std::env::var_os(name).is_none())
}

/// Keep package test dispatch, process isolation, timeout, filtering and doc-output verification in
/// the normal runner. Only swap the backend that produces one checked doc example's executable.
#[cfg(feature = "cranelift")]
pub(crate) fn try_doc(
    backend: Option<Backend>,
    program: &carrot_tir::Program,
    sources: &carrot_diag::SourceMap,
    loaded: &crate::package::Workspace,
    output: &std::path::Path,
    options: &CompileOptions,
) -> Result<bool, ExitCode> {
    // Only Linux x86-64 selects automatically; other supported native AOT hosts must opt in.
    let try_backend = backend == Some(Backend::Cranelift)
        || (backend.is_none() && cfg!(all(target_os = "linux", target_arch = "x86_64")));
    if try_backend && doc_profile(options) && try_automatic(program, sources, loaded, output, options)? {
        return Ok(true);
    }
    if backend == Some(Backend::Cranelift) {
        return Err(cli::usage_error(
            "test",
            "this doc example is outside Cranelift's native O0 runtime-parity subset; use --backend llvm",
        ));
    }
    Ok(false)
}

#[cfg(not(feature = "cranelift"))]
pub(crate) fn try_doc(
    backend: Option<Backend>,
    _: &carrot_tir::Program,
    _: &carrot_diag::SourceMap,
    _: &crate::package::Workspace,
    _: &std::path::Path,
    _: &CompileOptions,
) -> Result<bool, ExitCode> {
    if backend == Some(Backend::Cranelift) {
        return Err(cli::usage_error(
            "test",
            "Cranelift doc tests require a compiler built with the cranelift feature",
        ));
    }
    Ok(false)
}

/// Reuses the normal checked frontend. `false` means the caller can still compile that same TIR with LLVM;
/// no program has run, and no requested output has been touched. Once object emission succeeds, link/copy
/// failures are ordinary build errors, not a reason to run a second linker or program.
#[cfg(feature = "cranelift")]
pub(crate) fn try_automatic(
    program: &carrot_tir::Program,
    sources: &carrot_diag::SourceMap,
    loaded: &crate::package::Workspace,
    output: &std::path::Path,
    options: &CompileOptions,
) -> Result<bool, ExitCode> {
    let entry = &loaded.packages[loaded.entry_package];
    let entry_file =
        loaded.packages[..loaded.entry_package].iter().map(|p| p.modules.len()).sum::<usize>() + loaded.entry_module;
    if (entry.dir.is_none() && entry.modules.len() != 1)
        || !program.build_inputs.is_empty()
        || needs_native_build(loaded)
        || crate::scripts::is_script(&sources.get(carrot_diag::FileId(entry_file as u32)).text)
    {
        return Ok(false);
    }
    let Ok(work) = crate::TempDir::new() else { return Ok(false) };
    let obj = work.path.join("program.o");
    let opts = carrot_codegen::cranelift::CraneliftOptions {
        overflow_checks: options.profile.overflow_checks,
        debug_assertions: options.profile.debug_assertions,
    };
    let started = std::time::Instant::now();
    let source = std::path::Path::new(&sources.get(carrot_diag::FileId(entry_file as u32)).path);
    let cache = leaf_cache(entry.dir.as_deref().unwrap_or(source), options);
    if let Err(reason) =
        carrot_codegen::cranelift::emit_cached_object(program, sources, &obj, &opts, true, cache.as_ref())
    {
        if options.verbose {
            eprintln!("codegen backend: LLVM (Cranelift not selected: {reason})");
        }
        return Ok(false);
    }
    if options.verbose {
        eprintln!("codegen backend: Cranelift (automatic)");
        eprintln!("phase codegen: {}", crate::format_ms(started.elapsed()));
    }
    let exe = work.path.join("program").with_extension(crate::platform::exe_extension());
    let started = std::time::Instant::now();
    crate::link(&[obj], &exe, &[], &crate::LinkOptions::program(options)).map_err(|message| {
        eprintln!("error: {message}");
        ExitCode::from(2)
    })?;
    if options.verbose {
        eprintln!("phase link: {}", crate::format_ms(started.elapsed()));
    }
    crate::copy_executable(&exe, output)?;
    Ok(true)
}

#[cfg(not(feature = "cranelift"))]
pub(crate) fn try_automatic(
    _program: &carrot_tir::Program,
    _sources: &carrot_diag::SourceMap,
    _loaded: &crate::package::Workspace,
    _output: &std::path::Path,
    _options: &CompileOptions,
) -> Result<bool, ExitCode> {
    Ok(false)
}

fn canonical_runtime_requested() -> bool {
    std::env::var_os("CARROT_CRANELIFT_RUNTIME_EXPERIMENT").as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub(crate) fn dispatch(args: &Args, options: &CompileOptions, argv: &[String], child: bool) -> ExitCode {
    if options.profile.packages.iter().any(|p| p.opt_level.is_some()) {
        return cli::usage_error(&args.command, "package opt-level requires the LLVM backend");
    }
    if options.profile.target_cpu != carrot_codegen::CpuBaseline::GENERIC {
        return cli::usage_error(
            &args.command,
            "an explicit target-cpu or target-features setting requires the LLVM backend",
        );
    }
    if args.jit && canonical_runtime_requested() {
        return cli::usage_error(&args.command, "the private canonical-runtime experiment is AOT-only");
    }
    if child && !args.jit {
        return cli::usage_error("run", "the JIT child requires `--jit`");
    }
    if args.jit && args.backend == Some(Backend::Llvm) {
        return cli::usage_error("run", "`--jit` requires Cranelift; it cannot be combined with `--backend llvm`");
    }
    if args.release || !matches!(options.profile.name.as_str(), "dev") || options.profile.opt_level.optimized() {
        return cli::usage_error(&args.command, "Cranelift currently supports only the unoptimized dev profile");
    }
    if !development_target(&args.target) || args.lib_only || args.tests || args.all_targets {
        return cli::usage_error(&args.command, "Cranelift requires a native source, binary package or example target");
    }
    if args.cross.is_some()
        || options.debug
        || options.profile.debug
        || options.strip
        || options.lto
        || options.pgo_generate
        || options.pgo_use.is_some()
        || options.sanitize.instruments()
        || options.sanitize.needs_runtime()
        || options.emit.is_some()
        || options.emit_ir.is_some()
        || options.emit_deps.is_some()
        || args.timings.is_some()
        || !args.link_libs.is_empty()
        || (!args.jit && !args.program_args.is_empty())
    {
        return cli::usage_error(
            &args.command,
            "debug, cross, instrumentation, artifact and program-argument options are not supported by this experimental backend",
        );
    }
    if args.target.is_file() {
        let text = match std::fs::read_to_string(&args.target) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("error: cannot read {}: {error}", args.target.display());
                return ExitCode::from(1);
            }
        };
        if crate::scripts::is_script(&text) {
            return cli::usage_error(
                &args.command,
                "the experimental Cranelift backend does not support scripts with manifests or shebangs",
            );
        }
    }
    #[cfg(feature = "cranelift")]
    {
        if args.jit && !child {
            // Keep program aborts, signals and process exits isolated from the command that launched them.
            let status =
                std::env::current_exe().and_then(|exe| Command::new(exe).arg(JIT_CHILD).args(&argv[1..]).status());
            return match status {
                Ok(status) => ExitCode::from(crate::exit_code_of(status)),
                Err(error) => {
                    eprintln!("error: cannot start the Cranelift JIT: {error}");
                    ExitCode::from(2)
                }
            };
        }
        let selected = match selected_targets(args, options) {
            Ok(selected) => selected,
            Err(error) => return error,
        };
        crate::set_one_shot(selected.len() == 1);
        for target in &selected {
            let code = execute(target, options).unwrap_or_else(|code| code);
            if code != ExitCode::SUCCESS {
                return code;
            }
        }
        ExitCode::SUCCESS
    }
    #[cfg(not(feature = "cranelift"))]
    {
        let _ = argv;
        eprintln!("error: Cranelift is not built into this driver (build carrot_driver with --features cranelift)");
        ExitCode::from(2)
    }
}

/// Resolve the same checked packages, named binaries and staged examples that the
/// ordinary frontend builds. Resolve *all* outputs before compiling any of them,
/// so a multi-target `-o` never leaves a partially overwritten executable.
#[cfg(feature = "cranelift")]
fn selected_targets(args: &Args, options: &CompileOptions) -> Result<Vec<Args>, ExitCode> {
    use crate::{
        targets::{self, TargetKind},
        workspace::Scope,
    };
    let error = |message: String| {
        eprintln!("error: {message}");
        ExitCode::from(1)
    };
    let is_build = args.command == "build";
    let workspace = matches!(args.scope, Scope::Members { .. });
    let dirs = match &args.scope {
        Scope::Standalone => vec![(&args.target, true)],
        Scope::Members { members, named, .. } => {
            if !is_build && members.len() != 1 {
                return Err(cli::usage_error("run", "select one workspace package with `-p`"));
            }
            members.iter().map(|m| (&m.dir, named.contains(&m.name))).collect()
        }
    };
    let mut selected = Vec::new();
    for (dir, required) in dirs {
        let mut single = args.clone();
        single.scope = Scope::Standalone;
        single.target = dir.clone();
        let target_root = carrot_query::workspace::target_dir(dir).join("carrot").join(&options.profile.dir);
        let mut push = |mut target: Args, folder: &str, name: &str| {
            if is_build && target.output.is_none() {
                let out = target_root.join(folder);
                std::fs::create_dir_all(&out).map_err(|e| error(format!("cannot create {}: {e}", out.display())))?;
                target.output = Some(out.join(name).with_extension(crate::platform::exe_extension()));
            }
            selected.push(target);
            Ok::<(), ExitCode>(())
        };
        if args.example.is_some() || args.examples {
            let examples = if let Some(name) = &args.example {
                vec![targets::find_by_name(dir, TargetKind::Example, name).map_err(error)?]
            } else {
                targets::discover(dir, TargetKind::Example)
            };
            for example in &examples {
                let mut ex = single.clone();
                ex.target =
                    targets::stage_wrapper(dir, example, &target_root.join("targets"), crate::lock_mode(options, dir))
                        .map_err(error)?;
                ex.example = None;
                ex.examples = false;
                push(ex, "examples", &example.name)?;
            }
        } else if (workspace || args.bins) && dir.is_dir() {
            let mut bins = crate::package_bin_targets(dir).map_err(error)?;
            if let Some(name) = &args.bin_target {
                bins.retain(|bin| &bin.name == name);
            }
            if bins.is_empty() {
                if required || args.bin_target.is_some() {
                    return Err(error(format!("{} has no selected binary target", dir.display())));
                }
                continue;
            }
            if !is_build && bins.len() > 1 {
                return Err(cli::usage_error("run", "select one binary with `--bin <name>`"));
            }
            for bin in bins {
                let mut named = single.clone();
                named.bin_target = Some(bin.name.clone());
                push(named, "bin", &bin.name)?;
            }
        } else {
            if args.bin_target.is_none() && crate::library::dir_is_library(dir) {
                return Err(cli::usage_error(
                    &args.command,
                    "Cranelift requires a binary package, not a library artifact",
                ));
            }
            selected.push(single);
        }
    }
    if selected.is_empty() {
        return Err(error("no selected binary or example target".into()));
    }
    if selected.len() > 1 && args.output.is_some() {
        return Err(cli::usage_error("build", "`-o` names one file: select one package, binary or example"));
    }
    Ok(selected)
}

#[cfg(feature = "cranelift")]
fn execute(args: &Args, options: &CompileOptions) -> Result<ExitCode, ExitCode> {
    use carrot_codegen::cranelift;
    use std::{path::Path, time::Instant};

    let options = &CompileOptions { run_build_scripts: false, ..options.clone() };
    let opened =
        crate::open_front_end(&args.target, options, &crate::SourceOverrides::new(), args.bin_target.as_deref())?;
    if needs_native_build(&opened.loaded) {
        return Err(cli::usage_error(
            &args.command,
            "this backend cannot link build scripts, native libraries, Rust interop, or a Windows program's resources",
        ));
    }
    let crate::FrontEnd { sources, mut program, diags, loaded, files, parsed, script_inputs, rust_libs, .. } =
        opened.check(options)?;
    if diags.has_errors() {
        crate::report_errors("compile", &args.target, &diags, &sources, options.diagnostics, None);
        return Err(ExitCode::from(1));
    }
    crate::print_warnings(&diags, &sources, options.diagnostics, options.report_clean);
    let program = program.take().expect("checking without errors produces a program");
    if !script_inputs.is_empty() || !rust_libs.is_empty() {
        return Err(cli::usage_error(&args.command, "this backend cannot link build scripts or Rust interop"));
    }
    let opts = cranelift::CraneliftOptions {
        overflow_checks: options.profile.overflow_checks,
        debug_assertions: options.profile.debug_assertions,
    };
    let fail = |message: String| {
        eprintln!("error: Cranelift: {message}");
        ExitCode::from(1)
    };
    let canonical_runtime = canonical_runtime_requested();
    let started = Instant::now();
    if args.jit {
        // This is the dedicated JIT child. open_front_end().check() ran the checked frontend, including
        // memory checks and const evaluation, and returned no diagnostics errors for this program.
        let code = {
            #[cfg(target_os = "linux")]
            match cranelift::validate(&program, &opts) {
                Ok(_) => unsafe { cranelift::run_jit(&program, &sources, &opts) }.map_err(fail)?,
                Err(reason) => {
                    let entry = &loaded.packages[loaded.entry_package];
                    let start = loaded.packages[..loaded.entry_package].iter().map(|p| p.modules.len()).sum::<usize>();
                    // Only try the mixed representation before any user code ran. A native error
                    // after materialization or a nonzero program exit must never run the app again.
                    crate::test_jit::mixed_program(
                        &program,
                        &sources,
                        &loaded,
                        options,
                        start..start + entry.modules.len(),
                        args,
                        &reason,
                    )
                    .map_err(fail)?
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                unsafe { cranelift::run_jit(&program, &sources, &opts) }.map_err(fail)?
            }
        };
        if options.verbose {
            eprintln!("phase Cranelift JIT compile and run: {}", crate::format_ms(started.elapsed()));
        }
        crate::forget_on_exit((program, sources, loaded, files, parsed));
        return Ok(ExitCode::from(code as u8));
    }
    let work = crate::TempDir::new().map_err(|error| fail(error.to_string()))?;
    let object_extension = if crate::platform::windows() { "obj" } else { "o" };
    let obj = work.path.join("program").with_extension(object_extension);
    let (objects, link_options) = if canonical_runtime {
        let support = work.path.join("process-runtime").with_extension(object_extension);
        cranelift::emit_canonical_process_objects(&program, &sources, &obj, &support, &opts).map_err(fail)?;
        if options.verbose {
            eprintln!("codegen backend: Cranelift (private canonical-runtime AOT probe)");
        }
        (vec![obj, support], crate::LinkOptions::program(options))
    } else {
        let cache = leaf_cache(&args.target, options);
        cranelift::emit_cached_object(&program, &sources, &obj, &opts, false, cache.as_ref()).map_err(fail)?;
        (vec![obj], crate::LinkOptions::default())
    };
    if options.verbose {
        eprintln!("phase Cranelift codegen: {}", crate::format_ms(started.elapsed()));
    }
    let exe = work.path.join("program").with_extension(crate::platform::exe_extension());
    let started = Instant::now();
    crate::link(&objects, &exe, &[], &link_options).map_err(fail)?;
    if options.verbose {
        eprintln!("phase link: {}", crate::format_ms(started.elapsed()));
    }
    crate::forget_on_exit((program, sources, files, parsed));
    if args.command == "build" {
        let name = Path::new(&loaded.stem);
        crate::copy_executable(&exe, args.output.as_deref().unwrap_or(name))?;
        return Ok(ExitCode::SUCCESS);
    }
    Command::new(&exe)
        .status()
        .map(|status| ExitCode::from(crate::exit_code_of(status)))
        .map_err(|error| fail(format!("cannot run generated binary: {error}")))
}

/// Only selected entry-package scalar leaves can be moved to Cranelift. LLVM keeps the complete
/// test runner ABI and owns fallible operations, language runtime and process entry.
#[derive(Clone, Copy)]
pub(crate) struct TestPolicy {
    pub strict: bool,
    pub jit: bool,
    verbose: bool,
}

impl TestPolicy {
    pub fn select(args: &Args, options: &CompileOptions) -> Option<Self> {
        let strict = args.jit || args.backend == Some(Backend::Cranelift);
        let automatic = cfg!(all(feature = "cranelift", target_os = "linux", target_arch = "x86_64"))
            && args.backend.is_none()
            && !args.metrics
            && !args.interpret
            && !args.mutate;
        if strict || automatic {
            #[cfg(feature = "cranelift")]
            if strict || (doc_profile(options) && options.emit.is_none() && options.emit_ir.is_none()) {
                return Some(Self { strict, jit: args.jit, verbose: args.verbose });
            }
            #[cfg(not(feature = "cranelift"))]
            {
                let _ = options;
                if strict {
                    return Some(Self { strict, jit: args.jit, verbose: args.verbose });
                }
            }
        }
        None
    }
}

pub(crate) struct TestSidecar {
    /// Keep the temporary native input alive until the linker has closed it, including on Windows.
    _work: crate::TempDir,
    pub object: std::path::PathBuf,
    pub names: std::sync::Arc<std::collections::BTreeMap<usize, String>>,
}

pub(crate) fn test_sidecar(
    policy: TestPolicy,
    program: &carrot_tir::Program,
    sources: &carrot_diag::SourceMap,
    loaded: &crate::package::Workspace,
    options: &CompileOptions,
) -> Result<Option<TestSidecar>, ExitCode> {
    // A package can consist entirely of doctests. There is no dispatcher work to select there.
    if program.tests.is_empty() && (!policy.jit || (program.test_hooks.is_empty() && program.fuzzes.is_empty())) {
        return Ok(None);
    }
    #[cfg(feature = "cranelift")]
    let attempt = || -> Result<TestSidecar, String> {
        if !doc_profile(options) || options.emit.is_some() || options.emit_ir.is_some() {
            return Err("only uninstrumented native O0 tests with generic target CPU are supported".into());
        }
        let work = crate::TempDir::new().map_err(|e| e.to_string())?;
        let object = work.path.join(if policy.jit {
            "checked-functions.tir"
        } else if cfg!(windows) {
            "cranelift.obj"
        } else {
            "cranelift.o"
        });
        let entry = &loaded.packages[loaded.entry_package];
        let start = loaded.packages[..loaded.entry_package].iter().map(|p| p.modules.len()).sum::<usize>();
        let files = start..start + entry.modules.len();
        let cache = if policy.jit { None } else { entry.dir.as_deref().and_then(|path| leaf_cache(path, options)) };
        let settings = carrot_codegen::cranelift::CraneliftOptions {
            overflow_checks: options.profile.overflow_checks,
            debug_assertions: options.profile.debug_assertions,
        };
        let names = if policy.jit {
            #[cfg(target_os = "linux")]
            {
                let (names, recipe) = carrot_codegen::cranelift::jit_test_recipe(program, sources, files, &settings)?;
                std::fs::write(&object, recipe).map_err(|e| e.to_string())?;
                names
            }
            #[cfg(not(target_os = "linux"))]
            {
                return Err("test JIT is not supported on this host".into());
            }
        } else {
            carrot_codegen::cranelift::emit_test_sidecar(program, sources, files, &object, &settings, cache.as_ref())?
        };
        if names.is_empty() && !policy.jit {
            return Err("no supported reachable entry-package scalar functions".into());
        }
        Ok(TestSidecar { _work: work, object, names: std::sync::Arc::new(names) })
    };
    #[cfg(not(feature = "cranelift"))]
    let attempt = || -> Result<TestSidecar, String> {
        let _ = (sources, loaded, options);
        Err("the compiler was built without the cranelift feature".into())
    };
    match attempt() {
        Ok(sidecar) => {
            if policy.verbose {
                let mode = if policy.jit { "JIT; dynamic dispatcher" } else { "AOT" };
                eprintln!(
                    "codegen backend: Cranelift ({} test leaves; LLVM test harness; {mode})",
                    sidecar.names.len()
                );
            }
            Ok(Some(sidecar))
        }
        Err(reason) if policy.strict => {
            Err(cli::usage_error("test", &format!("cannot select Cranelift: {reason}; use --backend llvm")))
        }
        Err(reason) => {
            if policy.verbose {
                eprintln!("codegen backend: LLVM (test sidecar not selected: {reason})");
            }
            Ok(None)
        }
    }
}
