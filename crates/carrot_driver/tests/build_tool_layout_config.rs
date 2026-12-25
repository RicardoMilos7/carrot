//! Black-box CLI tests for issues #349 (examples, integration tests, benches layout)
//! and #351 (`.carrot/config.toml` and `CARROT_*` environment variables).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

fn carrot() -> Command {
    Command::new(env!("CARGO_BIN_EXE_carrot"))
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("carrot-349-351-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write file");
}

fn assert_ok(out: &Output, label: &str) {
    assert!(
        out.status.success(),
        "{label} failed (status {:?})\nstdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
}

fn make_sample_lib_pkg(root: &Path) {
    write(
        &root.join("carrot.toml"),
        "[package]\nname = \"mathlib\"\nversion = \"0.1.0\"\nauthors = [\"Test\"]\nlicense = \"MIT\"\ndescription = \"Sample math library\"\n",
    );
    write(
        &root.join("src/lib.ct"),
        "fn double(x: i64): i64 {\n    x * 2\n}\n\ntest \"unit double\" {\n    assert(double(3) == 6)?\n}\n",
    );
    write(
        &root.join("examples/hello.ct"),
        "use mathlib.double\n\nfn main() {\n    println(\"hello {double(21)}\")\n}\n",
    );
    write(
        &root.join("examples/sub/main.ct"),
        "use mathlib.double\n\nfn main() {\n    println(\"sub {double(5)}\")\n}\n",
    );
    write(
        &root.join("tests/integration.ct"),
        "use mathlib.double\n\ntest \"integration double\" {\n    assert(double(10) == 20)?\n}\n",
    );
    write(&root.join("benches/speed.ct"), "use mathlib.double\n\nbench \"bench double\" {\n    let _ = double(7)\n}\n");
}

#[test]
fn examples_build_and_run_and_missing_example_fails() {
    let tmp = TempDir::new("examples");
    make_sample_lib_pkg(&tmp.path);

    // `carrot run --example hello`
    let run_out =
        carrot().args(["run", &tmp.path.display().to_string(), "--example", "hello"]).output().expect("run example");
    assert_ok(&run_out, "carrot run --example hello");
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "hello 42");

    // `carrot run --example sub` (directory-style example `examples/sub/main.ct`)
    let run_sub =
        carrot().args(["run", &tmp.path.display().to_string(), "--example", "sub"]).output().expect("run sub example");
    assert_ok(&run_sub, "carrot run --example sub");
    assert_eq!(String::from_utf8_lossy(&run_sub.stdout).trim(), "sub 10");

    // `carrot build --examples` writes executables under target/carrot/dev/examples/
    let build_all =
        carrot().args(["build", &tmp.path.display().to_string(), "--examples"]).output().expect("build --examples");
    assert_ok(&build_all, "carrot build --examples");
    let ex_dir = tmp.path.join("target/carrot/debug/examples");
    assert!(ex_dir.join("hello").with_extension(std::env::consts::EXE_EXTENSION).is_file());
    assert!(ex_dir.join("sub").with_extension(std::env::consts::EXE_EXTENSION).is_file());

    // Unknown example reports available examples
    let missing = carrot()
        .args(["run", &tmp.path.display().to_string(), "--example", "nope"])
        .output()
        .expect("run missing example");
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("no example `nope` found"), "stderr: {stderr}");
    assert!(stderr.contains("hello"), "stderr: {stderr}");
}

#[test]
fn integration_tests_and_benches_discovered_and_selectable() {
    let tmp = TempDir::new("tests-benches");
    make_sample_lib_pkg(&tmp.path);

    // `carrot test` runs both unit tests and `tests/integration.ct`
    let all_tests = carrot().args(["test", &tmp.path.display().to_string(), "--list"]).output().expect("list tests");
    assert_ok(&all_tests, "carrot test --list");
    let list_out = String::from_utf8_lossy(&all_tests.stdout);
    assert!(list_out.contains("unit double"), "stdout: {list_out}");
    assert!(list_out.contains("integration double"), "stdout: {list_out}");

    // `carrot test --test integration` runs only the integration test target
    let only_int = carrot()
        .args(["test", &tmp.path.display().to_string(), "--test", "integration"])
        .output()
        .expect("run --test integration");
    assert_ok(&only_int, "carrot test --test integration");
    let int_out = String::from_utf8_lossy(&only_int.stdout);
    assert!(int_out.contains("1 passed"), "stdout: {int_out}");

    // Unknown `--test` fails with available list
    let bad_test = carrot()
        .args(["test", &tmp.path.display().to_string(), "--test", "missing"])
        .output()
        .expect("run --test missing");
    assert!(!bad_test.status.success());
    assert!(String::from_utf8_lossy(&bad_test.stderr).contains("integration"));

    // `carrot bench --bench speed --list` discovers `benches/speed.ct`
    let bench_list = carrot()
        .args(["bench", &tmp.path.display().to_string(), "--bench", "speed", "--list"])
        .output()
        .expect("bench --bench speed --list");
    assert_ok(&bench_list, "carrot bench --bench speed --list");
    assert!(String::from_utf8_lossy(&bench_list.stdout).contains("bench double"));
}

#[test]
fn config_file_and_env_precedence_for_target_dir_and_registry() {
    let tmp = TempDir::new("config");
    let pkg = tmp.path.join("pkg");
    let reg = tmp.path.join("registry");
    let home = tmp.path.join("home");
    fs::create_dir_all(&reg).unwrap();
    fs::create_dir_all(&home).unwrap();

    make_sample_lib_pkg(&pkg);
    // Project `.carrot/config.toml` sets custom target-dir and default registry
    let reg_escaped = reg.display().to_string().replace('\\', "\\\\");
    write(
        &pkg.join(".carrot/config.toml"),
        &format!(
            "[build]\ntarget-dir = \"cfg-target\"\njobs = 2\n\n[registry]\ndefault = \"{reg_escaped}\"\ntoken = \"cfg-tok\"\n"
        ),
    );

    // 1. Project `.carrot/config.toml` target-dir is used by `carrot build --example hello`
    let build_cfg = carrot()
        .args(["build", &pkg.display().to_string(), "--example", "hello"])
        .env("CARROT_HOME", &home)
        .env_remove("CARROT_TARGET_DIR")
        .env_remove("CARROT_CONFIG")
        .output()
        .expect("build with config target-dir");
    assert_ok(&build_cfg, "build with config target-dir");
    assert!(
        pkg.join("cfg-target/carrot/debug/examples/hello").with_extension(std::env::consts::EXE_EXTENSION).is_file()
    );

    // 2. `CARROT_TARGET_DIR` overrides `.carrot/config.toml`
    let env_target = tmp.path.join("env-target");
    let build_env = carrot()
        .args(["build", &pkg.display().to_string(), "--example", "hello"])
        .env("CARROT_HOME", &home)
        .env("CARROT_TARGET_DIR", &env_target)
        .env_remove("CARROT_CONFIG")
        .output()
        .expect("build with CARROT_TARGET_DIR");
    assert_ok(&build_env, "build with CARROT_TARGET_DIR");
    assert!(env_target.join("carrot/debug/examples/hello").with_extension(std::env::consts::EXE_EXTENSION).is_file());

    // 3. `[registry].default` and `[registry].token` work with `carrot publish` and `carrot search`
    let pub_out = carrot()
        .args(["publish", &pkg.display().to_string()])
        .current_dir(&pkg)
        .env("CARROT_HOME", &home)
        .env_remove("CARROT_REGISTRY")
        .env_remove("CARROT_REGISTRY_TOKEN")
        .env_remove("CARROT_CONFIG")
        .output()
        .expect("publish via config registry");
    assert_ok(&pub_out, "publish via config registry");

    let search_out = carrot()
        .args(["search", "mathlib"])
        .current_dir(&pkg)
        .env("CARROT_HOME", &home)
        .env_remove("CARROT_REGISTRY")
        .env_remove("CARROT_CONFIG")
        .output()
        .expect("search via config registry");
    assert_ok(&search_out, "search via config registry");
    assert!(String::from_utf8_lossy(&search_out.stdout).contains("mathlib"));
}

#[test]
fn bench_accepts_test_only_helper_with_assert_eq_try() {
    // Issue #2094: a test-only helper using `assert_eq(...)?` must compile under `carrot bench` too.
    let tmp = TempDir::new("bench-test-helper");
    let pkg = &tmp.path;
    write(&pkg.join("carrot.toml"), "[package]\nname = \"helperpkg\"\nversion = \"0.1.0\"\nedition = \"2027\"\n");
    write(
        &pkg.join("src/lib.ct"),
        "fn double(x: i32): i32 {\n    x * 2\n}\n\npriv fn check_double(x: i32, want: i32): Result<()> {\n    assert_eq(double(x), want)?\n    Result.Ok(())\n}\n\ntest \"double\" {\n    check_double(2, 4)?\n}\n\nbench \"double\" {\n    let _ = double(3)\n}\n",
    );

    let test_out = carrot().args(["test", &pkg.display().to_string()]).output().expect("carrot test");
    assert_ok(&test_out, "carrot test");

    let bench_out = carrot().args(["bench", &pkg.display().to_string(), "--list"]).output().expect("carrot bench");
    assert_ok(&bench_out, "carrot bench --list");
    assert!(String::from_utf8_lossy(&bench_out.stdout).contains("double"));
}

#[test]
fn auxiliary_targets_see_package_dependencies_and_dev_dependencies() {
    // Issue #2095: examples/, tests/, and benches/ see the package's `[dependencies]` and `[dev-dependencies]`.
    let tmp = TempDir::new("aux-deps");
    let dep = tmp.path.join("dep");
    let devdep = tmp.path.join("devdep");
    let pkg = tmp.path.join("br");

    write(&dep.join("carrot.toml"), "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2027\"\n");
    write(&dep.join("src/lib.ct"), "fn one(): i32 {\n    1\n}\n");

    write(&devdep.join("carrot.toml"), "[package]\nname = \"devdep\"\nversion = \"0.1.0\"\nedition = \"2027\"\n");
    write(&devdep.join("src/lib.ct"), "fn ten(): i32 {\n    10\n}\n");

    write(
        &pkg.join("carrot.toml"),
        "[package]\nname = \"br\"\nversion = \"0.1.0\"\nedition = \"2027\"\n\n[dependencies]\ndep = { path = \"../dep\" }\n\n[dev-dependencies]\ndevdep = { path = \"../devdep\" }\n",
    );
    write(&pkg.join("src/lib.ct"), "fn two(): i32 {\n    2\n}\n");
    write(
        &pkg.join("examples/sum.ct"),
        "use br\nuse dep\nuse devdep\n\nfn main() {\n    println(\"{br.two() + dep.one() + devdep.ten()}\")\n}\n",
    );
    write(
        &pkg.join("tests/one.ct"),
        "use br\nuse dep\nuse devdep\n\ntest \"sums\" {\n    assert_eq(br.two() + dep.one() + devdep.ten(), 13)?\n}\n",
    );
    write(
        &pkg.join("benches/one.ct"),
        "use br\nuse dep\nuse devdep\n\nbench \"sums\" {\n    let _ = br.two() + dep.one() + devdep.ten()\n}\n",
    );

    let ex_out = carrot().args(["run", &pkg.display().to_string(), "--example", "sum"]).output().expect("run example");
    assert_ok(&ex_out, "carrot run --example sum");
    assert_eq!(String::from_utf8_lossy(&ex_out.stdout).trim(), "13");

    let test_out =
        carrot().args(["test", &pkg.display().to_string(), "--test", "one"]).output().expect("test --test one");
    assert_ok(&test_out, "carrot test --test one");
    assert!(String::from_utf8_lossy(&test_out.stdout).contains("1 passed"));

    let bench_out = carrot()
        .args(["bench", &pkg.display().to_string(), "--bench", "one", "--list"])
        .output()
        .expect("bench --bench one --list");
    assert_ok(&bench_out, "carrot bench --bench one --list");
    assert!(String::from_utf8_lossy(&bench_out.stdout).contains("sums"));
}

#[test]
fn workspace_member_run_example_and_bench_and_test_targets() {
    // Issue #2097: in a workspace, `run --example`, `bench -p <member> --bench`, and `test -p <member> --test`
    // must locate the selected member's targets.
    let tmp = TempDir::new("ws-aux-targets");
    let ws = &tmp.path;
    let a = ws.join("a");

    write(&ws.join("carrot.toml"), "[workspace]\nmembers = [\"a\"]\n");
    write(&a.join("carrot.toml"), "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2027\"\n");
    write(&a.join("src/lib.ct"), "fn one(): i32 {\n    1\n}\n");
    write(&a.join("examples/e.ct"), "use a\n\nfn main() {\n    println(\"{a.one()}\")\n}\n");
    write(&a.join("benches/b.ct"), "use a\n\nbench \"b1\" {\n    let _ = a.one()\n}\n");
    write(&a.join("tests/t.ct"), "use a\n\ntest \"t1\" {\n    assert_eq(a.one(), 1)?\n}\n");

    let run_path = carrot().args(["run", "a", "--example", "e"]).current_dir(ws).output().expect("run a --example e");
    assert_ok(&run_path, "carrot run a --example e");
    assert_eq!(String::from_utf8_lossy(&run_path.stdout).trim(), "1");

    let run_p =
        carrot().args(["run", "-p", "a", "--example", "e"]).current_dir(ws).output().expect("run -p a --example e");
    assert_ok(&run_p, "carrot run -p a --example e");
    assert_eq!(String::from_utf8_lossy(&run_p.stdout).trim(), "1");

    let bench_p = carrot()
        .args(["bench", "-p", "a", "--bench", "b", "--list"])
        .current_dir(ws)
        .output()
        .expect("bench -p a --bench b");
    assert_ok(&bench_p, "carrot bench -p a --bench b --list");
    assert!(String::from_utf8_lossy(&bench_p.stdout).contains("b1"));

    let test_p =
        carrot().args(["test", "-p", "a", "--test", "t"]).current_dir(ws).output().expect("test -p a --test t");
    assert_ok(&test_p, "carrot test -p a --test t");
    assert!(String::from_utf8_lossy(&test_p.stdout).contains("1 passed"));
}
