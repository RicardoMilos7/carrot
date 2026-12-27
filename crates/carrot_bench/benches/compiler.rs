//! Compiler benchmarks: `cargo bench -p carrot_bench`.
//!
//! Each generated input is measured through the four stages of the compiler: the lexer, the parser, name
//! resolution and type checking, and code generation. A case reports the median time per iteration and the
//! number of iterations the harness chose to fill its time target, so a slow run is not confused with a fast
//! machine. The parser case consumes a clone of the pre-lexed token stream, because the parser takes its tokens
//! by value; that copy is small next to parsing and does not hide a parser regression.
//!
//! The query cases measure the incremental path a language server takes (`spec/query.md`, QL5): `query/SIZE` is
//! one keystroke-sized edit inside a function body followed by a full analysis of a generated package, and
//! `query-cold/SIZE` is the first analysis of the same package. The package has one module per file for the
//! larger sizes, so the edit cannot be absorbed by a single small file.
//!
//! `ctlib/open` and `ctlib/verify` open the embedded `std.ctlib` and look up eight names (issue #1489, `spec/ctlib.md`).
//!
//! The `fmt/SIZE` cases format the generated program with `carrot fmt`'s formatter (issue #773), including the
//! check of its own output that every run does.
//!
//! `cargo bench -p carrot_bench -- --smoke` runs one small generated input through every stage, checks that it
//! compiles, and fails when a stage takes longer than a deliberately generous budget. That is the CI guard
//! against catastrophic regressions (a hang or an accidental quadratic pass). The smoke run also makes one
//! keystroke edit and asserts that exactly one body was checked again.
//!
//! `lint/std` times the built-in linter over the standard library (issue #783): one prepared checked `std` program
//! and the `carrot_lint` run over its modules. The smoke run also budgets the check and lint of `std`, so a slow
//! lint shows up in the benchmark numbers and in the CI budgets.
//!
//! A run can also be recorded and compared with a stored baseline: `--save FILE` writes the medians of this
//! run, and `--baseline FILE` compares this run with them and exits 1 when a case is more than `--threshold`
//! percent slower (default 25). CI runs both through `carrot_test_driver bench_regression`, with the baseline in a cache
//! keyed by the runner, the pinned toolchain, and `Cargo.lock` (issue #446).
//!
//! The `enum-sema/v50|v150|v400`, `enum-check/...`, and `enum-codegen/...` cases time the wide-enum inputs of
//! issue #1415 (`generate_wide_enum`): two enums with that many variants, derived glue, and a `match` binding a
//! payload in every arm. They run through `Db` (the input uses std types the empty-prelude cases cannot see), so
//! `enum-sema` is the query timings' resolve + body checks and `enum-check` its memory checks, std included as a
//! constant offset. Filter with `enum`.
//!
//! `cargo bench -p carrot_bench -- <filter>` measures only the cases whose name contains `filter`
//! (`lex`, `sema`, `large`, `query`, ...).

#[path = "cases/ctfe.rs"]
mod ctfe;

use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use carrot_bench::{
    Comparison, Generated, Measurement, check, check_memory, compare, emit, format, generate_package,
    generate_wide_enum, parse_baseline, parse_generated, render_baseline,
};
use carrot_diag::Diagnostics;
use carrot_query::{Db, Options};
use carrot_syntax::lexer;
use carrot_syntax::lexer::LexResult;
use carrot_syntax::parser;
use std::rc::Rc;

/// `(name, generated chunks)`. The chunk is the unit of the generator, not a line or a token, so these sizes
/// describe growth rather than an exact program size (`small` is about 600 lines, `large` about 9,600).
const SIZES: &[(&str, usize)] = &[("small", 8), ("medium", 32), ("large", 128)];

/// `(name, variants per enum)` for the wide-enum cases (issue #1415): `generate_wide_enum` builds two enums of
/// this many variants (one heap-recursive, one flat), each with a payload-binding `match` arm per variant.
const ENUM_SIZES: &[(&str, usize)] = &[("v50", 50), ("v150", 150), ("v400", 400)];

/// How long the harness keeps iterating a case before it reports the median.
const TARGET: Duration = Duration::from_millis(250);

/// How much slower a case may get before `--baseline` reports a regression, in percent. Hosted runners vary
/// enough that a tighter threshold is noise; it is a flag so a stable machine can tighten it.
const DEFAULT_THRESHOLD: u32 = 25;

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&raw) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("bench: {message}");
            print_usage();
            std::process::exit(2);
        }
    };
    if args.smoke {
        std::process::exit(smoke());
    }
    std::process::exit(run(&args));
}

fn print_usage() {
    println!(
        "\
usage: cargo bench -p carrot_bench [-- FILTER]
       cargo bench -p carrot_bench -- --smoke
       cargo bench -p carrot_bench -- [--save FILE] [--baseline FILE [--threshold PERCENT]] [FILTER]

  FILTER      measure only cases whose name contains FILTER
  --smoke     run one small generated input through every stage with generous time budgets (the CI guard)
  --save      write this run's medians to FILE in the baseline format (case<TAB>nanoseconds)
  --baseline  compare this run with FILE and exit 1 when a case is slower by more than the threshold
  --threshold how much slower a case may be before --baseline reports it, in percent (default 25)"
    );
}

struct Args {
    smoke: bool,
    save: Option<PathBuf>,
    baseline: Option<PathBuf>,
    threshold: u32,
    filter: Option<String>,
}

fn parse_args(raw: &[String]) -> Result<Args, String> {
    let mut args = Args { smoke: false, save: None, baseline: None, threshold: DEFAULT_THRESHOLD, filter: None };
    let mut threshold_given = false;
    let mut iter = raw.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_usage();
                std::process::exit(0);
            }
            // cargo appends `--bench` when it runs a benchmark target; it is not an option of this harness.
            "--bench" => {}
            "--smoke" => args.smoke = true,
            "--save" => args.save = Some(PathBuf::from(value(&mut iter, "--save")?)),
            "--baseline" => args.baseline = Some(PathBuf::from(value(&mut iter, "--baseline")?)),
            "--threshold" => {
                threshold_given = true;
                let text = value(&mut iter, "--threshold")?;
                args.threshold =
                    text.parse().map_err(|_| format!("--threshold: '{text}' is not a whole percentage"))?;
            }
            other if other.starts_with('-') => return Err(format!("unknown option: {other}")),
            other => {
                if let Some(filter) = &args.filter {
                    return Err(format!("two filters: '{filter}' and '{other}'"));
                }
                args.filter = Some(other.to_string());
            }
        }
    }
    if args.smoke && (args.save.is_some() || args.baseline.is_some() || args.filter.is_some() || threshold_given) {
        return Err("--smoke does not take --save, --baseline, --threshold, or a filter".to_string());
    }
    Ok(args)
}

fn value<'a>(iter: &mut impl Iterator<Item = &'a String>, option: &str) -> Result<&'a str, String> {
    iter.next().map(String::as_str).ok_or_else(|| format!("{option} needs a value"))
}

fn run(args: &Args) -> i32 {
    let measurements = measure(args.filter.as_deref());
    if let Some(path) = &args.save
        && let Err(error) = std::fs::write(path, render_baseline(&measurements))
    {
        eprintln!("bench: cannot write {}: {error}", path.display());
        return 2;
    }
    if let Some(path) = &args.baseline {
        return compare_with_baseline(path, &measurements, args.threshold);
    }
    0
}

fn measure(filter: Option<&str>) -> Vec<Measurement> {
    println!("carrot compiler benchmarks (median per iteration)");
    println!("parse includes a clone of the pre-lexed token stream; code generation is the debug profile");
    println!();
    let mut measurements = Vec::new();
    for &(size, units) in SIZES {
        let generated = parse_generated(units);
        assert_no_errors(&generated);

        if enabled(filter, "lex", size) {
            let stats = run_iterations(
                || {
                    let mut diags = Diagnostics::default();
                    let lexed = lexer::lex(generated.file, &generated.text, &mut diags);
                    black_box(lexed.tokens.len());
                },
                3,
                500,
            );
            report("lex", size, stats);
            measurements.push(measurement("lex", size, stats.median));
        }

        if enabled(filter, "parse", size) {
            let tokens = &generated.tokens;
            let truncated = generated.truncated;
            let file = generated.file;
            let stats = run_iterations(
                || {
                    let mut diags = Diagnostics::default();
                    let ast = parser::parse_file(file, LexResult { tokens: tokens.clone(), truncated }, &mut diags);
                    black_box(ast.items.len());
                },
                3,
                300,
            );
            report("parse", size, stats);
            measurements.push(measurement("parse", size, stats.median));
        }

        if enabled(filter, "fmt", size) {
            let stats = run_iterations(
                || {
                    black_box(format(&generated.text).len());
                },
                2,
                200,
            );
            report("fmt", size, stats);
            measurements.push(measurement("fmt", size, stats.median));
        }

        if enabled(filter, "sema", size) {
            let stats = run_iterations(
                || {
                    let (program, diags) = check(&generated);
                    assert!(
                        !diags.has_errors(),
                        "sema reported errors in the benchmark input:\n{}",
                        diags.render(&generated.sources)
                    );
                    black_box(program.functions.len());
                },
                2,
                100,
            );
            report("sema", size, stats);
            measurements.push(measurement("sema", size, stats.median));
        }

        if enabled(filter, "codegen", size) {
            let (mut program, diags) = check(&generated);
            assert!(
                !diags.has_errors(),
                "sema reported errors in the benchmark input:\n{}",
                diags.render(&generated.sources)
            );
            let memory = check_memory(&mut program);
            assert!(!memory.has_errors(), "the memory checks reported errors in the benchmark input");
            let object = temp_object_path();
            let stats = run_iterations(
                || {
                    emit(&program, &generated.sources, &object).expect("code generation failed");
                },
                3,
                8,
            );
            let _ = std::fs::remove_file(&object);
            report("codegen", size, stats);
            measurements.push(measurement("codegen", size, stats.median));
        }

        if enabled(filter, "query-declaration", size) {
            // Adding/removing at the front renumbers all the function slots, including the direct calls.
            // Unlike the keystroke benchmark below this must cross a declaration fingerprint change each time.
            let mut plain = String::from("fn f0(x: i32): i32 { x + 1 }\n");
            for i in 1..units {
                plain.push_str(&format!("fn f{i}(x: i32): i32 {{ f{}(x) + 1 }}\n", i - 1));
            }
            plain.push_str("fn main() {}\n");
            let added = format!("fn marker(): i32 {{ 1 }}\n{plain}");
            let mut db = Db::from_files(&[("main.ct", &plain)], Options::default()).expect("the fixture opens");
            let initial = db.analyze().expect("the initial fixture analyzes");
            assert!(initial.diagnostics.is_empty(), "{}", initial.diagnostics.render(db.sources()));
            let mut toggle = false;
            let stats = run_iterations(
                || {
                    toggle = !toggle;
                    db.set_file("main.ct", if toggle { &added } else { &plain });
                    let answer = db.analyze().expect("a declaration edit analyzes");
                    assert!(answer.diagnostics.is_empty(), "{}", answer.diagnostics.render(db.sources()));
                    // Whether the marker itself was saved is an implementation detail; no shifted caller needs checking.
                    assert!(db.stats().bodies_checked.iter().all(|n| n == "main.marker"), "{:?}", db.stats());
                    black_box(answer.revision);
                },
                2,
                500,
            );
            report("query-declaration", size, stats);
            measurements.push(measurement("query-declaration", size, stats.median));
        }

        let want_cold = enabled(filter, "query-cold", size);
        let want_edit = enabled(filter, "query", size);
        if want_cold || want_edit {
            let package = generate_package(package_files(size), units.min(QUERY_CHUNKS));
            let pairs: Vec<(&str, &str)> = package.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
            let mut db = Db::from_files(&pairs, Options::default()).expect("the generated package opens");
            if want_cold {
                let cold = time(|| {
                    let analysis = db.analyze().expect("the generated package analyzes");
                    assert!(
                        analysis.diagnostics.is_empty(),
                        "the generated package has diagnostics:\n{}",
                        analysis.diagnostics.render(db.sources())
                    );
                    black_box(analysis.revision);
                });
                println!(
                    "{:<18} {:>12}          (one analysis from scratch)",
                    format!("query-cold/{size}"),
                    format_duration(cold)
                );
                measurements.push(measurement("query-cold", size, cold));
            }
            if want_edit {
                // A keystroke inside one function body of a module: an extra space in an assignment.
                let (path, text) = &package[package.len() - 1];
                let edited = text.replacen("total = total + v.total()", "total = total +  v.total()", 1);
                assert_ne!(&edited, text, "the keystroke edit changed nothing");
                let mut toggled = false;
                let stats = run_iterations(
                    || {
                        toggled = !toggled;
                        db.set_file(path, if toggled { &edited } else { text });
                        let analysis = db.analyze().expect("an edited package analyzes");
                        assert!(
                            analysis.diagnostics.is_empty(),
                            "the keystroke edit broke the package:\n{}",
                            analysis.diagnostics.render(db.sources())
                        );
                        black_box(analysis.revision);
                    },
                    2,
                    500,
                );
                report("query", size, stats);
                measurements.push(measurement("query", size, stats.median));
                let checked: Vec<&str> = db
                    .stats()
                    .bodies_checked
                    .iter()
                    .map(String::as_str)
                    .filter(|name| !name.starts_with("std."))
                    .collect();
                println!("  query/{size}: {} body checked per keystroke ({})", checked.len(), checked.join(", "));
            }
        }
    }
    // No parsing or setup in the reported CTFE phase. Also report whole-query time so a
    // faster interpreter phase isn't mistaken for a proportional end-to-end gain.
    if enabled(filter, "query-ctfe", "forward-closure") || enabled(filter, "query-ctfe-eval", "forward-closure") {
        let (cold, edits) = ctfe::sample_edits();
        println!(
            "  first analysis: {} total, {} CTFE; whole-root cache hits on edits: {:?}",
            format_duration(cold.wall),
            format_duration(cold.eval),
            edits.iter().map(|s| s.hits).collect::<Vec<_>>(),
        );
        for (stage, mut values) in [
            ("query-ctfe", edits.iter().map(|s| s.wall).collect::<Vec<_>>()),
            ("query-ctfe-eval", edits.iter().map(|s| s.eval).collect()),
        ] {
            if enabled(filter, stage, "forward-closure") {
                values.sort_unstable();
                let median = values[values.len() / 2];
                println!("{stage}/forward-closure: {} per edit (n={})", format_duration(median), values.len());
                measurements.push(measurement(stage, "forward-closure", median));
            }
        }
    }

    for &(size, variants) in ENUM_SIZES {
        // The wide-enum input uses `Option` and `List`, which the empty-prelude `check` above cannot see, so
        // these cases run a fresh `Db` analysis (std included, a constant offset across sizes; the `std/check`
        // case below measures that offset) and report its per-phase timings: `enum-sema` is resolve +
        // body checking, `enum-check` is the memory checks.
        let want_front = enabled(filter, "enum-sema", size)
            || enabled(filter, "enum-check", size)
            || enabled(filter, "enum-codegen", size);
        if want_front {
            let text = generate_wide_enum(variants);
            let mut parse_samples = Vec::new();
            let mut sema_samples = Vec::new();
            let mut check_samples = Vec::new();
            let mut program_and_sources = None;
            for _ in 0..3 {
                let mut db =
                    Db::from_files(&[("main.ct", text.as_str())], Options { no_cache: true, ..Options::default() })
                        .expect("the wide-enum input opens");
                let analysis = db.analyze().expect("the wide-enum input analyzes");
                assert!(
                    analysis.diagnostics.is_empty(),
                    "the wide-enum input has diagnostics:\n{}",
                    analysis.diagnostics.render(db.sources())
                );
                let timings = db.stats().timings;
                parse_samples.push(timings.parse);
                sema_samples.push(timings.resolve + timings.check_bodies);
                check_samples.push(timings.memory_checks);
                if enabled(filter, "enum-codegen", size) {
                    let program = analysis.program.expect("a clean analysis hands out its program");
                    program_and_sources = Some((program, db));
                }
            }
            let report_phase = |stage: &str, samples: &mut Vec<Duration>, measurements: &mut Vec<Measurement>| {
                samples.sort_unstable();
                let median = samples[samples.len() / 2];
                println!(
                    "{:<18} {:>12}/iter  (n={}, median)",
                    format!("{stage}/{size}"),
                    format_duration(median),
                    samples.len()
                );
                measurements.push(measurement(stage, size, median));
            };
            if enabled(filter, "enum-sema", size) {
                report_phase("enum-sema", &mut sema_samples, &mut measurements);
            }
            if enabled(filter, "enum-check", size) {
                report_phase("enum-check", &mut check_samples, &mut measurements);
            }
            let _ = parse_samples;
            if enabled(filter, "enum-codegen", size) {
                let (program, db) = program_and_sources.expect("the codegen case kept its program");
                let object = temp_object_path();
                let stats = run_iterations(
                    || {
                        emit(&program, db.sources(), &object).expect("code generation failed");
                    },
                    3,
                    8,
                );
                let _ = std::fs::remove_file(&object);
                report("enum-codegen", size, stats);
                measurements.push(measurement("enum-codegen", size, stats.median));
            }
        }
    }

    // `std.ctlib` (spec/ctlib.md): opening the library and finding the modules that declare the names a program uses.
    // `open` is what every compiler run does with its embedded copy; `verify` checks every byte too, as for a file.
    for (case, verify) in [("open", false), ("verify", true)] {
        if enabled(filter, "ctlib", case) {
            let bytes = carrot_query::package::std_library().bytes();
            let stats = run_iterations(
                || {
                    let library = carrot_ctlib::Library::open_with(black_box(bytes), verify).expect("std.ctlib opens");
                    for name in ["List", "Map", "Option", "Result", "Range", "Iterator", "Shared", "Mutex"] {
                        assert!(library.lookup(name).next().is_some(), "std declares `{name}`");
                    }
                },
                20,
                2_000,
            );
            report("ctlib", case, stats);
            measurements.push(measurement("ctlib", case, stats.median));
        }
    }

    if enabled(filter, "std", "check") {
        let stats = run_iterations(
            || {
                let mut db =
                    Db::from_files(&[("main.ct", "fn main() {}\n")], Options { no_cache: true, ..Options::default() })
                        .expect("the std check program opens");
                let analysis = db.analyze().expect("the std check program analyzes");
                assert!(
                    analysis.diagnostics.is_empty(),
                    "std check reported diagnostics:\n{}",
                    analysis.diagnostics.render(db.sources())
                );
                black_box(analysis.program.as_ref().map_or(0, |p| p.functions.len()));
            },
            3,
            15,
        );
        report("std", "check", stats);
        measurements.push(measurement("std", "check", stats.median));
    }

    if enabled(filter, "lint", "std") {
        // Lint the standard library's own package from disk (issue #783), with the front end prepared once so the
        // measurement is the linter's work over the standard library and not the check that precedes it. The
        // standard library declares no `main`; `EntryMode::Lint` checks its tests as the driver's `carrot lint std`
        // does (`spec/lint.md`, LN1).
        let std_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std");
        let mut db =
            Db::open(&std_dir, Options { mode: carrot_query::EntryMode::Lint, no_cache: true, ..Options::default() })
                .expect("the standard library package opens");
        let analysis = db.analyze().expect("the standard library package analyzes");
        assert!(
            analysis.diagnostics.is_empty(),
            "the standard library package has diagnostics:\n{}",
            analysis.diagnostics.render(db.sources())
        );
        let packages = db.packages();
        let entry = packages.iter().position(|p| p.is_entry).expect("an entry package");
        let root_file = packages[entry].root_file.clone();
        let modules: Vec<(String, Vec<String>, bool)> = db
            .modules()
            .into_iter()
            .filter(|m| m.package == entry)
            .map(|m| {
                let root = root_file.as_deref() == Some(m.path.as_str());
                (m.path, m.module, root)
            })
            .collect();
        let parsed: Vec<(String, Vec<String>, bool, Rc<carrot_query::Parsed>)> = modules
            .into_iter()
            .map(|(path, module, root)| {
                let tree = db.syntax(&path).expect("a module of the standard library parses");
                assert!(tree.diags.is_empty(), "standard library module {path} has syntax diagnostics");
                (path, module, root, tree)
            })
            .collect();
        let program = analysis.program.as_ref().expect("the standard library checks cleanly");
        let config = carrot_lint::Config::default();
        let files: Vec<carrot_lint::Source<'_>> = parsed
            .iter()
            .map(|(path, module, root, tree)| {
                let file = db.file_id(path).expect("a module file has an id");
                carrot_lint::Source { file, module, ast: &tree.ast, is_root: *root }
            })
            .collect();
        let input = carrot_lint::Input { sources: db.sources(), files, program, config: &config };
        let stats = run_iterations(
            || {
                let diags = carrot_lint::run(&input);
                assert!(
                    diags.is_empty(),
                    "the standard library lint reported diagnostics:\n{}",
                    diags.render(db.sources())
                );
                black_box(diags.len());
            },
            1,
            4,
        );
        report("lint", "std", stats);
        measurements.push(measurement("lint", "std", stats.median));
    }

    measurements
}

/// How many files the generated package for a size has: the larger inputs are split over modules, so one edit
/// touches a small part of the package.
fn package_files(size: &str) -> usize {
    match size {
        "large" => 4,
        "medium" => 2,
        _ => 1,
    }
}

/// The most chunks each module of a query package holds. The checker stops at 6000 functions, types, and
/// generic instances (`carrot_sema::instances`, MAX_ITEMS), and the standard library spends part of that budget,
/// so the query packages stay below the limit while still being large enough that rechecking them all would show.
const QUERY_CHUNKS: usize = 32;

fn measurement(stage: &str, size: &str, median: Duration) -> Measurement {
    Measurement { case: format!("{stage}/{size}"), median }
}

/// Reads a stored baseline, compares this run with it, and returns 1 when a case is over the threshold so a
/// caller (a developer, or `carrot_test_driver bench_regression`) can decide whether that fails the run.
fn compare_with_baseline(path: &Path, current: &[Measurement], threshold: u32) -> i32 {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("bench: cannot read baseline {}: {error}", path.display());
            return 2;
        }
    };
    let baseline = match parse_baseline(&text) {
        Ok(baseline) => baseline,
        Err(message) => {
            eprintln!("bench: {} is not a baseline: {message}", path.display());
            return 2;
        }
    };
    let comparison = compare(&baseline, current, threshold);
    print_comparison(path, &comparison, threshold);
    if comparison.regression_count() > 0 { 1 } else { 0 }
}

fn print_comparison(path: &Path, comparison: &Comparison, threshold: u32) {
    println!();
    println!(
        "baseline: {} ({} cases, threshold {threshold}%)",
        path.display(),
        comparison.changes.len() + comparison.missing.len()
    );
    println!("{:<18} {:>12} {:>12} {:>9}  verdict", "case", "baseline", "current", "change");
    for change in &comparison.changes {
        let percent = change.ratio_percent - 100.0;
        let verdict = if change.regressed {
            "REGRESSION"
        } else if percent <= -(f64::from(threshold)) {
            "faster"
        } else {
            "ok"
        };
        println!(
            "{:<18} {:>12} {:>12} {:>+8.1}%  {verdict}",
            change.case,
            format_duration(change.baseline),
            format_duration(change.current),
            percent
        );
    }
    if !comparison.missing.is_empty() {
        println!("not measured: {}", comparison.missing.join(", "));
    }
    if !comparison.new.is_empty() {
        println!("new (no baseline entry): {}", comparison.new.join(", "));
    }
    let regressions = comparison.regression_count();
    if regressions == 0 {
        println!(
            "bench check: every compared case is within {threshold}% of the baseline ({} compared)",
            comparison.changes.len()
        );
    } else {
        println!("bench check: {regressions} case(s) over the {threshold}% threshold:");
        for change in comparison.changes.iter().filter(|change| change.regressed) {
            println!(
                "  {} {} -> {} ({:+.1}%)",
                change.case,
                format_duration(change.baseline),
                format_duration(change.current),
                change.ratio_percent - 100.0
            );
        }
    }
}

/// Lexes, parses, checks, and emits one small program and enforces a time budget per stage. The budgets are
/// wide on purpose: they catch a hang or a change from linear to quadratic, not a ten-percent drift.
fn smoke() -> i32 {
    const SMOKE_UNITS: usize = 16;
    let generated = parse_generated(SMOKE_UNITS);
    let mut failures = 0;

    let lex_time = time(|| {
        let mut diags = Diagnostics::default();
        let lexed = lexer::lex(generated.file, &generated.text, &mut diags);
        assert!(!diags.has_errors(), "lexing the benchmark input reported errors");
        black_box(lexed.tokens.len());
    });

    let parse_time = time(|| {
        let mut diags = Diagnostics::default();
        let ast = parser::parse_file(
            generated.file,
            LexResult { tokens: generated.tokens.clone(), truncated: generated.truncated },
            &mut diags,
        );
        assert!(!diags.has_errors(), "parsing the benchmark input reported errors");
        black_box(ast.items.len());
    });

    let fmt_time = time(|| {
        black_box(format(&generated.text).len());
    });

    let (mut program, sema_diags) = check(&generated);
    assert!(
        !sema_diags.has_errors(),
        "sema reported errors in the benchmark input:\n{}",
        sema_diags.render(&generated.sources)
    );
    let sema_time = time(|| {
        let (program, diags) = check(&generated);
        assert!(
            !diags.has_errors(),
            "sema reported errors in the benchmark input:\n{}",
            diags.render(&generated.sources)
        );
        black_box(program.functions.len());
    });
    let memory = check_memory(&mut program);
    assert!(!memory.has_errors(), "the memory checks reported errors in the benchmark input");

    let object = temp_object_path();
    let codegen_time = time(|| {
        emit(&program, &generated.sources, &object).expect("code generation failed");
    });
    let _ = std::fs::remove_file(&object);

    // The incremental path a language server takes: one cold analysis, then one keystroke, which must recheck
    // exactly the body it touched.
    let package = generate_package(2, SMOKE_UNITS);
    let pairs: Vec<(&str, &str)> = package.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
    let mut db = Db::from_files(&pairs, Options::default()).expect("the smoke package opens");
    let query_cold_time = time(|| {
        let analysis = db.analyze().expect("the smoke package analyzes");
        assert!(
            analysis.diagnostics.is_empty(),
            "the smoke package has diagnostics:\n{}",
            analysis.diagnostics.render(db.sources())
        );
    });
    let (path, text) = &package[1];
    let edited = text.replacen("total = total + v.total()", "total = total +  v.total()", 1);
    assert_ne!(&edited, text, "the keystroke edit changed nothing");
    db.set_file(path, &edited);
    let analysis = db.analyze().expect("the edited smoke package analyzes");
    assert!(
        analysis.diagnostics.is_empty(),
        "the keystroke edit broke the smoke package:\n{}",
        analysis.diagnostics.render(db.sources())
    );
    let rechecked: Vec<String> =
        db.stats().bodies_checked.iter().filter(|name| !name.starts_with("std.")).cloned().collect();
    assert_eq!(rechecked.len(), 1, "a keystroke rechecked {rechecked:?}, not one body");
    let query_edit_time = time(|| {
        db.set_file(path, text);
        db.analyze().expect("the reverted smoke package analyzes");
    });

    let std_check_time = time(|| {
        let mut db = Db::from_files(&[("main.ct", "fn main() {}\n")], Options { no_cache: true, ..Options::default() })
            .expect("the std smoke program opens");
        let analysis = db.analyze().expect("the std smoke program analyzes");
        assert!(
            analysis.diagnostics.is_empty(),
            "std smoke reported diagnostics:\n{}",
            analysis.diagnostics.render(db.sources())
        );
        black_box(analysis.program.as_ref().map_or(0, |p| p.functions.len()));
    });

    let std_lint_time = time(|| {
        let count = lint_std();
        black_box(count);
    });

    println!("bench smoke: {SMOKE_UNITS} generated chunks");
    // The measured times on the reference machine are ~0.3 ms, 2 ms, 1 ms, and 45 ms. These budgets are
    // hundreds of times those, so a slow or busy runner passes and only a hang or an accidental quadratic
    // pass fails (the `--baseline` comparison is the tighter check; issue #446).
    for (stage, elapsed, budget) in [
        ("lex", lex_time, Duration::from_secs(1)),
        ("parse", parse_time, Duration::from_secs(1)),
        ("fmt", fmt_time, Duration::from_secs(2)),
        ("sema", sema_time, Duration::from_secs(2)),
        ("codegen", codegen_time, Duration::from_secs(10)),
        ("query-cold", query_cold_time, Duration::from_secs(30)),
        ("query-edit", query_edit_time, Duration::from_secs(5)),
        ("std-check", std_check_time, Duration::from_secs(30)),
        ("std-lint", std_lint_time, Duration::from_secs(30)),
    ] {
        let verdict = if elapsed <= budget { "ok" } else { "OVER BUDGET" };
        println!("  {stage:<8} {:>10} (budget {:>6}) {verdict}", format_duration(elapsed), format_duration(budget));
        if elapsed > budget {
            failures += 1;
        }
    }
    if failures == 0 {
        println!("bench smoke: every stage finished within its budget");
        0
    } else {
        eprintln!("bench smoke: {failures} stage(s) exceeded their budget");
        1
    }
}

/// Checks and lints the standard library's package from disk, returning the number of lint diagnostics (zero).
/// `lint/std` prepares the checked package once; this helper runs the whole path in `--smoke`, where its budget
/// catches a slow standard-library lint.
fn lint_std() -> usize {
    let std_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std");
    let mut db =
        Db::open(&std_dir, Options { mode: carrot_query::EntryMode::Lint, no_cache: true, ..Options::default() })
            .expect("the standard library package opens");
    let analysis = db.analyze().expect("the standard library package analyzes");
    assert!(
        analysis.diagnostics.is_empty(),
        "the standard library package has diagnostics:\n{}",
        analysis.diagnostics.render(db.sources())
    );
    let packages = db.packages();
    let entry = packages.iter().position(|p| p.is_entry).expect("an entry package");
    let root_file = packages[entry].root_file.clone();
    let modules: Vec<(String, Vec<String>, bool)> = db
        .modules()
        .into_iter()
        .filter(|m| m.package == entry)
        .map(|m| {
            let root = root_file.as_deref() == Some(m.path.as_str());
            (m.path, m.module, root)
        })
        .collect();
    let parsed: Vec<(String, Vec<String>, bool, Rc<carrot_query::Parsed>)> = modules
        .into_iter()
        .map(|(path, module, root)| {
            let tree = db.syntax(&path).expect("a module of the standard library parses");
            assert!(tree.diags.is_empty(), "standard library module {path} has syntax diagnostics");
            (path, module, root, tree)
        })
        .collect();
    let program = analysis.program.as_ref().expect("the standard library checks cleanly");
    let config = carrot_lint::Config::default();
    let files: Vec<carrot_lint::Source<'_>> = parsed
        .iter()
        .map(|(path, module, root, tree)| {
            let file = db.file_id(path).expect("a module file has an id");
            carrot_lint::Source { file, module, ast: &tree.ast, is_root: *root }
        })
        .collect();
    let input = carrot_lint::Input { sources: db.sources(), files, program, config: &config };
    let diags = carrot_lint::run(&input);
    assert!(diags.is_empty(), "the standard library lint reported diagnostics:\n{}", diags.render(db.sources()));
    diags.len()
}

/// The benchmark input is generated, so a diagnostic means the generator is broken (the conformance suite is
/// what tests the compiler's diagnostics).
fn assert_no_errors(generated: &Generated) {
    let (_, diags) = check(generated);
    assert!(!diags.has_errors(), "sema reported errors in the benchmark input:\n{}", diags.render(&generated.sources));
}

fn enabled(filter: Option<&str>, stage: &str, size: &str) -> bool {
    match filter {
        Some(filter) => format!("{stage}/{size}").contains(filter),
        None => true,
    }
}

/// Runs a warm-up, then chooses an iteration count that fills [`TARGET`], and reports the median sample.
fn run_iterations(mut run_once: impl FnMut(), min_iters: u32, max_iters: u32) -> Stats {
    // A warm-up keeps allocator and LLVM cold-start costs out of the iteration count.
    run_once();
    let start = Instant::now();
    run_once();
    let first = start.elapsed();
    let estimate = (TARGET.as_nanos() / first.as_nanos().max(1)).min(u32::MAX as u128) as u32;
    let iters = estimate.clamp(min_iters, max_iters);
    let mut samples = Vec::with_capacity(iters as usize);
    for _ in 0..iters {
        let start = Instant::now();
        run_once();
        samples.push(start.elapsed());
    }
    samples.sort_unstable();
    Stats { median: samples[samples.len() / 2], iters }
}

#[derive(Clone, Copy)]
struct Stats {
    median: Duration,
    iters: u32,
}

fn time(run_once: impl FnOnce()) -> Duration {
    let start = Instant::now();
    run_once();
    start.elapsed()
}

fn report(stage: &str, size: &str, stats: Stats) {
    let name = format!("{stage}/{size}");
    println!("{name:<18} {:>12}/iter  (n={})", format_duration(stats.median), stats.iters);
}

fn format_duration(elapsed: Duration) -> String {
    let ns = elapsed.as_nanos() as f64;
    if ns < 1_000.0 {
        format!("{ns:.0} ns")
    } else if ns < 1_000_000.0 {
        format!("{:.3} us", ns / 1_000.0)
    } else if ns < 1_000_000_000.0 {
        format!("{:.3} ms", ns / 1_000_000.0)
    } else {
        format!("{:.3} s", ns / 1_000_000_000.0)
    }
}

fn temp_object_path() -> PathBuf {
    std::env::temp_dir().join(format!("carrot-bench-{}.o", std::process::id()))
}
