//! `carrot build` of a source library (`spec/library.md`, LB2): a package other packages `use`, with no program and no
//! static or shared `[lib]`. It is checked, stored, and compiled as a dependency is (`spec/ctlib.md`, CL11-CL14), under
//! an empty program that uses it, so the programs that do use it find that work done. What the build writes is the
//! package's `.ctlib` file.
//!
//! A program reports only the errors of what it uses of a dependency. This one takes all of the package
//! ([`EntryMode::Library`]), so the build reports every error of its code. Its tests are for `carrot check` and
//! `carrot test`.

use std::path::Path;
use std::process::ExitCode;

use crate::{
    CompileOptions, EntryMode, FrontEnd, SourceOverrides, env_codegen_units, forget_on_exit, library_code,
    open_front_end_impl, package, package_flags, print_warnings, refuse_program_options, report_errors, timings,
    write_artifact,
};

/// Builds the source library in `target` into `output`, or without one into `<output_dir>/<package name>.ctlib`. On
/// failure the diagnostics are already printed.
pub(crate) fn build(
    target: &Path,
    output_dir: &Path,
    output: Option<&Path>,
    options: &CompileOptions,
) -> Result<(), ExitCode> {
    refuse_program_options(options)?;
    if options.emit.is_some() || options.emit_ir.is_some() {
        eprintln!("error: `--emit` and `--emit-ir` do not apply to a source library (spec/library.md, LB9)");
        return Err(ExitCode::from(2));
    }
    let start = timings::is_active().then(|| {
        timings::clear_pending();
        (timings::session_elapsed(), std::time::Instant::now())
    });
    let base = CompileOptions { mode: EntryMode::Library, incremental: false, ..options.clone() };
    let unit_options = crate::progress::with_progress(&base, "Compiling", target);
    let options = &unit_options;
    let opened = open_front_end_impl(target, options, &SourceOverrides::new(), None, false, None)?;
    let FrontEnd {
        loaded,
        files,
        parsed,
        libraries,
        sources,
        program,
        diags,
        script_inputs,
        rust_libs: _,
        link_workspaces: _link_workspaces,
        phases,
    } = opened.check(options)?;
    if diags.has_errors() {
        report_errors("compile", target, &diags, &sources, options.diagnostics, None);
        return Err(ExitCode::from(1));
    }
    print_warnings(&diags, &sources, options.diagnostics, options.report_clean);
    let program = program.expect("no errors means checking produced a program");
    let name = loaded.stem.as_str();
    if let Some(path) = options.emit_deps {
        let inputs = program.build_inputs.iter().chain(&script_inputs);
        write_artifact(path, &inputs.map(|input| format!("{input}\n")).collect::<String>())?;
    }

    let output = match output {
        Some(path) => path.to_path_buf(),
        None => output_dir.join(format!("{name}.ctlib")),
    };
    if output.is_dir() {
        eprintln!("error: the output path `{}` is a directory; pass `-o <file>`", output.display());
        return Err(ExitCode::from(2));
    }

    let opts = carrot_codegen::Options {
        opt_level: options.profile.opt_level,
        target_cpu: options.profile.target_cpu,
        debug_assertions: options.profile.debug_assertions,
        overflow_checks: options.profile.overflow_checks,
        package_flags: package_flags(&loaded, &options.profile),
        debug: options.debug || options.profile.debug,
        jobs: options.jobs,
        units: env_codegen_units(),
        forced_units: env_codegen_units().is_some(),
        ..Default::default()
    };
    if opts.can_link_library_code(&program)
        && let Some(precompiled) = &program.precompiled
    {
        let checking = carrot_codegen::uses_checking_allocator(&program);
        let code = library_code::Libraries { checked: &libraries, parsed: &parsed };
        let archives = code.archives(
            precompiled.layers.len(),
            checking,
            &sources,
            &opts,
            options.verbose,
            options.status.as_deref(),
        );
        if !archives.is_some_and(|a| a.layers.iter().any(|layer| layer.package == name)) && !options.diagnostics.quiet {
            eprintln!("note: no compiled code was kept for `{name}`: each program that uses it compiles what it needs");
        }
    } else if options.verbose {
        eprintln!("phase library code `{name}`: not made: this build's options compile it with each program (CL14)");
    }
    crate::progress::announce(options);

    if let Err(message) = libraries.export(name, &parsed, &sources, &program.build_inputs, &output) {
        eprintln!("error: cannot write {}: {message}", output.display());
        return Err(ExitCode::from(2));
    }
    if let Some((start, instant)) = start {
        let (code_phases, _) = timings::take_pending();
        timings::record_unit(timings::UnitTiming {
            target: package::source_path_text(target),
            name: name.to_string(),
            kind: "lib",
            cached: false,
            cache_kind: None,
            start,
            duration: instant.elapsed(),
            phases: phases.into_iter().chain(code_phases).collect(),
            generic_instances: timings::GenericInstancesSummary::default(),
        });
    }
    crate::progress::finish(options);
    forget_on_exit((loaded, files, parsed, sources, program, diags));
    Ok(())
}
