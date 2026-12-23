//! Black-box tests for package-defined lints through `carrot lint` (`spec/lint.md`, LN45-LN53).
//!
//! Each test writes a small package into a fresh temporary directory and runs the compiled `carrot` binary. The
//! fixture scripts use `std.lint`; the tests cover the reflection model, typed types, unsafe sites, levels,
//! suppressions, the dependency grant, and failure paths.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let count = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let path =
            std::env::temp_dir().join(format!("carrot-custom-lint-{name}-{}-{count}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a temporary directory is created");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("a fixture directory is created");
    }
    std::fs::write(path, text).expect("a fixture file is written");
}

fn manifest(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n")
}

fn carrot(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carrot"))
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("CARROT_INCREMENTAL", "0")
        .env_remove("CARROT_TARGET_DIR")
        .output()
        .expect("the carrot binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Makes a diagnostic's absolute temporary paths stable for a golden comparison. The compiler may print the
/// directory resolved (`/private/var` on macOS, the long form of a Windows short name), so that spelling goes
/// first.
fn normalize(dir: &Path, text: &str) -> String {
    let slashed = |path: &Path| path.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string();
    let resolved = std::fs::canonicalize(dir).expect("the package directory exists");
    text.replace('\\', "/").replace(&slashed(&resolved), "<pkg>").replace(&slashed(dir), "<pkg>")
}

fn lint(dir: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["lint", ".", "--no-color", "--diagnostic-format=short"];
    args.extend_from_slice(extra);
    carrot(dir, &args)
}

/// Runs `carrot lint` with the built-in incremental cache enabled.
fn lint_with_cache(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carrot"))
        .args(["lint", ".", "--no-color", "--diagnostic-format=short"])
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env_remove("CARROT_INCREMENTAL")
        .env_remove("CARROT_TARGET_DIR")
        .output()
        .expect("the carrot binary runs")
}

fn public_docs_package(dir: &Path) {
    write(&dir.join("carrot.toml"), &manifest("app"));
    write(
        &dir.join("src/main.ct"),
        "/// A point.\nstruct Point { x: i32, y: i32 }\n\nstruct Hidden { value: i32 }\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    println(\"{}\", p.x)\n}\n",
    );
    write(
        &dir.join("lints/public_docs.ct"),
        r#"use std.lint.{LintDiagnostic, LintItemKind, LintPackage}

fn lint(package: &LintPackage): List<LintDiagnostic> {
    let mut out = List<LintDiagnostic>.new()
    for module in package.modules.iter() {
        for item in module.items.iter() {
            if item.kind == LintItemKind.Struct && item.is_public && item.doc.is_none() {
                out.push(
                    LintDiagnostic
                        .new(item.span.clone(), "public struct `{item.name}` has no doc comment")
                        .note("add a `///` comment above it"),
                )
            }
        }
    }
    out
}
"#,
    );
}

#[test]
fn custom_lint_reports_golden_diagnostic_and_honors_levels() {
    let temp = TempDir::new("public-docs");
    public_docs_package(temp.path());

    let out = lint(temp.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr(&out));
    assert!(stdout(&out).is_empty(), "stdout:\n{}", stdout(&out));
    let text = normalize(temp.path(), &stderr(&out));
    assert_eq!(
        text,
        "<pkg>/src/main.ct:4:8: warning[public_docs]: public struct `Hidden` has no doc comment\n\
         lint: 1 warning, 0 errors\n"
    );

    // `[lint]` sets the custom lint's level like any built-in lint.
    write(&temp.path().join("carrot.toml"), &format!("{}[lint]\npublic_docs = \"deny\"\n", manifest("app")));
    let denied = lint(temp.path(), &[]);
    assert_eq!(denied.status.code(), Some(1), "stderr:\n{}", stderr(&denied));
    let text = normalize(temp.path(), &stderr(&denied));
    assert_eq!(
        text,
        "<pkg>/src/main.ct:4:8: error[public_docs]: public struct `Hidden` has no doc comment\n\
         lint: 0 warnings, 1 error\n"
    );

    // The command line wins over the manifest, and `allow` does not even compile the script.
    write(&temp.path().join("lints/public_docs.ct"), "this is not Carrot");
    let allowed = lint(temp.path(), &["-A", "public_docs"]);
    assert_eq!(allowed.status.code(), Some(0), "stderr:\n{}", stderr(&allowed));
    assert!(stderr(&allowed).contains("lint: no warnings in ."), "{}", stderr(&allowed));

    // A suppression comment recognizes the custom lint name (and does not emit L0000).
    public_docs_package(temp.path());
    write(
        &temp.path().join("src/main.ct"),
        "/// A point.\nstruct Point { x: i32, y: i32 }\n\n// lint: allow(public_docs)\nstruct Hidden { value: i32 }\n\nfn main() {\n    let p = Point { x: 1, y: 2 }\n    println(\"{}\", p.x)\n}\n",
    );
    let suppressed = lint(temp.path(), &[]);
    assert_eq!(suppressed.status.code(), Some(0), "stderr:\n{}", stderr(&suppressed));
    let text = stderr(&suppressed);
    assert!(!text.contains("public_docs"), "suppressed finding reported:\n{text}");
    assert!(!text.contains("L0000"), "custom lint name treated as unknown:\n{text}");
    assert!(text.contains("lint: no warnings in ."), "{text}");
}

#[test]
fn custom_lint_sees_resolved_types_from_the_typed_tree() {
    let temp = TempDir::new("typed");
    write(&temp.path().join("carrot.toml"), &manifest("app"));
    write(
        &temp.path().join("src/main.ct"),
        "type Count = u32\n\nstruct Rec {\n    id: Count\n}\n\nfn takes(n: Count): Count {\n    n\n}\n\nfn runs(job: Fn(): u32 + Send + Sync): u32 {\n    job()\n}\n\nfn main() {\n    let r = Rec { id: 1 }\n    println(\"{}\", takes(r.id))\n}\n",
    );
    write(
        &temp.path().join("lints/typed.ct"),
        r#"use std.lint.{LintDiagnostic, LintItemKind, LintPackage}

fn lint(package: &LintPackage): List<LintDiagnostic> {
    let mut out = List<LintDiagnostic>.new()
    for module in package.modules.iter() {
        for item in module.items.iter() {
            if item.kind == LintItemKind.Function && item.name == "takes" {
                out.push(
                    LintDiagnostic.new(
                        item.span.clone(),
                        "takes: {item.params[0].name} {item.params[0].type_name} -> {item.return_type:?}",
                    ),
                )
            }
            if item.kind == LintItemKind.Function && item.name == "runs" {
                out.push(LintDiagnostic.new(item.span.clone(), "runs: {item.params[0].type_name}"))
            }
            if item.kind == LintItemKind.Struct && item.name == "Rec" {
                out.push(
                    LintDiagnostic.new(
                        item.span.clone(),
                        "Rec: {item.fields[0].name} {item.fields[0].type_name}",
                    ),
                )
            }
        }
    }
    out
}
"#,
    );

    let out = lint(temp.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr(&out));
    let text = stderr(&out);
    assert!(text.contains("takes: n u32 -> Some(\"u32\")"), "resolved signature missing:\n{text}");
    assert!(text.contains("Rec: id u32"), "resolved field type missing:\n{text}");
    assert!(text.contains("runs: Fn(): u32 + Send + Sync"), "closure markers missing:\n{text}");
}

#[test]
fn custom_lint_reports_unsafe_sites_outside_a_module() {
    let temp = TempDir::new("unsafe");
    write(&temp.path().join("carrot.toml"), &manifest("app"));
    write(
        &temp.path().join("src/main.ct"),
        "unsafe fn bad() {}\n\nfn main() {\n    unsafe {\n        let _x = 1\n    }\n}\n",
    );
    write(&temp.path().join("src/ffi.ct"), "unsafe fn allowed() {\n    unsafe {\n        let _y = 2\n    }\n}\n");
    write(
        &temp.path().join("lints/no_unsafe.ct"),
        r#"use std.lint.{LintDiagnostic, LintItemKind, LintPackage}

fn lint(package: &LintPackage): List<LintDiagnostic> {
    let mut out = List<LintDiagnostic>.new()
    for site in package.unsafe_sites.iter() {
        if site.module != "ffi" {
            out.push(
                LintDiagnostic.new(site.span.clone(), "unsafe in {site.module}: {site.item}"),
            )
        }
    }
    out
}
"#,
    );

    let out = lint(temp.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr(&out));
    let text = stderr(&out);
    assert!(text.contains("main.ct:1:1: warning[no_unsafe]: unsafe in main: bad"), "{text}");
    assert!(text.contains("main.ct:4:5: warning[no_unsafe]: unsafe in main: main"), "{text}");
    assert!(text.contains("lint: 2 warnings, 0 errors"), "{text}");
    assert!(!text.contains("ffi.ct"), "the ffi module is allowed:\n{text}");
}

#[test]
fn dependency_lints_require_a_grant() {
    let temp = TempDir::new("grant");
    let app = temp.path().join("app");
    let rules = temp.path().join("rules");
    write(&rules.join("carrot.toml"), &manifest("rules"));
    write(&rules.join("src/lib.ct"), "fn rule_value(): i32 {\n    1\n}\n");
    write(
        &rules.join("lints/no_main.ct"),
        r#"use std.lint.{LintDiagnostic, LintItemKind, LintPackage}

fn lint(package: &LintPackage): List<LintDiagnostic> {
    let mut out = List<LintDiagnostic>.new()
    for module in package.modules.iter() {
        for item in module.items.iter() {
            if item.kind == LintItemKind.Function && item.name == "main" {
                out.push(LintDiagnostic.new(item.span.clone(), "dependency lint saw `{item.name}`"))
            }
        }
    }
    out
}
"#,
    );
    write(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nrules = { path = \"../rules\" }\n",
    );
    write(&app.join("src/main.ct"), "use rules\n\nfn main() {\n    println(\"{}\", rules.rule_value())\n}\n");

    // Without `[lint] allow`, the dependency's script is refused before it runs.
    let refused = lint(&app, &[]);
    assert_eq!(refused.status.code(), Some(2), "stderr:\n{}", stderr(&refused));
    let text = stderr(&refused);
    assert!(text.contains("the custom lints of dependency `rules` are not allowed"), "{text}");

    // Granting the dependency runs its lint under the qualified name `rules.no_main`.
    write(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nrules = { path = \"../rules\" }\n\n[lint]\nallow = [\"rules\"]\n",
    );
    let granted = lint(&app, &[]);
    assert_eq!(granted.status.code(), Some(0), "stderr:\n{}", stderr(&granted));
    let text = stderr(&granted);
    assert!(text.contains("warning[rules.no_main]"), "{text}");
    assert!(text.contains("dependency lint saw `main`"), "{text}");

    let denied = lint(&app, &["-D", "rules.no_main"]);
    assert_eq!(denied.status.code(), Some(1), "stderr:\n{}", stderr(&denied));
    assert!(stderr(&denied).contains("error[rules.no_main]"), "{}", stderr(&denied));

    // A grant that names no dependency is an error too.
    write(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nrules = { path = \"../rules\" }\n\n[lint]\nallow = [\"rules\", \"ghost\"]\n",
    );
    let unknown = lint(&app, &[]);
    assert_eq!(unknown.status.code(), Some(2), "stderr:\n{}", stderr(&unknown));
    assert!(stderr(&unknown).contains("no dependency of that name is in this build"), "{}", stderr(&unknown));

    // The grant is an array, not a level string.
    write(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nrules = { path = \"../rules\" }\n\n[lint]\nallow = \"rules\"\n",
    );
    let malformed = lint(&app, &[]);
    assert!(!malformed.status.success(), "a string grant must be refused:\n{}", stderr(&malformed));
    assert!(stderr(&malformed).contains("`[lint] allow` must be an array"), "{}", stderr(&malformed));
}

#[test]
fn custom_lints_are_separate_from_the_builtin_lint_cache() {
    let temp = TempDir::new("cache");
    write(&temp.path().join("carrot.toml"), &manifest("app"));
    write(&temp.path().join("src/main.ct"), "fn main() {}\n");
    let script = |message: &str| {
        format!(
            r#"use std.lint.{{LintDiagnostic, LintItemKind, LintPackage}}

fn lint(package: &LintPackage): List<LintDiagnostic> {{
    let mut out = List<LintDiagnostic>.new()
    for module in package.modules.iter() {{
        for item in module.items.iter() {{
            if item.kind == LintItemKind.Function && item.name == "main" {{
                out.push(LintDiagnostic.new(item.span.clone(), "{message}"))
            }}
        }}
    }}
    out
}}
"#
        )
    };
    write(&temp.path().join("lints/note.ct"), &script("first message"));

    let first = lint_with_cache(temp.path());
    assert_eq!(first.status.code(), Some(0), "stderr:\n{}", stderr(&first));
    assert!(stderr(&first).contains("first message"), "{}", stderr(&first));
    let cache_dir = temp.path().join("target/carrot/incremental");
    let cached = std::fs::read_dir(&cache_dir)
        .map(|entries| entries.filter_map(Result::ok).any(|e| e.file_name().to_string_lossy().ends_with(".ctlints")))
        .unwrap_or(false);
    assert!(cached, "the built-in lint cache should exist in {}", cache_dir.display());

    // The built-in cache is current, but the changed custom lint still runs and reports its new message.
    write(&temp.path().join("lints/note.ct"), &script("second message"));
    let second = lint_with_cache(temp.path());
    assert_eq!(second.status.code(), Some(0), "stderr:\n{}", stderr(&second));
    let text = stderr(&second);
    assert!(text.contains("second message"), "{text}");
    assert!(!text.contains("first message"), "the old custom lint message was cached:\n{text}");
}

#[test]
fn custom_lint_failures_are_reported_and_exit_with_status_one() {
    let temp = TempDir::new("failure");
    write(&temp.path().join("carrot.toml"), &manifest("app"));
    write(&temp.path().join("src/main.ct"), "fn main() {}\n");
    write(&temp.path().join("lints/broken.ct"), "fn lint(package: &Unknown): Unknown { }\n");
    let broken = lint(temp.path(), &[]);
    assert_eq!(broken.status.code(), Some(1), "stderr:\n{}", stderr(&broken));
    assert!(stderr(&broken).contains("custom lint `broken` did not compile"), "{}", stderr(&broken));

    // A report naming a file outside the package is refused, not turned into a diagnostic.
    write(
        &temp.path().join("lints/outside.ct"),
        r#"use std.lint.{LintDiagnostic, LintPackage, LintSpan}

fn lint(package: &LintPackage): List<LintDiagnostic> {
    let mut out = List<LintDiagnostic>.new()
    out.push(
        LintDiagnostic.new(
            LintSpan { file: String.from("elsewhere.ct"), line: 1, column: 1, length: 1 },
            "not here",
        ),
    )
    out
}
"#,
    );
    let outside = lint(temp.path(), &["-A", "broken"]);
    assert_eq!(outside.status.code(), Some(1), "stderr:\n{}", stderr(&outside));
    assert!(stderr(&outside).contains("which is not one of the package's source files"), "{}", stderr(&outside));
}

#[test]
fn custom_lint_expectations_are_matched_once() {
    let temp = TempDir::new("expect");
    public_docs_package(temp.path());
    write(
        &temp.path().join("src/main.ct"),
        "// lint: expect(public_docs, reason = \"documented later\")\nstruct Hidden { value: i32 }\n\n// lint: expect(public_docs, no_such_lint, reason = \"stale\")\nfn main() {\n    let h = Hidden { value: 1 }\n    println(\"{}\", h.value)\n}\n",
    );

    let out = lint(temp.path(), &[]);
    assert_eq!(out.status.code(), Some(0), "stderr:\n{}", stderr(&out));
    let text = stderr(&out);
    assert!(!text.contains("warning[public_docs]"), "the expected finding was reported:\n{text}");
    assert_eq!(text.matches("unfulfilled lint expectation for `public_docs`").count(), 1, "{text}");
    assert_eq!(text.matches("unknown lint `no_such_lint`").count(), 1, "{text}");
}
