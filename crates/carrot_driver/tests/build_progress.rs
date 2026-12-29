//! Black-box CLI tests for the default Cargo-style build progress lines (`spec/build-tool.md`, BT8).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("carrot-progress-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write file");
}

fn package(root: &Path, name: &str, source: &str) -> PathBuf {
    let pkg = root.join(name);
    write(
        &pkg.join("carrot.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nauthors = [\"Test\"]\nlicense = \"MIT\"\ndescription = \"Progress test package\"\n"
        ),
    );
    write(&pkg.join("src/main.ct"), source);
    pkg
}

fn carrot(root: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
    command
        .args(args)
        .current_dir(root)
        .env("CARROT_HOME", root.join("home"))
        .env("CARROT_PROGRESS", "always")
        .env_remove("CARROT_JOBS")
        .env_remove("CARROT_CODEGEN_UNITS")
        .env_remove("NO_COLOR")
        .env_remove("COLUMNS");
    command.output().expect("run carrot")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

fn assert_ok(out: &Output, label: &str) -> String {
    let stdout = text(&out.stdout);
    let stderr = text(&out.stderr);
    assert!(
        out.status.success(),
        "{label} failed (status {:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
    stderr
}

/// The lines before `Running` (or the whole stderr of `build`): dependency `Compiling` lines in order, then the entry
/// `Compiling` line, then `Finished`.
fn assert_basic_build_stderr(stderr: &str, entry: &str) {
    let lines: Vec<&str> = stderr.lines().collect();
    assert!(lines.len() >= 2, "expected Compiling and Finished:\n{stderr}");
    assert!(lines[lines.len() - 1].starts_with("    Finished `dev` profile [unoptimized] target(s) in "), "{stderr}");
    let compiling = &lines[..lines.len() - 1];
    assert!(
        compiling.iter().all(|line| line.starts_with("   Compiling ")),
        "only Compiling lines may precede Finished:\n{stderr}"
    );
    let entry_prefix = format!("   Compiling {entry} v0.1.0 (");
    assert!(
        compiling.last().is_some_and(|line| line.starts_with(&entry_prefix)),
        "the entry package must be the last Compiling line:\n{stderr}"
    );
    assert_eq!(
        compiling.iter().filter(|line| line.starts_with(&entry_prefix)).count(),
        1,
        "the entry package was compiled more than once:\n{stderr}"
    );
}

const HELLO: &str = "fn main() {\n    println(\"hello\")\n}\n";

#[test]
fn build_prints_compiling_and_finished() {
    let dir = TempDir::new("build");
    let pkg = package(&dir.0, "hello", HELLO);
    let out = dir.0.join("hello_out");

    let stderr = assert_ok(
        &carrot(&dir.0, &["build", pkg.to_str().unwrap(), "-o", out.to_str().unwrap(), "--color", "never"]),
        "carrot build",
    );
    assert_basic_build_stderr(&stderr, "hello");
    assert!(!stderr.contains('\x1b'), "plain output contained color codes:\n{stderr}");

    // A cached build prints the same basic lines quickly.
    let cached = assert_ok(
        &carrot(&dir.0, &["build", pkg.to_str().unwrap(), "-o", out.to_str().unwrap(), "--color", "never"]),
        "cached carrot build",
    );
    assert_basic_build_stderr(&cached, "hello");
}

#[test]
fn path_dependencies_are_named_before_the_entry_program() {
    let dir = TempDir::new("dependency");
    let helper = dir.0.join("helper");
    write(&helper.join("carrot.toml"), "[package]\nname = \"helper\"\nversion = \"0.3.0\"\n");
    write(&helper.join("src/lib.ct"), "fn own(): str { \"from helper\" }\n");
    let app = dir.0.join("app");
    write(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nhelper = { path = \"../helper\" }\n",
    );
    write(&app.join("src/main.ct"), "use helper\nfn main() { println(helper.own()) }\n");

    let out = carrot(&dir.0, &["run", app.to_str().unwrap(), "--color", "never"]);
    let stderr = assert_ok(&out, "carrot run with a path dependency");
    assert_eq!(text(&out.stdout), "from helper\n");
    let helper_at =
        stderr.find("   Compiling helper\n").unwrap_or_else(|| panic!("dependency was not named:\n{stderr}"));
    let app_at = stderr.find("   Compiling app v0.1.0 (").unwrap_or_else(|| panic!("entry was not named:\n{stderr}"));
    let finished_at = stderr
        .find("    Finished `dev` profile [unoptimized] target(s) in ")
        .unwrap_or_else(|| panic!("no Finished line:\n{stderr}"));
    let running_at = stderr.find("     Running `").unwrap_or_else(|| panic!("no Running line:\n{stderr}"));
    assert!(helper_at < app_at && app_at < finished_at && finished_at < running_at, "{stderr}");
    assert_basic_build_stderr(stderr.split("     Running `").next().unwrap_or(&stderr), "app");
}

#[test]
fn run_prints_compiling_finished_running_and_keeps_program_stdout() {
    let dir = TempDir::new("run");
    let pkg = package(&dir.0, "hello", HELLO);

    let out = carrot(&dir.0, &["run", pkg.to_str().unwrap(), "--color", "never"]);
    let stderr = assert_ok(&out, "carrot run");
    assert_eq!(text(&out.stdout), "hello\n");
    let lines: Vec<&str> = stderr.lines().collect();
    assert!(lines.len() >= 3, "expected Compiling, Finished, and Running:\n{stderr}");
    assert!(lines[lines.len() - 1].starts_with("     Running `"), "{stderr}");
    assert_basic_build_stderr(stderr.split("     Running `").next().unwrap_or(&stderr), "hello");
}

#[test]
fn check_prints_no_progress_lines() {
    let dir = TempDir::new("check");
    let pkg = package(&dir.0, "hello", HELLO);

    let stderr = assert_ok(&carrot(&dir.0, &["check", pkg.to_str().unwrap(), "--color", "never"]), "carrot check");
    assert!(stderr.is_empty(), "check printed progress lines:\n{stderr}");
}

#[test]
fn quiet_verbose_and_non_human_formats_suppress_progress_lines() {
    let dir = TempDir::new("flags");
    let pkg = package(&dir.0, "hello", HELLO);
    let out = dir.0.join("flags_out");

    let quiet = carrot(&dir.0, &["build", pkg.to_str().unwrap(), "-o", out.to_str().unwrap(), "-q"]);
    assert_ok(&quiet, "quiet build");
    assert!(quiet.stderr.is_empty(), "quiet build stderr:\n{}", text(&quiet.stderr));

    let quiet_run = carrot(&dir.0, &["run", pkg.to_str().unwrap(), "-q"]);
    let quiet_run_err = assert_ok(&quiet_run, "quiet run");
    assert_eq!(text(&quiet_run.stdout), "hello\n");
    assert!(quiet_run_err.is_empty(), "quiet run stderr:\n{quiet_run_err}");

    let verbose = carrot(&dir.0, &["build", pkg.to_str().unwrap(), "-o", out.to_str().unwrap(), "-v"]);
    let verbose_err = assert_ok(&verbose, "verbose build");
    assert!(verbose_err.starts_with("compiling "), "verbose build does not keep its own first line:\n{verbose_err}");
    assert!(!verbose_err.contains("    Finished `"), "verbose build printed default status lines:\n{verbose_err}");

    let short =
        carrot(&dir.0, &["build", pkg.to_str().unwrap(), "-o", out.to_str().unwrap(), "--diagnostic-format", "short"]);
    let short_err = assert_ok(&short, "short build");
    assert!(short_err.is_empty(), "short diagnostic format printed status lines:\n{short_err}");

    let json_check = carrot(&dir.0, &["check", pkg.to_str().unwrap(), "--diagnostic-format", "json"]);
    let json_err = assert_ok(&json_check, "json check");
    assert!(!json_err.contains("    Checking hello"), "json check printed status lines:\n{json_err}");
}

#[test]
fn failed_build_prints_diagnostics_without_progress_or_finished_lines() {
    let dir = TempDir::new("failure");
    let pkg = package(&dir.0, "broken", "fn main() {\n    let value: i64 = \"not a number\"\n}\n");

    let out = carrot(&dir.0, &["build", pkg.to_str().unwrap(), "--color", "never"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert!(lines.first().is_some_and(|line| line.starts_with("error[E")), "{stderr}");
    assert!(!stderr.contains("   Compiling "), "failed build printed progress lines:\n{stderr}");
    assert!(!stderr.contains("Finished `"), "failed build printed a Finished line:\n{stderr}");
}
