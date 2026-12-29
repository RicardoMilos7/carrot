//! Compile-failure tests as a public package-author tool (issue #1912).
//!
//! Discovers offline `.ct` consumer fixtures under `<package>/tests/compile_fail/` and compiles each
//! independently against the package, asserting stable diagnostic codes and source spans (`//~ E0100`
//! or `//~ E0100:col_start..col_end`) rather than unstable compiler prose. Unexpected compilation success
//! on a compile-fail fixture is surfaced distinctly as `FixtureOutcome::UnexpectedSuccess`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::{CompileOptions, DiagnosticOptions, EntryMode};

/// One expected diagnostic declared inline on a line via `//~ E0100` or `//~ E0100:5..12`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Expectation {
    pub(crate) line: u32,
    pub(crate) code: String,
    pub(crate) col_range: Option<(u32, u32)>,
}

/// One actual diagnostic observed from compiling a fixture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ObservedDiag {
    pub(crate) line: u32,
    pub(crate) col_start: u32,
    pub(crate) col_end: u32,
    pub(crate) code: String,
    pub(crate) message: String,
}

/// Evaluation result for a single compile-fail fixture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FixtureOutcome {
    /// Valid snippet compiled cleanly, or invalid snippet produced all expected codes and spans.
    Passed,
    /// Fixture declared `//~` expectations but compiled with zero errors (surfaced separately).
    UnexpectedSuccess { expected: Vec<Expectation> },
    /// Expected and actual diagnostics did not match.
    Mismatch { missing: Vec<Expectation>, unexpected: Vec<ObservedDiag> },
}

/// Parses inline `//~ CODE` or `//~ CODE:col_start..col_end` markers from a fixture source string.
pub(crate) fn parse_expectations(source: &str) -> Vec<Expectation> {
    let mut out = Vec::new();
    for (idx, line) in source.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if let Some((_, marker)) = line.split_once("//~") {
            for token in marker.split_whitespace() {
                if let Some((code, range)) = token.split_once(':') {
                    if let Some((lo_s, hi_s)) = range.split_once("..")
                        && let (Ok(lo), Ok(hi)) = (lo_s.parse::<u32>(), hi_s.parse::<u32>())
                    {
                        out.push(Expectation { line: line_no, code: code.to_string(), col_range: Some((lo, hi)) });
                        continue;
                    }
                    out.push(Expectation { line: line_no, code: code.to_string(), col_range: None });
                } else if token.starts_with('E') || token.starts_with('L') {
                    out.push(Expectation { line: line_no, code: token.to_string(), col_range: None });
                }
            }
        }
    }
    out
}

/// Matches expected diagnostics against observed diagnostics by stable code and source line/span.
pub(crate) fn verify_expectations(expected: &[Expectation], observed: &[ObservedDiag]) -> FixtureOutcome {
    if !expected.is_empty() && observed.is_empty() {
        return FixtureOutcome::UnexpectedSuccess { expected: expected.to_vec() };
    }
    let mut used = vec![false; observed.len()];
    let mut missing = Vec::new();
    for exp in expected {
        let found = observed.iter().enumerate().position(|(i, obs)| {
            if used[i] || obs.code != exp.code || obs.line != exp.line {
                return false;
            }
            match exp.col_range {
                Some((lo, hi)) => obs.col_start == lo && obs.col_end == hi,
                None => true,
            }
        });
        match found {
            Some(i) => used[i] = true,
            None => missing.push(exp.clone()),
        }
    }
    let unexpected: Vec<ObservedDiag> =
        observed.iter().enumerate().filter(|(i, _)| !used[*i]).map(|(_, o)| o.clone()).collect();
    if missing.is_empty() && unexpected.is_empty() {
        FixtureOutcome::Passed
    } else {
        FixtureOutcome::Mismatch { missing, unexpected }
    }
}

/// Discovers `.ct` compile-fail fixtures in deterministic order under `dir`.
pub(crate) fn discover_fixtures(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("ct") {
                files.push(p);
            }
        }
    }
    files.sort();
    files
}

/// Checks a single `.ct` fixture independently and evaluates its `//~` expectations.
pub(crate) fn check_fixture(fixture: &Path) -> Result<FixtureOutcome, String> {
    let source = std::fs::read_to_string(fixture).map_err(|e| format!("cannot read `{}`: {e}", fixture.display()))?;
    let expected = parse_expectations(&source);
    let diag_opts = DiagnosticOptions {
        format: carrot_diag::DiagnosticFormat::Short,
        color: crate::ColorChoice::Never,
        width: None,
        error_limit: None,
        quiet: true,
    };
    let options = CompileOptions {
        profile: crate::profile::Profile::dev(),
        debug: false,
        profile_alloc: false,
        profile_cpu: false,
        strip: false,
        lto: false,
        pgo_generate: false,
        pgo_use: None,
        emit_ir: None,
        emit: None,
        check_only: true,
        entry_append: None,
        incremental: false,
        link_libs: &[],
        mode: EntryMode::Build,
        diagnostics: &diag_opts,
        const_steps: None,
        instantiation_depth: None,
        emit_deps: None,
        report_clean: false,
        run_build_scripts: false,
        locked: false,
        features: Default::default(),
        offline: true,
        jobs: 1,
        sanitize: Default::default(),
        fuzz_target: None,
        verbose: false,
        status: None,
    };
    let front = crate::front_end_bin(fixture, &options, &crate::SourceOverrides::new(), None)
        .map_err(|_| format!("failed to run front end on `{}`", fixture.display()))?;
    let mut observed = Vec::new();
    for d in front.diags.iter() {
        if d.severity != carrot_diag::Severity::Error {
            continue;
        }
        let sf = front.sources.get(d.span.file);
        let start = sf.position(d.span.lo);
        let end = sf.position(d.span.hi);
        observed.push(ObservedDiag {
            line: start.line,
            col_start: start.column,
            col_end: end.column,
            code: d.code.0.to_string(),
            message: d.message.clone(),
        });
    }
    Ok(verify_expectations(&expected, &observed))
}

/// Runs all compile-fail fixtures under `<target>/tests/compile_fail` (or `<target>` directly if it has `.ct` files).
pub(crate) fn run(target: &Path) -> ExitCode {
    let dir = if target.join("tests/compile_fail").is_dir() {
        target.join("tests/compile_fail")
    } else {
        target.to_path_buf()
    };
    let fixtures = discover_fixtures(&dir);
    if fixtures.is_empty() {
        eprintln!("compile-fail: no `.ct` fixtures found in `{}`", dir.display());
        return ExitCode::SUCCESS;
    }
    let mut passed = 0usize;
    let mut failed = 0usize;
    for fixture in &fixtures {
        let name = fixture.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        match check_fixture(fixture) {
            Ok(FixtureOutcome::Passed) => {
                println!("ok   {name}");
                passed += 1;
            }
            Ok(FixtureOutcome::UnexpectedSuccess { expected }) => {
                eprintln!("FAIL {name}: unexpected compilation success (expected {} error(s))", expected.len());
                failed += 1;
            }
            Ok(FixtureOutcome::Mismatch { missing, unexpected }) => {
                eprintln!(
                    "FAIL {name}: diagnostic mismatch (missing={}, unexpected={})",
                    missing.len(),
                    unexpected.len()
                );
                failed += 1;
            }
            Err(e) => {
                eprintln!("FAIL {name}: {e}");
                failed += 1;
            }
        }
    }
    println!("compile-fail result: {passed} passed, {failed} failed");
    if failed == 0 { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_rejects_two_invalid_snippets_and_surfaces_unexpected_success() {
        let dir = crate::TempDir::new().expect("tempdir");
        let valid = dir.path.join("01_valid.ct");
        let bad_type = dir.path.join("02_type_mismatch.ct");
        let bad_move = dir.path.join("03_use_after_move.ct");
        let unexpected_ok = dir.path.join("04_unexpected_success.ct");

        std::fs::write(&valid, "fn main() {\n    let x: i32 = 42\n    let _ = x\n}\n").unwrap();
        std::fs::write(&bad_type, "fn main() {\n    let x: i32 = \"hello\" //~ E0003\n    let _ = x\n}\n").unwrap();
        std::fs::write(
            &bad_move,
            "fn consume(s: String) {}\nfn main() {\n    let s = String.from(\"hi\")\n    consume(s)\n    consume(s) //~ E0100\n}\n",
        )
        .unwrap();
        std::fs::write(&unexpected_ok, "fn main() {\n    let x: i32 = 1 //~ E0003\n    let _ = x\n}\n").unwrap();

        assert_eq!(check_fixture(&valid).unwrap(), FixtureOutcome::Passed);
        assert_eq!(check_fixture(&bad_type).unwrap(), FixtureOutcome::Passed);
        assert_eq!(check_fixture(&bad_move).unwrap(), FixtureOutcome::Passed);
        assert!(matches!(check_fixture(&unexpected_ok).unwrap(), FixtureOutcome::UnexpectedSuccess { .. }));
    }
}
