//! Black-box CLI tests for issues #355, #356, #357, #358, #359, #360, #361, #364, #383, and #473:
//! target selection, the manifest schema, lockfile `--frozen`, publish checks, the semver
//! compatibility lint, `carrot remove` and `carrot add` tables, registry guards, actionable
//! errors, and `[patch]` overrides.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("carrot-issues-{label}-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carrot(args: &[&str], cwd: &Path, home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carrot"))
        .args(args)
        .current_dir(cwd)
        .env("CARROT_HOME", home)
        .env_remove("CARROT_REGISTRY_TOKEN")
        .env_remove("CARROT_REGISTRY")
        .env_remove("CARROT_CONFIG")
        .output()
        .expect("run carrot")
}

fn git(args: &[&str], cwd: &Path) {
    let out = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn exe(path: &Path) -> PathBuf {
    path.with_extension(std::env::consts::EXE_EXTENSION)
}

/// A path package with one library module.
fn library(root: &Path, name: &str, version: &str, body: &str) {
    write_file(&root.join("carrot.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n"));
    write_file(&root.join("src/lib.ct"), body);
}

#[test]
fn manifest_schema_errors_name_the_line_and_suggest_the_fix() {
    let root = temp_dir("356");
    let home = root.join("home");
    let app = root.join("app");
    write_file(&app.join("src/main.ct"), "fn main() {}\n");

    // A typo'd `[package]` key (issue #356, #364).
    write_file(&app.join("carrot.toml"), "[package]\nname = \"app\"\nversoin = \"0.1.0\"\n");
    let out = carrot(&["check"], &app, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("unknown key `versoin`"), "{text}");
    assert!(text.contains("did you mean `version`?"), "{text}");
    assert!(text.contains(":3:"), "{text}");

    // An unknown section suggests the closest section.
    write_file(&app.join("carrot.toml"), "[package]\nname = \"app\"\n[dependencie]\n");
    let out = carrot(&["check"], &app, &home);
    assert!(!out.status.success() && stderr(&out).contains("did you mean `dependencies`?"), "{}", stderr(&out));

    // An unknown key in a dependency table suggests the closest key.
    write_file(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\n[dependencies]\nlib = { path = \"../lib\", optonal = true }\n",
    );
    let out = carrot(&["check"], &app, &home);
    assert!(!out.status.success() && stderr(&out).contains("did you mean `optional`?"), "{}", stderr(&out));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn add_dev_and_optional_then_remove() {
    let root = temp_dir("360");
    let home = root.join("home");
    library(&root.join("kit"), "kit", "0.1.0", "fn answer(): i64 { 42 }\n");
    library(&root.join("widget"), "widget", "0.2.0", "fn w(): i64 { 1 }\n");
    let app = root.join("app");
    write_file(&app.join("carrot.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\n");
    write_file(&app.join("src/main.ct"), "fn main() {}\n");

    // `--dev` and `--version` write into [dev-dependencies] (issue #360).
    let out = carrot(&["add", "kit", "--path", "../kit", "--dev", "--version", "^0.1"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    let manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    assert!(manifest.contains("[dev-dependencies]"), "{manifest}");
    assert!(manifest.contains("kit = { path = \"../kit\", version = \"^0.1\" }"), "{manifest}");

    // `--build` is refused with the reason: build.ct uses [dependencies].
    let out = carrot(&["add", "kit", "--path", "../kit", "--build"], &app, &home);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("`--build` is not supported"), "{}", stderr(&out));

    // Removing a name that is not declared suggests the closest one (issue #364).
    let out = carrot(&["remove", "kitt"], &app, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("has no dependency `kitt`"), "{text}");
    assert!(text.contains("did you mean `kit`?"), "{text}");

    // `--optional` and `--no-default-features` ride along on a normal dependency.
    let out = carrot(&["add", "widget", "--path", "../widget", "--optional", "--no-default-features"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    let manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    assert!(
        manifest.contains("widget = { path = \"../widget\", optional = true, default-features = false }"),
        "{manifest}"
    );

    // `remove` deletes the one line and re-resolves; the lockfile no longer pins the package.
    let out = carrot(&["remove", "kit"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("Removed dependency `kit` (from [dev-dependencies])"), "{}", stdout(&out));
    let manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    assert!(!manifest.contains("kit ="), "{manifest}");
    let out = carrot(&["remove", "widget"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn add_target_dependencies_preserve_comments_and_activate_per_platform() {
    let root = temp_dir("1795");
    let home = root.join("home");
    let app = root.join("app");
    let host = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let other = if cfg!(windows) { "unix" } else { "windows" };

    library(&root.join("common"), "common", "0.1.0", "fn base(): i64 { 10 }\n");
    library(&root.join("hostdep"), "hostdep", "0.1.0", "fn bonus(): i64 { 32 }\n");
    library(&root.join("hostdep2"), "hostdep", "0.2.0", "fn bonus(): i64 { 33 }\n");
    library(&root.join("hostdev"), "hostdev", "0.1.0", "fn expected(): i64 { 43 }\n");
    library(&root.join("otherdep"), "otherdep", "0.1.0", "fn broken( {\n");
    library(&root.join("otherdev"), "otherdev", "0.1.0", "fn broken( {\n");
    library(&root.join("optdep"), "optdep", "0.1.0", "fn opt(): i64 { 1 }\n");

    let initial_manifest = "\
[package]
name = \"app\"
version = \"0.1.0\"

# shared dependency
[dependencies]
common = { path = \"../common\" } # keep inline comment

# keep lint table untouched
[lint]
unused_variable = \"warn\"
";
    write_file(&app.join("carrot.toml"), initial_manifest);
    write_file(
        &app.join("src/main.ct"),
        "use common.base\nuse hostdep.bonus\n\nfn main() { println(\"{base() + bonus()}\") }\n\n\
         test \"host target deps active\" {\n    assert(base() + bonus() == hostdev.expected())?\n}\n",
    );

    // CLI help documents `--target`, the supported platform keys, and `--dev` composition.
    let help = carrot(&["add", "--help"], &app, &home);
    assert!(help.status.success(), "{}", stderr(&help));
    let help_text = stdout(&help);
    for needle in ["--target", "windows", "linux", "macos", "wasi", "browser", "unix", "--dev"] {
        assert!(help_text.contains(needle), "missing `{needle}` in help:\n{help_text}");
    }

    // Add host dependency, replace it in place, add host dev-dep, and add broken non-host deps.
    let out = carrot(&["add", "hostdep", "--path", "../hostdep", "--target", host], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("Added dependency `hostdep`"), "{}", stdout(&out));

    let out = carrot(&["add", "hostdep", "--path", "../hostdep2", "--target", host], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stdout(&out).contains("Replaced dependency `hostdep`"), "{}", stdout(&out));

    let out = carrot(&["add", "hostdev", "--path", "../hostdev", "--target", host, "--dev"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));

    let out = carrot(&["add", "otherdep", "--path", "../otherdep", "--target", other], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));

    let out = carrot(&["add", "otherdev", "--path", "../otherdev", "--target", other, "--dev"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));

    let out = carrot(&["add", "optdep", "--path", "../optdep", "--target", other, "--optional"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));

    let manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    assert!(
        manifest
            .contains("# shared dependency\n[dependencies]\ncommon = { path = \"../common\" } # keep inline comment"),
        "{manifest}"
    );
    assert!(manifest.contains("# keep lint table untouched\n[lint]\nunused_variable = \"warn\""), "{manifest}");
    assert!(
        manifest.contains(&format!("[target.{host}.dependencies]\nhostdep = {{ path = \"../hostdep2\" }}")),
        "{manifest}"
    );
    assert!(
        manifest.contains(&format!("[target.{host}.dev-dependencies]\nhostdev = {{ path = \"../hostdev\" }}")),
        "{manifest}"
    );
    assert!(manifest.contains(&format!("[target.{other}.dependencies]\notherdep = {{ path = \"../otherdep\" }}\noptdep = {{ path = \"../optdep\", optional = true }}")), "{manifest}");
    assert!(
        manifest.contains(&format!("[target.{other}.dev-dependencies]\notherdev = {{ path = \"../otherdev\" }}")),
        "{manifest}"
    );

    // Invalid targets and validation/resolution failures leave both files unchanged.
    let before_manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    let before_lock = std::fs::read_to_string(app.join("carrot.lock")).unwrap();
    for (args, expected_code, needle) in [
        (vec!["add", "x", "--path", "../optdep", "--target", "wasm"], 2, "unknown target platform"),
        (vec!["add", "x", "--path", "../optdep", "--target", "Windows"], 2, "unknown target platform"),
        (vec!["add", "x", "--path", "../optdep", "--target", "x86_64-unknown-linux-gnu"], 2, "unknown target platform"),
        (vec!["add", "x", "--path", "../optdep", "--target"], 2, "needs a target platform"),
        (vec!["add", "x", "--path", "../optdep", "--target", host, "--target", other], 2, "at most one `--target`"),
        (vec!["add", "x", "--path", "../optdep", "--target", host, "--dev", "--optional"], 1, "cannot be optional"),
        (vec!["add", "common", "--path", "../common", "--target", host], 1, "declared twice"),
    ] {
        let out = carrot(&args, &app, &home);
        assert_eq!(out.status.code(), Some(expected_code), "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(needle), "{args:?}: {}", stderr(&out));
        assert_eq!(
            std::fs::read_to_string(app.join("carrot.toml")).unwrap(),
            before_manifest,
            "{args:?} changed carrot.toml"
        );
        assert_eq!(
            std::fs::read_to_string(app.join("carrot.lock")).unwrap(),
            before_lock,
            "{args:?} changed carrot.lock"
        );
    }

    // Host target dependencies are active; broken non-host dependencies are not loaded.
    let run = carrot(&["run"], &app, &home);
    assert!(run.status.success(), "{}", stderr(&run));
    assert_eq!(stdout(&run).trim(), "43");

    let test = carrot(&["test"], &app, &home);
    assert!(test.status.success(), "{}", stderr(&test));
    assert!(stdout(&test).contains("1 passed, 0 failed"), "{}", stdout(&test));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn add_target_foreign_dependencies_preserve_comments_and_skip_inactive_targets() {
    let root = temp_dir("1980-target");
    let home = root.join("home");
    let app = root.join("app");
    let host = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let other = if cfg!(windows) { "unix" } else { "windows" };

    let initial_manifest = "\
[package]
name = \"app\"
version = \"0.1.0\"

# keep lint table untouched
[lint]
unused_variable = \"warn\"
";
    write_file(&app.join("carrot.toml"), initial_manifest);
    write_file(&app.join("src/main.ct"), "fn main() {}\n");

    // Add target-scoped foreign dependencies for all four registries on a non-host platform.
    // Because the platform does not match the host, no registry network request is made.
    for args in [
        vec!["add", "jslib", "--foreign", "npm", "--version", "^5.0.0", "--target", other, "--offline"],
        vec![
            "add",
            "pylib",
            "--foreign",
            "pypi",
            "--version",
            "0.116.1",
            "--foreign-option",
            "python=\"3.12.16\"",
            "--target",
            other,
            "--offline",
        ],
        vec!["add", "rslib", "--foreign", "crates", "--version", "^1.0", "--target", other, "--offline"],
        vec![
            "add",
            "jvmlib",
            "--foreign",
            "maven",
            "--package",
            "io.ktor:ktor-server-core-jvm",
            "--version",
            "3.2.3",
            "--target",
            other,
            "--offline",
        ],
    ] {
        let out = carrot(&args, &app, &home);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    }

    // Replace an existing entry in the same target foreign table in place.
    let replace = carrot(
        &["add", "jslib", "--foreign", "npm", "--version", "5.1.0", "--target", other, "--offline"],
        &app,
        &home,
    );
    assert!(replace.status.success(), "{}", stderr(&replace));
    assert!(stdout(&replace).contains("Replaced foreign dependency `jslib`"), "{}", stdout(&replace));

    let manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    assert!(manifest.contains("# keep lint table untouched\n[lint]\nunused_variable = \"warn\""), "{manifest}");
    assert!(manifest.contains(&format!("[target.{other}.foreign.npm]\njslib = \"5.1.0\"")), "{manifest}");
    assert!(
        manifest.contains(&format!(
            "[target.{other}.foreign.pypi]\npylib = {{ version = \"0.116.1\", python = \"3.12.16\" }}"
        )),
        "{manifest}"
    );
    assert!(manifest.contains(&format!("[target.{other}.foreign.crates]\nrslib = \"^1.0\"")), "{manifest}");
    assert!(
        manifest.contains(&format!(
            "[target.{other}.foreign.maven]\njvmlib = {{ package = \"io.ktor:ktor-server-core-jvm\", version = \"3.2.3\" }}"
        )),
        "{manifest}"
    );

    // Invalid targets, repeated platform targets, and cross-table collisions leave files untouched.
    let before_manifest = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    let before_lock = std::fs::read_to_string(app.join("carrot.lock")).unwrap();
    for (args, expected_code, needle) in [
        (vec!["add", "bad", "--foreign", "npm", "--version", "1.0.0", "--target", "bogus"], 2, "unknown target"),
        (
            vec!["add", "bad", "--foreign", "npm", "--version", "1.0.0", "--target", host, "--target", other],
            2,
            "at most one platform `--target`",
        ),
        (
            vec!["add", "jslib", "--foreign", "npm", "--version", "2.0.0", "--target", host],
            1,
            &format!("[target.{other}.foreign.npm]"),
        ),
    ] {
        let out = carrot(&args, &app, &home);
        assert_eq!(out.status.code(), Some(expected_code), "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(needle), "{args:?}: {}", stderr(&out));
        assert_eq!(std::fs::read_to_string(app.join("carrot.toml")).unwrap(), before_manifest);
        assert_eq!(std::fs::read_to_string(app.join("carrot.lock")).unwrap(), before_lock);
    }

    // `carrot check` succeeds on the host because none of the non-host foreign dependencies are active.
    let check = carrot(&["check", "--offline"], &app, &home);
    assert!(check.status.success(), "{}", stderr(&check));

    // Removing a target-scoped foreign dependency works and keeps unrelated tables and comments.
    let removed = carrot(&["remove", "jslib", "--foreign", "npm", "--offline"], &app, &home);
    assert!(removed.status.success(), "{}", stderr(&removed));
    let after = std::fs::read_to_string(app.join("carrot.toml")).unwrap();
    assert!(!after.contains("jslib ="), "{after}");
    assert!(after.contains("# keep lint table untouched\n[lint]\nunused_variable = \"warn\""), "{after}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn target_selection_flags() {
    let root = temp_dir("355");
    let home = root.join("home");
    let app = root.join("app");
    write_file(&app.join("carrot.toml"), "[package]\nname = \"dual\"\nversion = \"0.1.0\"\n");
    write_file(&app.join("src/main.ct"), "fn main() { println(\"main\") }\n");
    write_file(&app.join("src/bin/extra.ct"), "fn main() { println(\"extra\") }\n");
    write_file(&app.join("examples/demo.ct"), "fn main() { println(\"demo\") }\n");
    write_file(&app.join("tests/it.ct"), "test \"it works\" {\n    assert(1 == 1)?\n}\n");
    write_file(&app.join("benches/b.ct"), "bench \"b\" {\n    let _ = 1\n}\n");

    // `run --bin` names one binary; a typo suggests the closest (issues #355, #364).
    let out = carrot(&["run", "--bin", "extra"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out).trim(), "extra");
    let out = carrot(&["run", "--bin", "exta"], &app, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("did you mean `extra`?"), "{text}");
    assert!(text.contains("its binaries are: dual, extra"), "{text}");

    // `build --bins` builds every binary; `build --bin <name> -o` exactly one.
    let out = carrot(&["build", "--bins"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(exe(&app.join("dual")).is_file(), "main binary missing");
    assert!(exe(&app.join("extra")).is_file(), "extra binary missing");
    let only = root.join("only");
    let out = carrot(&["build", "--bin", "extra", "-o", only.to_str().unwrap()], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(only.is_file() || exe(&only).is_file(), "-o output missing beside {}", only.display());

    // Conflicting selections are usage errors.
    let out = carrot(&["build", "--bin", "extra", "--bins"], &app, &home);
    assert_eq!(out.status.code(), Some(2));
    let out = carrot(&["run", "--all-targets"], &app, &home);
    assert_eq!(out.status.code(), Some(2));

    // `check --all-targets` checks the binaries, the example, the integration test, and the bench.
    let out = carrot(&["check", "--all-targets"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("checking bin extra"), "{}", stderr(&out));

    // Two broken targets both report, and the summary names them (per-target errors, BT11).
    write_file(&app.join("examples/demo.ct"), "fn main( {\n");
    write_file(&app.join("benches/b.ct"), "bench \"b\" {\n    let _ = nope\n}\n");
    let out = carrot(&["check", "--all-targets"], &app, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("example demo") && text.contains("bench b"), "{text}");
    assert!(text.contains("targets failed: example demo, bench b"), "{text}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_lib_runs_only_the_library_tests() {
    let root = temp_dir("355-lib");
    let home = root.join("home");
    let app = root.join("app");
    write_file(&app.join("carrot.toml"), "[package]\nname = \"mathlib\"\nversion = \"0.1.0\"\n");
    write_file(
        &app.join("src/lib.ct"),
        "fn double(x: i64): i64 {\n    x * 2\n}\n\ntest \"unit double\" {\n    assert(double(3) == 6)?\n}\n",
    );
    write_file(
        &app.join("tests/integration.ct"),
        "use mathlib.double\n\ntest \"integration double\" {\n    assert(double(10) == 20)?\n}\n",
    );
    // A doc comment with a code block is a doc test the default run includes.
    write_file(
        &app.join("src/lib.ct"),
        "/// Doubles.\n///\n/// ```\n/// use mathlib.double\n/// fn main() { println(\"{double(2)}\") }\n/// ```\nfn double(x: i64): i64 {\n    x * 2\n}\n\ntest \"unit double\" {\n    assert(double(3) == 6)?\n}\n",
    );

    let all = carrot(&["test", "--list"], &app, &home);
    assert!(all.status.success(), "{}", stderr(&all));
    assert!(stdout(&all).contains("integration double"), "{}", stdout(&all));

    let lib = carrot(&["test", "--lib", "--list"], &app, &home);
    assert!(lib.status.success(), "{}", stderr(&lib));
    let listed = stdout(&lib);
    assert!(listed.contains("unit double"), "{listed}");
    assert!(!listed.contains("integration double"), "{listed}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn frozen_refuses_to_update_the_lockfile() {
    let root = temp_dir("357");
    let home = root.join("home");
    library(&root.join("lib"), "lib", "0.1.0", "fn f(): i64 { 1 }\n");
    let app = root.join("app");
    write_file(&app.join("carrot.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\n");
    write_file(&app.join("src/main.ct"), "fn main() {}\n");
    let out = carrot(&["add", "lib", "--path", "../lib"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    let lock_before = std::fs::read_to_string(app.join("carrot.lock")).unwrap();

    // The library moves to 0.2.0: the lockfile is stale.
    library(&root.join("lib"), "lib", "0.2.0", "fn f(): i64 { 1 }\n");
    let out = carrot(&["check", "--frozen"], &app, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("--locked/--frozen forbids updating it"), "{text}");
    assert!(text.contains("`lib` is version 0.2.0 but carrot.lock records 0.1.0"), "{text}");
    assert!(text.contains("`carrot update`"), "{text}");
    assert_eq!(std::fs::read_to_string(app.join("carrot.lock")).unwrap(), lock_before, "--frozen wrote the lockfile");

    // Without the flag the lockfile is brought up to date.
    let out = carrot(&["check"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(std::fs::read_to_string(app.join("carrot.lock")).unwrap().contains("0.2.0"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn patch_override_replaces_a_dependency() {
    let root = temp_dir("383");
    let home = root.join("home");
    library(&root.join("liborig"), "lib", "0.1.0", "fn value(): i64 { 1 }\n");
    library(&root.join("libfork"), "lib", "0.1.1", "fn value(): i64 { 2 }\n");
    let app = root.join("app");
    write_file(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlib = { path = \"../liborig\" }\n\n\
         [patch]\nlib = { path = \"../libfork\" }\ngone = { path = \"../libfork\" }\n",
    );
    write_file(&app.join("src/main.ct"), "use lib.value\n\nfn main() { println(\"{value()}\") }\n");

    let out = carrot(&["run"], &app, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out).trim(), "2", "the patch, not the original, ran");
    let text = stderr(&out);
    assert!(text.contains("warning: "), "{text}");
    assert!(text.contains("`[patch]` entry `gone`"), "{text}");
    assert!(text.contains("is not used"), "{text}");

    let lock = std::fs::read_to_string(app.join("carrot.lock")).expect("a patched graph is pinned");
    assert!(lock.contains("source = \"patch\""), "{lock}");
    assert!(lock.contains("0.1.1"), "{lock}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn publish_checks_metadata_dirty_tree_and_semver() {
    let root = temp_dir("358");
    let home = root.join("home");
    let reg = root.join("registry");
    let pkg = root.join("widge");
    let manifest = |license: bool| {
        let mut text = String::from("[package]\nname = \"widge\"\nversion = \"0.1.0\"\ndescription = \"A widget\"\n");
        if license {
            text.push_str("license = \"MIT\"\nrepository = \"https://example.com/widge\"\n");
        }
        text
    };
    write_file(&pkg.join("carrot.toml"), &manifest(true));
    write_file(&pkg.join("src/lib.ct"), "fn hello(): i64 { 42 }\nfn gone(): i64 { 1 }\n");
    write_file(&pkg.join("README.md"), "# widge\n");
    write_file(&pkg.join(".gitignore"), "target/\n");
    git(&["init", "-b", "main"], &pkg);
    git(&["add", "."], &pkg);
    git(&["commit", "-m", "v1"], &pkg);

    // The dry run lists exactly what would be uploaded (issue #358).
    let dry = carrot(&["publish", "--dry-run"], &pkg, &home);
    assert!(dry.status.success(), "{}", stderr(&dry));
    let listed = stdout(&dry);
    assert!(listed.contains("Verified widge@0.1.0"), "{listed}");
    assert!(listed.contains("Would publish"), "{listed}");
    assert!(listed.contains("src/lib.ct"), "{listed}");
    assert!(listed.contains("README.md"), "{listed}");

    // Missing license/metadata is an error naming the line to add.
    write_file(&pkg.join("carrot.toml"), &manifest(false));
    let out = carrot(&["publish", "--dry-run", "--allow-dirty"], &pkg, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("has no `[package] license`"), "{text}");
    assert!(text.contains("license = \"MIT\""), "{text}");
    write_file(&pkg.join("carrot.toml"), &manifest(true));

    // A dirty tree refuses; --allow-dirty publishes anyway.
    write_file(&pkg.join("src/lib.ct"), "fn hello(): i64 { 42 }\nfn gone(): i64 { 1 }\n// touched\n");
    let out = carrot(&["publish", "--dry-run"], &pkg, &home);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("uncommitted changes"), "{}", stderr(&out));
    assert!(stderr(&out).contains("--allow-dirty"), "{}", stderr(&out));

    // Publish 0.1.0, then a patch bump that removes a public function: the semver lint warns (issue #359)
    // but the publish succeeds.
    let login = carrot(&["login", "secret-token"], &pkg, &home);
    assert!(login.status.success(), "{}", stderr(&login));
    let first = carrot(&["publish", "--registry", reg.to_str().unwrap(), "--allow-dirty"], &pkg, &home);
    assert!(first.status.success(), "{}", stderr(&first));
    assert!(stdout(&first).contains("Published widge@0.1.0"));

    write_file(&pkg.join("carrot.toml"), &manifest(true).replace("0.1.0", "0.1.1"));
    write_file(&pkg.join("src/lib.ct"), "fn hello(): i64 { 43 }\n");
    let second = carrot(&["publish", "--registry", reg.to_str().unwrap(), "--allow-dirty"], &pkg, &home);
    assert!(second.status.success(), "{}", stderr(&second));
    let text = stderr(&second);
    assert!(text.contains("warning: "), "{text}");
    assert!(text.contains("breaking API change under a patch bump from 0.1.0 to 0.1.1"), "{text}");
    assert!(text.contains("fn gone was removed"), "{text}");

    // An HTTP registry is named as unsupported, with the format that is (issue #361).
    let out = carrot(&["search", "widge", "--registry", "https://example.com/reg"], &pkg, &home);
    assert!(!out.status.success());
    let text = stderr(&out);
    assert!(text.contains("HTTP registry"), "{text}");
    assert!(text.contains("not supported yet"), "{text}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn registry_owner_logout_info_and_uninstall_commands() {
    let root = temp_dir("473");
    let home = root.join("home");
    let registry = root.join("registry");
    let app = root.join("app");
    std::fs::create_dir_all(&app).unwrap();
    write_file(
        &registry.join("index/widget.json"),
        r#"[{"name":"widget","version":"1.2.3","checksum":"sha256:abc","description":"A useful widget","yanked":false,"archive":"archives/widget-1.2.3.tar"},{"name":"widget","version":"1.3.0","checksum":"sha256:def","description":"A newer widget","yanked":true,"archive":"archives/widget-1.3.0.tar"}]"#,
    );

    let logged_in = carrot(&["login", "secret"], &app, &home);
    assert!(logged_in.status.success(), "{}", stderr(&logged_in));
    let extra_login = carrot(&["login", "other-secret", "--registry", "extra"], &app, &home);
    assert!(extra_login.status.success(), "{}", stderr(&extra_login));
    let extra_logout = carrot(&["logout", "--registry", "extra"], &app, &home);
    assert!(extra_logout.status.success(), "{}", stderr(&extra_logout));
    assert!(home.join("credentials.toml").is_file(), "logging out of one registry preserves other credentials");
    let add = carrot(&["owner", "add", "widget", "alice", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(add.status.success(), "{}", stderr(&add));
    assert_eq!(stdout(&add), "Updated owners for widget\n");
    let listed = carrot(&["owner", "list", "widget", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert_eq!(stdout(&listed), "alice\n");
    let info = carrot(&["info", "widget", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(info.status.success(), "{}", stderr(&info));
    assert_eq!(stdout(&info), "widget v1.2.3\nA useful widget\nchecksum: sha256:abc\nowners: alice\n");
    let remove = carrot(&["owner", "remove", "widget", "alice", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(remove.status.success(), "{}", stderr(&remove));
    let missing_owner =
        carrot(&["owner", "remove", "widget", "alice", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(!missing_owner.status.success());
    assert!(stderr(&missing_owner).contains("owner `alice` is not listed"));
    let unknown = carrot(&["info", "missing", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(!unknown.status.success());
    assert!(stderr(&unknown).contains("package `missing` not found"));
    let bad_owner = carrot(&["owner", "rename", "widget"], &app, &home);
    assert_eq!(bad_owner.status.code(), Some(2));
    assert!(stderr(&bad_owner).contains("unknown owner action `rename`"));
    let no_owner_package = carrot(&["owner", "list", "missing", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(!no_owner_package.status.success());
    assert!(stderr(&no_owner_package).contains("package `missing` not found"));
    assert_eq!(carrot(&["owner"], &app, &home).status.code(), Some(2));
    assert_eq!(carrot(&["info"], &app, &home).status.code(), Some(2));

    let bin_dir = home.join("bin");
    let binary = exe(&bin_dir.join("widget-tool"));
    write_file(&binary, "fixture binary");
    write_file(
        &home.join("installed.toml"),
        &format!(
            "[[package]]\nname = \"widget\"\nversion = \"1.2.3\"\nsource = \"path+/fixture\"\nbins = [\"{}\"]\n",
            binary.file_name().unwrap().to_string_lossy()
        ),
    );
    let uninstalled = carrot(&["uninstall", "widget"], &app, &home);
    assert!(uninstalled.status.success(), "{}", stderr(&uninstalled));
    assert_eq!(stdout(&uninstalled), "Uninstalled widget\n");
    assert!(!binary.exists());
    let absent_install = carrot(&["uninstall", "widget"], &app, &home);
    assert!(!absent_install.status.success());
    assert!(stderr(&absent_install).contains("package `widget` is not installed"));
    assert_eq!(carrot(&["uninstall"], &app, &home).status.code(), Some(2));

    let logged_out = carrot(&["logout"], &app, &home);
    assert!(logged_out.status.success(), "{}", stderr(&logged_out));
    assert_eq!(stdout(&logged_out), "Removed saved registry credentials\n");
    let no_credentials = carrot(&["logout"], &app, &home);
    assert!(no_credentials.status.success(), "{}", stderr(&no_credentials));
    assert_eq!(stdout(&no_credentials), "No saved registry credentials\n");
    let unexpected_logout_arg = carrot(&["logout", "extra"], &app, &home);
    assert_eq!(unexpected_logout_arg.status.code(), Some(2));
    let unauthorized =
        carrot(&["owner", "add", "widget", "bob", "--registry", registry.to_str().unwrap()], &app, &home);
    assert!(!unauthorized.status.success());
    assert!(stderr(&unauthorized).contains("no registry token found"));

    let _ = std::fs::remove_dir_all(&root);
}

/// Only a native caller can supply ill-formed UTF-16. The generated program must keep valid UTF-8,
/// every argument boundary, and the original Unicode executable name even on an ANSI-code-page host.
#[cfg(windows)]
#[test]
fn windows_command_line_keeps_wide_arguments_and_replaces_isolated_surrogates() {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};

    let root = temp_dir("wide-argv");
    let exe = root.join("é日本🥕.exe");
    write_file(&root.join("args.ct"), "fn main() { for arg in env.args() { println(arg) } }\n");
    let build = carrot(&["build", "args.ct", "-o", "é日本🥕.exe"], &root, &root.join("home"));
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    let out = Command::new(&exe)
        .arg(OsString::from_wide(&[0x0041, 0xD800, 0x0042, 0xDC00, 0x0043]))
        .args(["", "é日本 🥕", r#"a \"b\"\\"#])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let mut lines = stdout.lines();
    assert!(lines.next().unwrap().ends_with("é日本🥕.exe"), "{stdout}");
    assert_eq!(lines.collect::<Vec<_>>(), ["A�B�C", "", "é日本 🥕", r#"a \"b\"\\"#]);
    std::fs::remove_dir_all(root).unwrap();
}

/// Issue #2102: a baseline of a `benches/` target belongs to its package, survives the next run, and is shared with a
/// run of the whole package.
#[test]
fn issue_2102_a_bench_target_baseline_survives_the_next_run() {
    let dir = temp_dir("bench-baseline");
    let home = temp_dir("bench-baseline-home");
    let package = |root: &Path, name: &str| {
        write_file(&root.join("carrot.toml"), &format!("[package]\nname = \"{name}\"\nedition = \"2027\"\n"));
        write_file(&root.join("src/lib.ct"), "fn one(): i32 {\n    1\n}\n");
        for target in ["a", "b"] {
            write_file(
                &root.join(format!("benches/{target}.ct")),
                &format!("use {name}\n\nbench \"one\" {{\n    {name}.one()\n}}\n"),
            );
        }
    };
    let quick = ["--warmup", "1", "--sample-count", "2", "--sample-time", "1"];
    let bench = |target: &str, options: &[&str]| {
        let args: Vec<&str> = ["bench", target].iter().chain(&quick).chain(options).copied().collect();
        carrot(&args, &dir, &home)
    };
    let ok = |out: &Output| assert!(out.status.success(), "{}{}", stdout(out), stderr(out));

    let app = dir.join("app");
    package(&app, "app");
    ok(&bench("app", &["--bench", "a", "--save-baseline", "x"]));
    let file = app.join("target/carrot/bench/x.json");
    assert!(file.is_file(), "the baseline is not in the package's target directory");
    // The second target has a bench of the same name, and does not take the place of the first.
    ok(&bench("app", &["--bench", "b", "--save-baseline", "x"]));
    let text = std::fs::read_to_string(&file).unwrap();
    for key in ["\"app::benches::a::one\"", "\"app::benches::b::one\""] {
        assert!(text.contains(key), "{key} is missing: {text}");
    }
    for options in [&["--bench", "a", "--baseline", "x"][..], &["--baseline", "x"][..]] {
        let out = bench("app", options);
        ok(&out);
        let text = stdout(&out);
        assert!(text.contains("baseline x:") && !text.contains("new (not in the baseline)"), "{text}");
    }
    let missing = bench("app", &["--bench", "a", "--baseline", "y"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(stderr(&missing).contains("no baseline named `y`"), "{}", stderr(&missing));

    // A member's baseline is in the workspace's target directory.
    let root = dir.join("ws");
    write_file(&root.join("carrot.toml"), "[workspace]\nmembers = [\"packages/*\"]\n");
    package(&root.join("packages/lib"), "lib");
    ok(&bench("ws/packages/lib", &["--bench", "a", "--save-baseline", "x"]));
    assert!(root.join("target/carrot/bench/x.json").is_file());
    let out = bench("ws/packages/lib", &["--bench", "a", "--baseline", "x"]);
    ok(&out);
    assert!(!stdout(&out).contains("new (not in the baseline)"), "{}", stdout(&out));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&home);
}
