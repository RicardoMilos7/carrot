//! Black-box checks of `carrot lint`'s incremental cache (issue #783, `spec/lint.md`, LN54). Each test writes a
//! fixture package into a fresh temporary directory and runs the compiled `carrot` binary as a user would, comparing
//! every cached run with a run that keeps nothing and checks the cache files beside the compiler's incremental memo.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "carrot-lint-incremental-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary directory is created");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";

const MAIN: &str = "\
use util.{add, unused}
use widget.{Shape, area}
use kind.Kind

fn main() {
    let unused_local = 1
    println(\"{} {}\", add(1, 2), area(&Shape.new()))
    let k = Kind.A
    let _ = match k {
        Kind.A => 1,
        Kind.B => 2,
    }
}
";

const UTIL: &str = "\
fn add(a: i32, b: i32): i32 { a + b }
fn unused(): i32 { 3 }
";

const WIDGET: &str = "\
use util.{add}

struct Shape {
    side: i32,
}

Shape {
    fn new(): Shape { Shape { side: 1 } }
}

priv fn helper(): i32 { add(1, 2) }

fn area(s: &Shape): i32 { s.side * s.side + helper() }
";

const KIND: &str = "\
enum Kind {
    A
    B
}
";

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("the fixture directory is created");
    }
    fs::write(path, text).expect("the fixture file is written");
}

fn package(name: &str) -> TempDir {
    let dir = TempDir::new(name);
    write(&dir.path().join("carrot.toml"), MANIFEST);
    write(&dir.path().join("src/main.ct"), MAIN);
    write(&dir.path().join("src/util.ct"), UTIL);
    write(&dir.path().join("src/widget.ct"), WIDGET);
    write(&dir.path().join("src/kind.ct"), KIND);
    dir
}

fn lint_with(dir: &Path, args: &[&str], env: Option<(&str, &str)>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
    cmd.arg("lint").arg(".").args(["--no-color", "--diagnostic-format=short"]).args(args);
    cmd.current_dir(dir);
    cmd.env("NO_COLOR", "1");
    cmd.env_remove("CARROT_INCREMENTAL");
    if let Some((key, value)) = env {
        cmd.env(key, value);
    }
    cmd.output().expect("the carrot binary runs")
}

fn lint(dir: &Path, args: &[&str]) -> Output {
    lint_with(dir, args, None)
}

/// A run with no cache at all (the incremental memo and the lint cache are both off).
fn fresh(dir: &Path, args: &[&str]) -> Output {
    lint_with(dir, args, Some(("CARROT_INCREMENTAL", "0")))
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace('\\', "/")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace('\\', "/")
}

fn assert_same(cached: &Output, full: &Output, what: &str) {
    assert_eq!(
        cached.status.code(),
        full.status.code(),
        "{what}: exit status differs\ncached:\n{}\nfresh:\n{}",
        stderr(cached),
        stderr(full)
    );
    assert_eq!(stdout(cached), stdout(full), "{what}: stdout differs");
    assert_eq!(stderr(cached), stderr(full), "{what}: stderr differs");
}

fn cache_files(dir: &Path) -> Vec<PathBuf> {
    let dir = dir.join("target/carrot/incremental");
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "ctlints"))
        .collect();
    out.sort();
    out
}

fn incr_files(dir: &Path) -> Vec<PathBuf> {
    let dir = dir.join("target/carrot/incremental");
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "ctincr"))
        .collect()
}

/// With no cache, no incremental file is written; a normal run writes both caches and leaves them alone when nothing
/// changed. The output of every run is identical to a full run.
#[test]
fn a_package_lint_writes_its_caches_and_matches_a_full_run() {
    let dir = package("write");
    let off = fresh(dir.path(), &[]);
    assert_eq!(off.status.code(), Some(0), "fixture lint failed:\n{}", stderr(&off));
    assert!(stderr(&off).contains("warning[L0006]"), "unused import missing:\n{}", stderr(&off));
    assert!(stderr(&off).contains("warning[L0007]"), "unused variable missing:\n{}", stderr(&off));
    // The compiler may print the directory resolved (`/private/var` on macOS, the long form of a Windows short
    // name), so that spelling is removed first.
    let slashed = |path: &Path| path.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").to_string();
    let resolved = std::fs::canonicalize(dir.path()).expect("the package directory exists");
    let golden = stderr(&off)
        .replace(&slashed(&resolved), "")
        .replace(&slashed(dir.path()), "")
        .lines()
        .map(|line| line.trim_start_matches('/'))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        golden,
        "src/main.ct:1:16: warning[L0006]: unused import `unused`\n\
         src/main.ct:6:9: warning[L0007]: unused variable `unused_local`\n\
         lint: 2 warnings, 0 errors"
    );
    assert!(cache_files(dir.path()).is_empty(), "CARROT_INCREMENTAL=0 wrote a lint cache");
    assert!(incr_files(dir.path()).is_empty(), "CARROT_INCREMENTAL=0 wrote an incremental memo");

    let first = lint(dir.path(), &[]);
    assert_same(&first, &off, "the first cached run");
    assert_eq!(cache_files(dir.path()).len(), 1, "a lint cache file was not written");
    assert_eq!(incr_files(dir.path()).len(), 1, "the front end memo was not written");
    let cache = cache_files(dir.path()).pop().unwrap();
    let bytes = fs::read(&cache).unwrap();

    let second = lint(dir.path(), &[]);
    assert_same(&second, &off, "the unchanged cached run");
    assert_eq!(fs::read(&cache).unwrap(), bytes, "an unchanged run rewrote the lint cache");
}

/// A body edit in one module re-lints that module (and its dependents), with output identical to a full run.
#[test]
fn an_edited_module_matches_a_full_run() {
    let dir = package("edit");
    let first = lint(dir.path(), &[]);
    assert_eq!(first.status.code(), Some(0));

    let widget =
        WIDGET.replace("s.side * s.side + helper()", "let unused_in_widget = 1\n    s.side * s.side + helper()");
    write(&dir.path().join("src/widget.ct"), &widget);
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after a body edit in widget");
    assert!(
        stderr(&cached).contains("warning[L0007]"),
        "the new unused variable was not reported:\n{}",
        stderr(&cached)
    );
    assert!(stderr(&cached).contains("src/widget.ct"), "the finding is not in widget:\n{}", stderr(&cached));
}

/// A declaration change that changes a caller's typed finding re-lints the caller even though its text did not
/// change: `unused_result` in `caller.ct` disappears when `maybe` stops returning `Option`.
#[test]
fn a_dependency_change_does_not_leave_a_stale_typed_finding() {
    let dir = package("typed");
    write(
        &dir.path().join("src/caller.ct"),
        "use util.maybe\n\nfn drop_it() {\n    maybe()\n    println(\"done\")\n}\n",
    );
    write(
        &dir.path().join("src/util.ct"),
        "fn add(a: i32, b: i32): i32 { a + b }\nfn maybe(): Option<i32> { Option.Some(1) }\n",
    );
    write(
        &dir.path().join("src/main.ct"),
        "use util.add\nuse widget.{Shape, area}\n\nfn main() {\n    println(\"{} {}\", add(1, 2), area(&Shape.new()))\n}\n",
    );
    let first = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&first, &full, "the initial typed finding");
    assert_eq!(first.status.code(), Some(0), "the fixture must compile:\n{}", stderr(&first));
    assert!(stderr(&first).contains("warning[L0024]"), "unused_result missing:\n{}", stderr(&first));

    write(&dir.path().join("src/util.ct"), "fn add(a: i32, b: i32): i32 { a + b }\nfn maybe(): i32 { 1 }\n");
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after maybe changed its return type");
    assert_eq!(cached.status.code(), Some(0), "the edited package must compile:\n{}", stderr(&cached));
    assert!(!stderr(&cached).contains("L0024"), "the stale typed finding survived:\n{}", stderr(&cached));
}

/// A change to an enum's variants updates the `else` hint in another module, which depends on the enum's
/// declaration.
#[test]
fn a_changed_enum_dirties_the_module_that_matches_it() {
    let dir = package("enum");
    let main_with_else =
        MAIN.replace("        Kind.B => 2,\n", "").replace("Kind.A => 1,", "Kind.A => 1,\n        else => 3,");
    write(&dir.path().join("src/main.ct"), &main_with_else);
    let human = ["--diagnostic-format=human"];
    let first = lint(dir.path(), &human);
    let full = fresh(dir.path(), &human);
    assert_same(&first, &full, "the initial else arm");
    assert_eq!(first.status.code(), Some(0), "the fixture must compile:\n{}", stderr(&first));
    assert!(stderr(&first).contains("warning[L0004]"), "the else arm is not reported:\n{}", stderr(&first));
    assert!(stderr(&first).contains("`B`"), "the hidden variant is not listed:\n{}", stderr(&first));
    assert!(!stderr(&first).contains("`C`"), "C is not a variant yet:\n{}", stderr(&first));

    // `Kind` gains a variant. `main.ct` is unchanged and its `else` still compiles; its cached finding must be
    // re-linted so the note names the new hidden variant too.
    write(&dir.path().join("src/kind.ct"), "enum Kind {\n    A\n    B\n    C\n}\n");
    let cached = lint(dir.path(), &human);
    let full = fresh(dir.path(), &human);
    assert_same(&cached, &full, "after adding a variant");
    assert_eq!(cached.status.code(), Some(0), "the unchanged else arm must still compile:\n{}", stderr(&cached));
    assert!(stderr(&cached).contains("warning[L0004]"), "the else arm is not reported:\n{}", stderr(&cached));
    assert!(
        stderr(&cached).contains("`C`"),
        "the stale finding does not name the new hidden variant:\n{}",
        stderr(&cached)
    );

    // Removing the variant again must drop it from the note in the unchanged `main.ct`.
    write(&dir.path().join("src/kind.ct"), KIND);
    let cached = lint(dir.path(), &human);
    let full = fresh(dir.path(), &human);
    assert_same(&cached, &full, "after removing the variant from kind");
    assert!(!stderr(&cached).contains("`C`"), "the removed variant is still named:\n{}", stderr(&cached));
}

/// An edit to `main.ct` that starts using a `priv` helper in `widget.ct` clears the `dead_code` finding in the
/// unchanged `widget.ct` (a reverse dependency).
#[test]
fn a_use_in_another_module_clears_dead_code() {
    let dir = package("dead");
    let widget = WIDGET.replace(
        "priv fn helper(): i32 { add(1, 2) }",
        "priv fn helper(): i32 { add(1, 2) }\npriv fn secret(): i32 { 7 }",
    );
    write(&dir.path().join("src/widget.ct"), &widget);
    let first = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&first, &full, "the initial dead code");
    assert!(stderr(&first).contains("warning[L0010]"), "dead_code for secret missing:\n{}", stderr(&first));

    write(
        &dir.path().join("src/main.ct"),
        &MAIN.replace("use widget.{Shape, area}", "use widget.{Shape, area, secret}").replace(
            "println(\"{} {}\", add(1, 2), area(&Shape.new()))",
            "println(\"{} {} {}\", add(1, 2), area(&Shape.new()), secret())",
        ),
    );
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after main uses secret");
    assert!(!stderr(&cached).contains("L0010"), "the stale dead_code finding survived:\n{}", stderr(&cached));
}

/// Adding a module shifts the file ids of the others; cached spans must still name the right file and line.
#[test]
fn added_and_removed_modules_remap_cached_spans() {
    let dir = package("files");
    let first = lint(dir.path(), &[]);
    assert_eq!(first.status.code(), Some(0));

    write(&dir.path().join("src/aaa.ct"), "fn first_unused() {\n    let unused_in_first = 1\n}\n");
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after adding a module before the others");
    assert!(stderr(&cached).contains("src/aaa.ct"), "the new module's finding is missing:\n{}", stderr(&cached));
    assert!(stderr(&cached).contains("src/main.ct"), "a cached finding lost its file:\n{}", stderr(&cached));

    fs::remove_file(dir.path().join("src/aaa.ct")).unwrap();
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after removing the module again");
}

/// A changed path dependency changes the typed findings of the unchanged application even when none of the
/// application's own files changed.
#[test]
fn a_changed_path_dependency_matches_a_full_run() {
    let root = TempDir::new("dep");
    let lib = root.path().join("lib");
    let app = root.path().join("app");
    write(&lib.join("carrot.toml"), "[package]\nname = \"lib\"\nversion = \"0.1.0\"\n");
    write(&lib.join("src/lib.ct"), "fn maybe(): Option<i32> { Option.Some(1) }\n");
    write(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlib = { path = \"../lib\" }\n",
    );
    write(&app.join("src/main.ct"), "use lib.maybe\n\nfn main() {\n    maybe()\n    println(\"done\")\n}\n");
    let first = lint(&app, &[]);
    let full = fresh(&app, &[]);
    assert_same(&first, &full, "the initial dependency");
    assert_eq!(first.status.code(), Some(0), "the fixture must compile:\n{}", stderr(&first));
    assert!(stderr(&first).contains("warning[L0024]"), "unused_result missing:\n{}", stderr(&first));

    write(&lib.join("src/lib.ct"), "fn maybe(): i32 { 1 }\n");
    let cached = lint(&app, &[]);
    let full = fresh(&app, &[]);
    assert_same(&cached, &full, "after a dependency source changed");
    assert_eq!(cached.status.code(), Some(0), "the edited dependency must compile:\n{}", stderr(&cached));
    assert!(!stderr(&cached).contains("L0024"), "the stale typed finding survived:\n{}", stderr(&cached));
}

/// An edit to a caller module that keeps its argument after calling a `priv` function clears the unchanged
/// function's `borrow_could_own` finding (a reverse dependency on a typed lint).
#[test]
fn a_changed_caller_clears_borrow_could_own() {
    let dir = TempDir::new("borrow");
    write(&dir.path().join("carrot.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n");
    write(
        &dir.path().join("src/widget.ct"),
        "priv fn total(items: &List<i32>): usize {\n    let copy = (*items).clone()\n    copy.len()\n}\n",
    );
    write(
        &dir.path().join("src/main.ct"),
        "use widget.total\n\nfn main() {\n    println(\"{}\", total(&[1, 2].iter().to_list()))\n}\n",
    );
    let first = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&first, &full, "the initial borrow_could_own finding");
    assert_eq!(first.status.code(), Some(0), "the fixture must compile:\n{}", stderr(&first));
    assert!(stderr(&first).contains("warning[L0014]"), "borrow_could_own missing:\n{}", stderr(&first));

    write(
        &dir.path().join("src/main.ct"),
        "use widget.total\n\nfn main() {\n    let kept: List<i32> = [1, 2].iter().to_list()\n    println(\"{} {}\", total(&kept), kept.len())\n}\n",
    );
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after the caller keeps its argument");
    assert_eq!(cached.status.code(), Some(0), "the edited package must compile:\n{}", stderr(&cached));
    assert!(!stderr(&cached).contains("L0014"), "the stale borrow_could_own finding survived:\n{}", stderr(&cached));
}

/// A manifest `[lint]` level change invalidates the cached levels and severity; a damaged cache is ignored and
/// rewritten, and `CARROT_INCREMENTAL=0` neither reads nor rewrites the caches.
#[test]
fn a_level_change_and_a_damaged_cache_match_a_full_run() {
    let dir = package("levels");
    let first = lint(dir.path(), &[]);
    assert_eq!(first.status.code(), Some(0));

    write(
        &dir.path().join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[lint]\nunused_variables = \"deny\"\n",
    );
    let cached = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&cached, &full, "after a manifest level change");
    assert_eq!(cached.status.code(), Some(1), "a denied lint exits 1");
    assert!(stderr(&cached).contains("error[L0007]"), "the denied lint is not an error:\n{}", stderr(&cached));

    // Damage every lint cache file and the front end memo; both are ignored and rebuilt.
    for path in cache_files(dir.path()).into_iter().chain(incr_files(dir.path())) {
        fs::write(&path, b"damaged").unwrap();
    }
    let rebuilt = lint(dir.path(), &[]);
    assert_same(&rebuilt, &full, "after a damaged cache");
    let cache = cache_files(dir.path()).pop().expect("the damaged lint cache was rewritten");
    assert_ne!(fs::read(&cache).unwrap(), b"damaged");

    // A disabled incremental run leaves the caches alone.
    let before: Vec<(PathBuf, Vec<u8>)> = cache_files(dir.path())
        .into_iter()
        .chain(incr_files(dir.path()))
        .map(|p| (p.clone(), fs::read(&p).unwrap()))
        .collect();
    write(&dir.path().join("src/util.ct"), "fn add(a: i32, b: i32): i32 { a + b }\nfn unused(): i32 { 4 }\n");
    let off = fresh(dir.path(), &[]);
    assert_eq!(off.status.code(), Some(1), "a disabled run still reports the denied lint");
    for (path, old) in before {
        assert_eq!(fs::read(&path).unwrap(), old, "CARROT_INCREMENTAL=0 changed {}", path.display());
    }
    // The next normal run sees the edit the disabled run left and matches a full run.
    let next = lint(dir.path(), &[]);
    let full = fresh(dir.path(), &[]);
    assert_same(&next, &full, "the run after a disabled edit");
}

/// A compile error stops the linter without touching the cache; fixing it reuses the kept findings.
#[test]
fn a_compile_error_leaves_the_lint_cache_alone() {
    let dir = package("broken");
    let first = lint(dir.path(), &[]);
    assert_eq!(first.status.code(), Some(0));
    let cache = cache_files(dir.path()).pop().expect("a cache file");
    let before = fs::read(&cache).unwrap();

    write(&dir.path().join("src/util.ct"), "fn add(a: i32, b: i32): i32 { a + }\n");
    let broken = lint(dir.path(), &[]);
    assert_eq!(broken.status.code(), Some(1), "a compile error exits 1");
    assert!(stderr(&broken).contains("error["), "the compile error is not reported:\n{}", stderr(&broken));
    assert_eq!(fs::read(&cache).unwrap(), before, "a failed lint rewrote the cache");

    write(&dir.path().join("src/util.ct"), UTIL);
    let fixed = lint(dir.path(), &[]);
    assert_same(&fixed, &first, "after fixing the error");
    assert_eq!(fs::read(&cache).unwrap(), before, "fixing back to the cached text rewrote the cache");
}

/// `--fix --dry-run` uses the cache too and prints exactly what a full run prints, applying nothing.
#[test]
fn a_dry_run_fix_matches_a_full_run() {
    let dir = package("fix");
    let first = lint(dir.path(), &[]);
    assert_eq!(first.status.code(), Some(0));
    let full = fresh(dir.path(), &["--fix", "--dry-run"]);
    let cached = lint(dir.path(), &["--fix", "--dry-run"]);
    assert_same(&cached, &full, "lint --fix --dry-run");
    assert_eq!(stdout(&cached), stdout(&full), "the fix diff differs");
    assert!(stdout(&cached).contains("--- a/src/main.ct"), "the fix diff has no header:\n{}", stdout(&cached));
    assert_eq!(fs::read(dir.path().join("src/main.ct")).unwrap(), MAIN.as_bytes(), "a dry run changed main.ct");
}
