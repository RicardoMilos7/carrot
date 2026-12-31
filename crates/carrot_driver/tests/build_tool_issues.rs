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

/// Issue #2290: checking a named example uses its owning package context,
/// not an independent file or every other example, and cannot execute main.
#[test]
fn check_named_example_with_owning_library_and_path_dependency() {
    let root = temp_dir("2290");
    let home = root.join("home");
    let lib = root.join("lib");
    let sibling = root.join("sibling");
    write_file(
        &lib.join("carrot.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\n[dependencies]\nsibling = { path = \"../sibling\" }\n",
    );
    write_file(&sibling.join("carrot.toml"), "[package]\nname = \"sibling\"\nversion = \"0.1.0\"\n");
    write_file(&sibling.join("src/lib.ct"), "fn answer(): i32 { 42 }\n");
    write_file(
        &lib.join("src/lib.ct"),
        "use sibling.answer\nuse math.Vec3f\nfn local(): i32 { answer() + Vec3f.new(1.0, 0.0, 0.0).x as i32 }\n",
    );
    write_file(
        &lib.join("examples/selected.ct"),
        "use sample.local\nuse sibling.answer\nfn main() { assert_eq(local(), answer() + 1)\n panic(\"must not execute the example\") }\n",
    );
    write_file(&lib.join("examples/broken.ct"), "fn main() { deliberately_missing() }\n");
    let updated = carrot(&["update", "."], &lib, &home);
    assert!(updated.status.success(), "{}", stderr(&updated));
    let before = std::fs::read(lib.join("carrot.lock")).unwrap();
    let selected = carrot(&["check", "--example", "selected", "--locked", "--offline"], &lib, &home);
    assert!(selected.status.success(), "{}{}", stdout(&selected), stderr(&selected));
    assert!(!stdout(&selected).contains("must not execute"));
    assert_eq!(std::fs::read(lib.join("carrot.lock")).unwrap(), before);
    assert!(!exe(&lib.join("target/carrot/debug/examples/selected")).is_file());

    let broken = carrot(&["check", "--example", "broken", "--locked"], &lib, &home);
    assert!(!broken.status.success());
    assert!(stderr(&broken).contains("deliberately_missing"), "{}", stderr(&broken));
    let missing = carrot(&["check", "--example", "missing"], &lib, &home);
    assert!(!missing.status.success());
    assert!(stderr(&missing).contains("available: broken, selected"), "{}", stderr(&missing));
    for conflict in [&["--all-targets"][..], &["--lib"][..], &["--bin", "bin"][..], &["--tests"][..]] {
        let mut args = vec!["check", "--example", "selected"];
        args.extend_from_slice(conflict);
        let invalid = carrot(&args, &lib, &home);
        assert_eq!(invalid.status.code(), Some(2), "{args:?}: {}", stderr(&invalid));
    }

    let _ = std::fs::remove_dir_all(&root);
}

/// Issue #2319: genuine compiler archive files in an overridden store
/// can be reported and pruned without removing source or active writers.
#[test]
fn shared_archive_maintenance_is_dry_run_safe_and_rebuilds_offline() {
    use std::fs::{File, OpenOptions};
    use std::time::{Duration, SystemTime};

    let root = temp_dir("2319");
    let app = root.join("app");
    let home = root.join("home");
    let cache = root.join("archive store");
    write_file(&app.join("carrot.toml"), "[package]\nname = \"archive_maintenance\"\nversion = \"0.1.0\"\n");
    write_file(
        &app.join("src/main.ct"),
        "use json\nfn main() { let n = 42\n println(\"{json.to_string(&n).unwrap()}\") }\n",
    );
    write_file(&app.join("vendor/keep.txt"), "keep source");
    write_file(&home.join("git/keep.txt"), "keep git checkout");
    let run = |args: &[&str], cache_dir: &Path| {
        Command::new(env!("CARGO_BIN_EXE_carrot"))
            .args(args)
            .current_dir(&app)
            .env("CARROT_HOME", &home)
            .env("CARROT_STD_CACHE_DIR", cache_dir)
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_MAKE_BUNDLE")
            .output()
            .expect("run carrot")
    };
    let build = &["run", "--backend", "llvm", "--offline"];
    let first = run(build, &cache);
    assert!(first.status.success(), "{}", stderr(&first));
    assert_eq!(stdout(&first).trim(), "42");

    let libraries = cache.join("libraries");
    let mut published = Vec::new();
    for dir in [&cache, &libraries] {
        for item in std::fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let path = item.path();
            let name = path.file_name().unwrap().to_string_lossy();
            if !name.starts_with('.')
                && path.is_file()
                && matches!(
                    path.extension().and_then(|e| e.to_str()),
                    Some("ctlib" | "bstd" | "bundle" | "code" | "a" | "lib")
                )
            {
                published.push(path);
            }
        }
    }
    assert!(published.iter().any(|p| p.extension().unwrap() == "ctlib"), "{published:?}");
    assert!(published.iter().any(|p| p.extension().unwrap() == "code"), "{published:?}");
    assert!(
        published.iter().any(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("a" | "lib"))),
        "{published:?}"
    );
    let old = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    for file in &published {
        OpenOptions::new().write(true).open(file).unwrap().set_modified(old).unwrap();
    }
    let recent = cache.join("std-0000000000000000.bstd");
    let temporary = libraries.join(".99-1.std-0000000000000000.ctlib");
    let unrelated = libraries.join("user-keep.txt");
    write_file(&recent, "recent");
    write_file(&temporary, "writer");
    write_file(&unrelated, "user");

    let preview = run(&["clean", "--archives", "--dry-run"], &cache);
    assert!(preview.status.success(), "{}", stderr(&preview));
    let report = stdout(&preview);
    assert!(
        report.contains("archive store")
            && report.contains("checked snapshots")
            && report.contains("compiled artifacts")
            && report.contains("Dry run"),
        "{report}"
    );
    assert!(published.iter().all(|f| f.is_file()));
    assert!(recent.is_file() && temporary.is_file() && unrelated.is_file());

    let lease = File::options().read(true).write(true).open(cache.join(".archive-cache.lock")).unwrap();
    lease.lock_shared().unwrap();
    let busy = run(&["clean", "--archives"], &cache);
    assert!(!busy.status.success());
    assert!(stderr(&busy).contains("in use"), "{}", stderr(&busy));
    assert!(published.iter().all(|f| f.is_file()));
    drop(lease);

    let pruned = run(&["clean", "--archives"], &cache);
    assert!(pruned.status.success(), "{}{}", stdout(&pruned), stderr(&pruned));
    assert!(stdout(&pruned).contains("Removed (logical file bytes)"), "{}", stdout(&pruned));
    assert!(published.iter().all(|f| !f.exists()), "{published:?}");
    assert!(recent.is_file() && temporary.is_file() && unrelated.is_file());
    assert!(app.join("vendor/keep.txt").is_file() && home.join("git/keep.txt").is_file());

    // Force a new compile, not a reuse of the project's executable cache.
    let _ = std::fs::remove_dir_all(app.join("target"));
    let rebuilt = run(build, &cache);
    assert!(rebuilt.status.success(), "{}{}", stdout(&rebuilt), stderr(&rebuilt));
    assert_eq!(stdout(&rebuilt).trim(), stdout(&first).trim());
    assert!(published.iter().any(|f| f.is_file()), "no regenerated archive files");

    let shipped = root.join("installed");
    write_file(&shipped.join("compiler"), "release identity");
    let release_archive = shipped.join("libraries/std-1234567890123456.ctlib");
    write_file(&release_archive, "distribution archive");
    OpenOptions::new().write(true).open(&release_archive).unwrap().set_modified(old).unwrap();
    let forbidden = run(&["clean", "--archives"], &shipped);
    assert!(!forbidden.status.success());
    assert!(stderr(&forbidden).contains("installed distribution"), "{}", stderr(&forbidden));
    assert_eq!(std::fs::read_to_string(release_archive).unwrap(), "distribution archive");
    let _ = std::fs::remove_dir_all(root);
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
        write_file(&root.join("carrot.toml"), &format!("[package]\nname = \"{name}\"\n"));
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

/// A virtual workspace with the members `names`; `p` also has an example, a bench, and two integration suites. Its
/// library uses the official `math` package, so its lockfile records a dependency.
fn suite_workspace(root: &Path, names: &[&str]) {
    let members: Vec<String> = names.iter().map(|n| format!("\"{n}\"")).collect();
    write_file(&root.join("carrot.toml"), &format!("[workspace]\nmembers = [{}]\n", members.join(", ")));
    for name in names {
        library(
            &root.join(name),
            name,
            "0.1.0",
            &format!(
                "use math.Vec3f\n\nfn value(): f32 {{\n    Vec3f.new(1.0, 0.0, 0.0).x\n}}\n\n\
                 test \"library of {name}\" {{\n    assert(true)?\n}}\n"
            ),
        );
    }
    let p = root.join("p");
    write_file(&p.join("tests/only.ct"), "use p.value\n\ntest \"selected\" {\n    assert(value() == 1.0)?\n}\n");
    write_file(&p.join("tests/other.ct"), "test \"another suite\" {\n    assert(true)?\n}\n");
    write_file(&p.join("examples/small.ct"), "use p.value\n\nfn main() {\n    println(\"{value()}\")\n}\n");
    write_file(&p.join("benches/speed.ct"), "use p.value\n\nbench \"value\" {\n    value()\n}\n");
}

/// Issue #2120: `-p` picks the member and `--test` one of its suites; the library's own tests, the other suites, and
/// the other members stay out.
#[test]
fn a_workspace_selection_composes_with_a_named_test_suite() {
    let root = temp_dir("2120");
    let home = root.join("home");
    for (label, names) in [("one", &["p"][..]), ("two", &["p", "q"][..])] {
        let ws = root.join(label);
        suite_workspace(&ws, names);
        let listed = carrot(&["test", ".", "-p", "p", "--test", "only", "--list"], &ws, &home);
        assert!(listed.status.success(), "{}", stderr(&listed));
        assert_eq!(stdout(&listed).replace("\r\n", "\n"), "selected\n1 test\n", "{label}");
        for extra in [&[][..], &["--release"][..], &["--profile", "bench"][..]] {
            let mut args = vec!["test", ".", "-p", "p", "--test", "only"];
            args.extend_from_slice(extra);
            let ran = carrot(&args, &ws, &home);
            assert!(ran.status.success(), "{args:?}: {}{}", stdout(&ran), stderr(&ran));
            assert!(stdout(&ran).contains("1 passed, 0 failed"), "{args:?}: {}", stdout(&ran));
        }
        let unknown = carrot(&["test", ".", "-p", "p", "--test", "nosuch"], &ws, &home);
        assert!(!unknown.status.success());
        assert!(
            stderr(&unknown).contains("no integration test `nosuch` found (available: only, other)"),
            "{}",
            stderr(&unknown)
        );
    }
}

/// Issue #2123: an example, a suite, and a bench are built with the lockfile of the package that owns them, so
/// `--locked` accepts them while that lockfile is current and refuses them once it is stale.
#[test]
fn locked_targets_use_the_lockfile_of_their_package() {
    let root = temp_dir("2123");
    let home = root.join("home");
    for (label, names) in [("one", &["p"][..]), ("two", &["p", "q"][..])] {
        let ws = root.join(label);
        suite_workspace(&ws, names);
        let updated = carrot(&["update", "."], &ws, &home);
        assert!(updated.status.success(), "{}", stderr(&updated));
        let lock = std::fs::read(ws.join("carrot.lock")).unwrap();
        let commands: &[&[&str]] = &[
            &["check", ".", "--workspace", "--locked"],
            &["check", "p", "--all-targets", "--locked"],
            &["check", ".", "-p", "p", "--example", "small", "--locked"],
            &["build", "p", "--example", "small", "--locked", "-o", "small_example"],
            &["run", "p", "--example", "small", "--locked"],
            &["test", ".", "-p", "p", "--test", "only", "--locked"],
            &["bench", "p", "--bench", "speed", "--list", "--locked"],
        ];
        for args in commands {
            let out = carrot(args, &ws, &home);
            assert!(out.status.success(), "{label} {args:?}: {}{}", stdout(&out), stderr(&out));
        }
        assert_eq!(std::fs::read(ws.join("carrot.lock")).unwrap(), lock, "`--locked` changed the lockfile");

        // The member moves on and the lockfile does not: every target is refused.
        write_file(&ws.join("p/carrot.toml"), "[package]\nname = \"p\"\nversion = \"0.2.0\"\n");
        for args in &commands[1..] {
            let out = carrot(args, &ws, &home);
            assert!(!out.status.success(), "{label} {args:?} accepted a stale lockfile");
            assert!(stderr(&out).contains("carrot.lock is out of date"), "{args:?}: {}", stderr(&out));
        }
        assert_eq!(std::fs::read(ws.join("carrot.lock")).unwrap(), lock);
    }
}

/// Issue #2119: `carrot lint --target` checks with the target's facts, and with the features `carrot check` takes.
#[test]
fn lint_checks_with_the_facts_of_its_target() {
    let root = temp_dir("2119");
    let home = root.join("home");
    write_file(&root.join("browser.ct"), "js fn add(x: i32): i32 {\n    x + 1\n}\n\nfn main() {}\n");
    let browser = carrot(&["lint", "browser.ct", "--target", "wasm32-browser"], &root, &home);
    assert!(browser.status.success(), "{}{}", stdout(&browser), stderr(&browser));
    let native = carrot(&["lint", "browser.ct"], &root, &home);
    assert!(stderr(&native).contains("E0162"), "{}", stderr(&native));

    // Each constant divides by zero on one target only, so the finding names the target the program was checked for.
    let systems = ["Android", "Ios", "Wasi", "Linux", "Windows"];
    let mut facts = "use std.target\n\n".to_string();
    for os in systems {
        facts.push_str(&format!(
            "const {}: i32 = 10 / (if target.os == target.Os.{os} {{ 0 }} else {{ 1 }})\n",
            os.to_uppercase()
        ));
    }
    facts.push_str("\nfn main() {\n    println(\"{ANDROID + IOS + WASI + LINUX + WINDOWS}\")\n}\n");
    write_file(&root.join("facts.ct"), &facts);
    for (triple, os) in [
        ("aarch64-linux-android", "Android"),
        ("aarch64-apple-ios", "Ios"),
        ("wasm32-wasi", "Wasi"),
        ("x86_64-unknown-linux-gnu", "Linux"),
        ("x86_64-pc-windows-msvc", "Windows"),
    ] {
        let line = 3 + systems.iter().position(|s| *s == os).unwrap();
        let out = carrot(&["lint", "facts.ct", "--target", triple], &root, &home);
        let text = stderr(&out);
        assert_eq!(text.matches("error[E0222]").count(), 1, "{triple}: {text}");
        assert!(text.contains(&format!("facts.ct:{line}:")), "{triple}: {text}");
    }

    let unknown = carrot(&["lint", "browser.ct", "--target", "nope"], &root, &home);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(stderr(&unknown).contains("`nope` is not a target this compiler supports"), "{}", stderr(&unknown));

    // A member of a workspace, and a dependency that only one target has.
    write_file(&root.join("ws/carrot.toml"), "[workspace]\nmembers = [\"app\"]\n");
    library(&root.join("ws/web"), "web", "0.1.0", "fn title(): i32 {\n    7\n}\n");
    write_file(
        &root.join("ws/app/carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[features]\nextra = []\n\n\
         [target.browser.dependencies]\nweb = { path = \"../web\" }\n",
    );
    write_file(
        &root.join("ws/app/src/main.ct"),
        "use web.title\n\njs fn shown(): i32 {\n    title()\n}\n\nfn main() {}\n",
    );
    let ws = root.join("ws");
    let member = carrot(&["lint", "app", "--target", "wasm32-browser", "--features", "extra"], &ws, &home);
    assert!(member.status.success(), "{}{}", stdout(&member), stderr(&member));
    let bad_feature = carrot(&["lint", "app", "--target", "wasm32-browser", "--features", "absent"], &ws, &home);
    assert!(!bad_feature.status.success());

    // `--fix` runs for the target too.
    write_file(&root.join("unused.ct"), "js fn shown(): i32 {\n    let unused = 1\n    7\n}\n\nfn main() {}\n");
    let fixed = carrot(&["lint", "unused.ct", "--target", "wasm32-browser", "--fix"], &root, &home);
    assert!(!stderr(&fixed).contains("error["), "{}", stderr(&fixed));
    let text = std::fs::read_to_string(root.join("unused.ct")).unwrap();
    assert!(text.contains("let _unused = 1"), "{text}");
}

/// Issue #2126: the counters do not depend on how the test program was split for code generation.
#[test]
fn test_metrics_count_allocations_in_every_codegen_layout() {
    let root = temp_dir("2126");
    let home = root.join("home");
    write_file(
        &root.join("counts.ct"),
        "test \"thread\" {\n    let t = thread.spawn(|| 42)\n    assert_eq(t.join(), 42)?\n}\n\n\
         test \"normal\" {\n    let mut l = List<i32>.with_capacity(8)\n    l.push(42)\n    assert_eq(l[0], 42)?\n}\n\n\
         test \"none\" {\n    assert(true)?\n}\n",
    );
    for profile in [&[][..], &["--release"][..]] {
        for name in ["thread", "normal", "none"] {
            let counted = |units: &str, archives: &str| {
                let mut args = vec!["test", "counts.ct", name, "--metrics", "--format", "json"];
                args.extend_from_slice(profile);
                let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
                    .args(&args)
                    .current_dir(&root)
                    .env("CARROT_HOME", &home)
                    .env("CARROT_CODEGEN_UNITS", units)
                    .env("CARROT_DIRECT_ARCHIVES", archives)
                    .output()
                    .expect("run carrot");
                let text = stdout(&out);
                assert!(out.status.success(), "{text}{}", stderr(&out));
                let field = |key: &str| {
                    let at = text.find(key).unwrap_or_else(|| panic!("no {key} in {text}")) + key.len();
                    text[at..].chars().take_while(|c| !matches!(c, ',' | '}')).collect::<String>()
                };
                (field("\"heap_allocs\":"), field("\"heap_bytes\":"))
            };
            let whole = counted("1", "0");
            assert_ne!(whole.0, "null", "{name}");
            for (units, archives) in [("4", "0"), ("4", "1"), ("1", "1")] {
                assert_eq!(counted(units, archives), whole, "{name}, {units} units, archives {archives} {profile:?}");
            }
            match name {
                "normal" => assert_eq!(whole, ("1".to_string(), "32".to_string())),
                "none" => assert_eq!(whole, ("0".to_string(), "0".to_string())),
                _ => {}
            }
        }
    }
}

/// Issues #2121 and #2125: a borrowed downcast allocates nothing, and the callbacks of the locks cost no allocation
/// for each call, with one owner or with threads that wait for each other.
#[test]
fn borrowed_downcasts_and_lock_callbacks_do_not_allocate() {
    let root = temp_dir("2125");
    let home = root.join("home");
    let source = |rounds: usize| {
        r#"interface Column {
    fn len(&self): usize
}

struct Rows {
    items: List<i32>,
}

Rows : Column {
    fn len(&self): usize {
        self.items.len()
    }
}

test "downcast" {
    let mut column: any Column = Rows { items: List.with_capacity(1) }
    column.downcast_mut<Rows>().unwrap().items.push(1)
    for _ in 0..ROUNDS {
        column.downcast_mut<Rows>().unwrap().items[0] += 1
        assert_eq(column.downcast_ref<Rows>().unwrap().items.len(), 1)?
    }
}

test "literal" {
    let m = Mutex.new(0)
    for _ in 0..ROUNDS {
        m.lock(|n| { *n += 2 })
    }
    assert_eq(m.lock(|n| *n), 2 * ROUNDS)?
}

test "reused" {
    let step = 2
    let add = |n: &mut i32| { *n += step }
    let m = Mutex.new(0)
    let rw = RwLock.new(0)
    for _ in 0..ROUNDS {
        m.lock(&add)
        rw.write(&add)
    }
    assert_eq(m.lock(|n| *n) + rw.read(|n| *n), 4 * ROUNDS)?
}

test "contended" {
    let m = Shared.new(Mutex.new(0))
    let mut workers = List<thread.Thread<()>>.with_capacity(4)
    for _ in 0..4 {
        let mine = m.clone()
        workers.push(thread.spawn(|| {
            for _ in 0..ROUNDS {
                mine.get().lock(|n| { *n += 1 })
            }
        }))
    }
    for worker in workers.into_iter() {
        worker.join()
    }
    assert_eq(m.get().lock(|n| *n), 4 * ROUNDS)?
}

struct Baton {
    turn: Mutex<i32>,
    changed: Condvar,
}

test "condvar" {
    let baton = Shared.new(Baton { turn: Mutex.new(0), changed: Condvar.new() })
    let other = baton.clone()
    let worker = thread.spawn(|| {
        let b = other.get()
        for _ in 0..ROUNDS {
            b.changed.wait_while(&b.turn, |n| *n % 2 == 0)
            b.turn.lock(|n| { *n += 1 })
            b.changed.notify_one()
        }
    })
    let b = baton.get()
    for _ in 0..ROUNDS {
        b.changed.wait_while(&b.turn, |n| *n % 2 == 1)
        b.turn.lock(|n| { *n += 1 })
        b.changed.notify_one()
    }
    worker.join()
    assert_eq(b.turn.lock(|n| *n), 2 * ROUNDS)?
}
"#
        .replace("ROUNDS", &rounds.to_string())
    };
    for profile in [&[][..], &["--release"][..]] {
        let counted = |rounds: usize| {
            let file = format!("rounds_{rounds}.ct");
            write_file(&root.join(&file), &source(rounds));
            let mut args = vec!["test", &file, "--metrics", "--format", "json"];
            args.extend_from_slice(profile);
            let out = carrot(&args, &root, &home);
            let text = stdout(&out);
            assert!(out.status.success(), "{text}{}", stderr(&out));
            let count = |name: &str| {
                let line = text
                    .lines()
                    .find(|l| l.contains(&format!("\"{name}\"")) && l.contains("\"heap_allocs\":"))
                    .unwrap_or_else(|| panic!("no counts for {name} in {text}"));
                let at = line.find("\"heap_allocs\":").unwrap() + "\"heap_allocs\":".len();
                line[at..].chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap()
            };
            ["downcast", "literal", "reused", "contended", "condvar"].map(count)
        };
        let few = counted(10);
        assert_eq!(counted(2000), few, "{profile:?}");
        // The box and its list are the only two blocks of the downcasts.
        assert_eq!(few[0], 2, "{profile:?}");
    }
}

#[test]
fn workspace_bin_and_lib_honor_output_flag() {
    let root = temp_dir("2135-ws-output");
    let home = root.join("home");

    // 1. Single-member workspace with `[[bin]]` honors `--bin <name> -o <path>`.
    let single = root.join("single");
    write_file(
        &single.join("carrot.toml"),
        "[package]\nname = \"dash_o\"\nversion = \"0.1.0\"\n\n[[bin]]\nname = \"tool\"\npath = \"src/tool.ct\"\n\n[workspace]\n",
    );
    write_file(&single.join("src/tool.ct"), "fn main() {\n    println(\"hi\")\n}\n");
    let bin_out = single.join(if cfg!(windows) { "one.exe" } else { "one" });
    let out = carrot(&["build", ".", "--bin", "tool", "-o", bin_out.to_str().unwrap()], &single, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(bin_out.is_file(), "expected -o output at {}", bin_out.display());
    let ran = std::process::Command::new(&bin_out).output().unwrap();
    assert!(ran.status.success());
    assert_eq!(stdout(&ran).trim(), "hi");

    // 2. Single-member workspace library honors `--lib -o <path>`.
    let lib = root.join("libws");
    write_file(&lib.join("carrot.toml"), "[package]\nname = \"mylib\"\nversion = \"0.1.0\"\n\n[workspace]\n");
    write_file(&lib.join("src/lib.ct"), "fn answer(): i64 { 42 }\n");
    let lib_out = lib.join("custom.ctlib");
    let out = carrot(&["build", ".", "--lib", "-o", lib_out.to_str().unwrap()], &lib, &home);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(lib_out.is_file(), "expected -o library output at {}", lib_out.display());

    // 3. Multi-member workspace rejects one-file flags across multiple members, and honors `-o` with `-p`.
    let multi = root.join("multi");
    write_file(&multi.join("carrot.toml"), "[workspace]\nmembers = [\"a\", \"b\"]\n");
    write_file(&multi.join("a/carrot.toml"), "[package]\nname = \"a\"\nversion = \"0.1.0\"\n");
    write_file(&multi.join("a/src/main.ct"), "fn main() { println(\"from a\") }\n");
    write_file(&multi.join("b/carrot.toml"), "[package]\nname = \"b\"\nversion = \"0.1.0\"\n");
    write_file(&multi.join("b/src/main.ct"), "fn main() { println(\"from b\") }\n");

    let multi_out = multi.join(if cfg!(windows) { "out.exe" } else { "out" });
    let err = carrot(&["build", "--bin", "a", "-o", multi_out.to_str().unwrap()], &multi, &home);
    assert_eq!(err.status.code(), Some(2), "{}", stderr(&err));
    assert!(stderr(&err).contains("`-o`, `--emit-ir`, and `--emit-deps` name one file"), "{}", stderr(&err));

    let ir_out = multi.join("out.ll");
    let err = carrot(&["build", "--bin", "a", "--emit-ir", ir_out.to_str().unwrap()], &multi, &home);
    assert_eq!(err.status.code(), Some(2), "{}", stderr(&err));
    assert!(stderr(&err).contains("`-o`, `--emit-ir`, and `--emit-deps` name one file"), "{}", stderr(&err));

    let deps_out = multi.join("out.d");
    let err = carrot(&["build", "--lib", "--emit-deps", deps_out.to_str().unwrap()], &multi, &home);
    assert_eq!(err.status.code(), Some(2), "{}", stderr(&err));
    assert!(stderr(&err).contains("`-o`, `--emit-ir`, and `--emit-deps` name one file"), "{}", stderr(&err));

    let one = carrot(&["build", "-p", "a", "--bin", "a", "-o", multi_out.to_str().unwrap()], &multi, &home);
    assert!(one.status.success(), "{}", stderr(&one));
    assert!(multi_out.is_file(), "expected -o output at {}", multi_out.display());

    let _ = std::fs::remove_dir_all(&root);
}

/// Issue #2138: the members of a workspace are checked at once, and the report does not depend on how many are. A
/// dependency is resolved for all of them together, with each member's own `[patch]`.
#[test]
fn a_workspace_check_says_the_same_with_one_job_and_with_many() {
    let root = temp_dir("2138");
    let home = root.join("home");
    write_file(&root.join("ws/carrot.toml"), "[workspace]\nmembers = [\"m*\"]\n");
    for i in 0..8 {
        let deps = if i == 0 { String::new() } else { "\n[dependencies]\nm0 = { path = \"../m0\" }\n".to_string() };
        write_file(
            &root.join(format!("ws/m{i}/carrot.toml")),
            &format!("[package]\nname = \"m{i}\"\nversion = \"0.1.0\"\n{deps}"),
        );
        let body = match i {
            0 => "fn base(): i32 {\n    1\n}\n".to_string(),
            // Two members have an error of their own, and the rest right.
            2 | 5 => format!("use m0\n\nfn wrong{i}(): i32 {{\n    m0.base() + missing{i}\n}}\n"),
            _ => format!("use m0\n\nfn right{i}(): i32 {{\n    m0.base() + {i}\n}}\n"),
        };
        write_file(&root.join(format!("ws/m{i}/src/lib.ct")), &body);
    }
    let check = |jobs: &str| {
        let out = carrot(&["check", "ws", "--workspace", "-j", jobs], &root, &home);
        assert_eq!(out.status.code(), Some(1), "{}", stderr(&out));
        stderr(&out)
    };
    let one = check("1");
    assert_eq!(one.matches("error[E0002]").count(), 2, "{one}");
    assert!(one.find("missing2").unwrap() < one.find("missing5").unwrap(), "{one}");
    assert!(one.contains("could not check m2, m5 (2 errors)"), "{one}");
    for _ in 0..3 {
        assert_eq!(check("8"), one);
    }
}

#[test]
fn filtered_tests_project_codegen_but_keep_discovery_and_cache_identity() {
    let root = temp_dir("2294");
    let app = root.join("app");
    let home = root.join("home");
    const WITNESS: &str = "CARROT_UNSELECTED_CODEGEN_WITNESS_f9241b";
    library(
        &app,
        "filter_codegen_repro",
        "0.1.0",
        &format!(
            r#"
        test "excluded" {{ println("{WITNESS}") }}
        test "selected alpha" {{ assert(true)? }}
        test "selected beta" {{ assert(false)? }}
    "#
        ),
    );
    let run = |args: &[&str], full: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
        cmd.args(["test", ".", "--backend", "llvm", "--offline", "-j1"])
            .args(args)
            .current_dir(&app)
            .env("CARROT_HOME", &home)
            .env("CARROT_NO_VERDICT_CACHE", "1")
            .env_remove("CARROT_FULL_TEST_DISPATCH");
        if full {
            cmd.env("CARROT_FULL_TEST_DISPATCH", "1");
        }
        cmd.output().expect("run carrot")
    };
    let contains_witness = || {
        let bytes = std::fs::read(exe(&app.join("target/carrot/debug/test/filter_codegen_repro"))).unwrap();
        bytes.windows(WITNESS.len()).any(|x| x == WITNESS.as_bytes())
    };
    let only_alpha = &["--exact", "--filter", "selected alpha"];
    let full = run(only_alpha, true);
    assert!(full.status.success(), "{}{}", stdout(&full), stderr(&full));
    assert!(contains_witness());
    let narrowed = run(only_alpha, false);
    assert!(narrowed.status.success(), "{}{}", stdout(&narrowed), stderr(&narrowed));
    assert!(stdout(&narrowed).contains("1 passed, 0 failed"));
    assert!(stdout(&narrowed).contains("2 filtered out"));
    assert!(!contains_witness());
    // The failed test originally occupies declaration index 2, not 0. Changing selections cannot hit alpha's binary.
    let beta = run(&["--exact", "--filter", "selected beta"], false);
    assert!(!beta.status.success(), "{}{}", stdout(&beta), stderr(&beta));
    assert!(stdout(&beta).contains("0 passed, 1 failed"));
    assert!(!contains_witness());
    let failed = run(&["--failed"], false);
    assert!(!failed.status.success() && stdout(&failed).contains("0 passed, 1 failed"));
    let shard = run(&["--filter", "selected", "--skip", "excluded", "--shard", "1/2"], false);
    assert!(shard.status.success(), "{}{}", stdout(&shard), stderr(&shard));
    assert!(stdout(&shard).contains("1 passed, 0 failed"));
    let broad = run(&["--exact", "--filter", "excluded"], false);
    assert!(broad.status.success() && contains_witness());
    let narrowed_again = run(only_alpha, false);
    assert!(narrowed_again.status.success() && !contains_witness());
    // Even a never-emitted body must retain ordinary semantic diagnostics.
    write_file(
        &app.join("src/lib.ct"),
        "test \"selected\" { assert(true)? }\ntest \"excluded\" { let invalid: i32 = \"wrong\" }\n",
    );
    let bad = run(&["--filter", "selected"], false);
    assert!(!bad.status.success() && stderr(&bad).contains("error"), "{}{}", stdout(&bad), stderr(&bad));
    let _ = std::fs::remove_dir_all(&root);
}

/// #2311: artifacts exclude native-only tests. A regular test check and a
/// real native test retain those bodies. Browser source libraries are supported,
/// while native static/shared artifact kinds remain rejected by the Wasm ABI.
#[test]
fn library_artifact_cross_build_excludes_native_only_tests() {
    let root = temp_dir("2311");
    let home = root.join("home");
    let lib = root.join("portable");
    let package = "[package]\nname = \"portable\"\nversion = \"0.1.0\"\nedition = \"2027\"\n";
    let manifest = format!("{package}[lib]\nkind = \"static\"\n");
    write_file(&lib.join("carrot.toml"), &manifest);
    let source =
        "fn answer(): i32 { 42 }\ntest \"native filesystem\" { fs.write(\"proof.txt\", \"ok\".as_bytes()).unwrap() }\n";
    write_file(&lib.join("src/lib.ct"), source);
    let cross = "wasm32-browser";
    let check = carrot(&["check", "--lib", "--no-tests", "--target", cross, "--offline"], &lib, &home);
    assert!(check.status.success(), "{}", stderr(&check));
    let native_gate = carrot(&["check", "--lib", "--target", cross, "--offline"], &lib, &home);
    assert!(!native_gate.status.success() && stderr(&native_gate).contains("E0315"), "{}", stderr(&native_gate));
    let test_gate = carrot(&["test", "--lib", "--target", cross, "--offline"], &lib, &home);
    assert!(!test_gate.status.success() && stderr(&test_gate).contains("E0315"), "{}", stderr(&test_gate));
    let wrong_kind = carrot(&["build", "--lib", "--target", cross, "--offline", "-o", "portable.a"], &lib, &home);
    assert!(
        !wrong_kind.status.success() && stderr(&wrong_kind).contains("native library artifacts"),
        "{}",
        stderr(&wrong_kind)
    );
    assert!(!stderr(&wrong_kind).contains("E0315") && !lib.join("portable.a").exists());
    let artifact = if cfg!(windows) { "portable.lib" } else { "portable.a" };
    let native_artifact = carrot(&["build", "--lib", "--offline", "-o", artifact], &lib, &home);
    assert!(native_artifact.status.success(), "{}", stderr(&native_artifact));
    assert!(lib.join(artifact).is_file());
    let native_test = carrot(&["test", "--lib", "--offline", "-j1"], &lib, &home);
    assert!(native_test.status.success(), "{}\n{}", stdout(&native_test), stderr(&native_test));
    let conflict = carrot(&["check", "--lib", "--no-tests", "--tests"], &lib, &home);
    assert_eq!(conflict.status.code(), Some(2));

    // Browser library artifacts use the source-library/ctlib path, not a native
    // archive containing another Carrot runtime.
    write_file(&lib.join("carrot.toml"), package);
    let built = carrot(&["build", "--lib", "--target", cross, "--offline", "-o", "portable.ctlib"], &lib, &home);
    assert!(built.status.success(), "{}", stderr(&built));
    assert!(lib.join("portable.ctlib").is_file());
    let app = root.join("app");
    write_file(
        &app.join("carrot.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\nportable = { path = \"../portable\" }\n",
    );
    write_file(&app.join("src/main.ct"), "use portable\nfn main() { println(\"{portable.answer()}\") }\n");
    let consumer = carrot(&["build", "--target", cross, "--offline", "-o", "app.wasm"], &app, &home);
    assert!(consumer.status.success(), "{}", stderr(&consumer));
    assert!(app.join("app.wasm").is_file());

    // Reachability rules are unchanged: a source library can contain a
    // target-specific body that no consumer uses, but a consumer calling it
    // must still fail at that production operation. A browser JS export is
    // itself a reachable root even when there is no main.
    write_file(
        &lib.join("src/lib.ct"),
        "fn answer(): i32 { fs.write(\"proof.txt\", \"bad\".as_bytes()).unwrap()\n42 }\n",
    );
    let production = carrot(&["build", "--target", cross, "--offline", "-o", "invalid.wasm"], &app, &home);
    assert!(!production.status.success() && stderr(&production).contains("E0315"), "{}", stderr(&production));
    assert!(!app.join("invalid.wasm").exists());
    write_file(
        &lib.join("src/lib.ct"),
        "js fn direct_bad(): i32 { fs.write(\"proof.txt\", \"bad\".as_bytes()).unwrap()\n42 }\n",
    );
    let exported = carrot(&["check", "--lib", "--no-tests", "--target", cross, "--offline"], &lib, &home);
    assert!(!exported.status.success() && stderr(&exported).contains("E0315"), "{}", stderr(&exported));
    let _ = std::fs::remove_dir_all(&root);
}

/// Issue #2313: a synchronous borrowed literal has the same heap cost as the loop it replaces.
#[test]
fn direct_iterator_callback_records_do_not_allocate_but_escaping_records_do() {
    let root = temp_dir("2313");
    let home = root.join("home");
    let source = r#"
priv fn predicate(fields: &List<String>, name: str): Option<usize> {
    fields.iter().position(|field| field.as_str() == name)
}
priv fn direct(fields: &List<String>, name: str): Option<usize> {
    for (i, field) in fields.iter().enumerate() {
        if field.as_str() == name { return Option.Some(i) }
    }
    Option.None
}
priv fn keep(f: Fn(i32): i32): Fn(i32): i32 { f }
priv fn escape(n: i32): Fn(i32): i32 { keep(|x| x + n) }
priv fn forward<F: Fn(i32): bool>(f: F, n: i32): bool { f(n) }
priv fn indirect<F: Fn(i32): bool>(f: F, n: i32): bool { forward(f, n) }

test "capturing position" {
    let fields = ["shell".to_string(), "speed".to_string()].to_list()
    for i in 0..256 {
        let name = if i % 2 == 0 { "shell" } else { "speed" }
        assert_eq(predicate(&fields, name), Option.Some((i % 2) as usize))?
    }
}
test "direct loop" {
    let fields = ["shell".to_string(), "speed".to_string()].to_list()
    for i in 0..256 {
        let name = if i % 2 == 0 { "shell" } else { "speed" }
        assert_eq(direct(&fields, name), Option.Some((i % 2) as usize))?
    }
}
test "mutating position" {
    let mut calls = 0
    for _ in 0..256 {
        assert_eq([3, 5].into_iter().position(|n| { calls += 1
            n == 5 }), Option.Some(1 as usize))?
    }
    assert_eq(calls, 512)?
}
test "forwarded literal" {
    let target: i32 = 7
    assert(indirect(|x| x == target, 7))?
}
test "escaped closure" {
    let add = escape(17)
    let add2 = escape(31)
    assert_eq(add(5), 22)?
    assert_eq(add2(6), 37)?
}
"#;
    write_file(&root.join("position.ct"), source);
    for profile in [&[][..], &["--release"][..]] {
        let mut args = vec!["test", "position.ct", "--metrics", "--format", "json", "--offline", "-j1"];
        args.extend_from_slice(profile);
        let out = carrot(&args, &root, &home);
        let text = stdout(&out);
        assert!(out.status.success(), "{text}{}", stderr(&out));
        let counts = |name: &str| {
            let line = text
                .lines()
                .find(|line| line.contains(&format!("\"{name}\"")) && line.contains("\"heap_allocs\":"))
                .unwrap_or_else(|| panic!("no counts for {name} in {text}"));
            let count = |key: &str| {
                let field = format!("\"{key}\":");
                let start = line.find(&field).unwrap() + field.len();
                line[start..].chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u64>().unwrap()
            };
            (count("heap_allocs"), count("heap_bytes"))
        };
        assert_eq!(counts("capturing position"), counts("direct loop"), "{profile:?}: {text}");
        assert_eq!(counts("mutating position"), (0, 0), "{profile:?}: {text}");
        // Forwarding is deliberately not proven by this intraprocedural optimization, and owned
        // escaping values must continue to keep independent records after the making frame is gone.
        assert_eq!(counts("forwarded literal").0, 1, "{profile:?}: {text}");
        assert_eq!(counts("escaped closure").0, 2, "{profile:?}: {text}");
    }
    let _ = std::fs::remove_dir_all(&root);
}
