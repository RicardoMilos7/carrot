//! `carrot build` of a source library writes its `.ctlib` and compiles it for the programs that use it
//! (`spec/library.md`, LB2 and LB10).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("carrot-source-library-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create a temporary directory");
        TempDir(path)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("create the directory");
        std::fs::write(path, text).expect("write a file");
    }

    fn package(&self, name: &str, root: &str, text: &str) {
        self.write(&format!("{name}/carrot.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"));
        self.write(&format!("{name}/src/{root}.ct"), text);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(args).current_dir(&self.0).env("CARROT_HOME", self.0.join("home"));
        for name in ["CARROT_NO_LIBRARY_CODE", "CARROT_NO_STD_CACHE", "CARROT_STD_CACHE_DIR", "CARROT_MAKE_BUNDLE"] {
            command.env_remove(name);
        }
        command
    }

    fn carrot(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run carrot")
    }

    /// The library in `file`: its name and whether it holds a checked state.
    fn library(&self, file: &str) -> (String, bool) {
        let bytes = std::fs::read(self.0.join(file)).expect("read the library");
        let library = carrot_ctlib::Library::open(&bytes).expect("a valid library");
        let stored = carrot_ctlib::LibraryFile::open(&self.0.join(file)).expect("a valid library file");
        let state = stored.section_len(carrot_ctlib::format::CHECKED).is_some_and(|len| len > 0);
        (library.name().to_string(), state)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn log(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

const KIT: &str = "priv fn twice(n: i64): i64 {\n    n * 2\n}\n\nfn answer(): i64 {\n    twice(21)\n}\n\ntest \"answer\" {\n    assert_eq(answer(), 42)?\n}\n";

#[test]
fn a_library_builds_a_ctlib_and_a_program_reuses_its_code() {
    let dir = TempDir::new("reuse");
    // The root module of a package is `src/<name>.ct`, as in the official packages, or `src/lib.ct`.
    dir.package("kit", "kit", KIT);
    let out = dir.carrot(&["b", "-v", "kit"]);
    assert!(out.status.success(), "{}", log(&out));
    assert!(log(&out).contains("phase library code `kit`: "), "{}", log(&out));
    assert_eq!(dir.library("kit.ctlib"), ("kit".to_string(), true));

    dir.package("app", "main", "use kit.answer\n\nfn main() {\n    println(\"{answer()}\")\n}\n");
    dir.write("app/carrot.toml", "[package]\nname = \"app\"\n\n[dependencies]\nkit = { path = \"../kit\" }\n");
    let exe = dir.0.join("app.exe");
    let out = dir.carrot(&["build", "-v", "app", "-o", exe.to_str().expect("UTF-8")]);
    assert!(out.status.success(), "{}", log(&out));
    assert!(!log(&out).contains("phase library code"), "the program compiled a library again: {}", log(&out));
    let ran = Command::new(&exe).output().expect("run the program");
    assert_eq!(String::from_utf8_lossy(&ran.stdout).trim(), "42");
}

#[test]
fn an_error_nothing_uses_stops_the_build() {
    let dir = TempDir::new("error");
    dir.package("kit", "lib", "priv fn oops(): i64 {\n    \"x\"\n}\n");
    let out = dir.carrot(&["build", "kit"]);
    assert_eq!(out.status.code(), Some(1), "{}", log(&out));
    assert!(log(&out).contains("error[E0003]"), "{}", log(&out));
    assert!(!dir.0.join("kit.ctlib").exists());
}

/// Everything the library's own check leaves out: a generic body, a body whose type does not check, the memory rules,
/// and a compile-time assertion nothing reaches, each with a call that would hide it.
#[test]
fn every_kind_of_error_stops_the_build_whoever_checked_the_library_first() {
    let cases = [
        ("generic", "priv fn oops<T>(own x: T): i64 {\n    \"x\"\n}\n", "E0003"),
        ("typed", "priv fn oops(): i64 {\n    \"x\"\n}\n\nfn calls(): i64 {\n    oops()\n}\n", "E0003"),
        ("moved", "priv fn eat(own s: String) {\n}\n\nfn oops(own s: String) {\n    eat(s)\n    eat(s)\n}\n", "E0100"),
        ("const", "priv const N: i32 = 1 / 0\n", "E0222"),
        ("default", "fn oops<T>(x: T, n: i64 = \"x\") {\n}\n", "E0003"),
    ];
    for (name, text, code) in cases {
        let dir = TempDir::new(name);
        dir.package("kit", "lib", &format!("fn fine(): i64 {{\n    1\n}}\n\n{text}"));
        let direct = dir.carrot(&["check", "kit"]);
        assert!(log(&direct).contains(&format!("error[{code}]")), "{name}: {}", log(&direct));
        // Once with nothing stored, and once on the library the first build stored.
        for run in ["cold", "warm"] {
            let out = dir.carrot(&["build", "kit"]);
            assert_eq!(out.status.code(), Some(1), "{name}, {run}: {}", log(&out));
            let errors = |out: &Output| log(out).lines().filter(|l| l.starts_with("error[")).count();
            assert_eq!(errors(&out), errors(&direct), "{name}, {run}: {}", log(&out));
            assert!(log(&out).contains(&format!("error[{code}]")), "{name}, {run}: {}", log(&out));
            assert!(!dir.0.join("kit.ctlib").exists(), "{name}, {run}");
        }
    }
}

#[test]
fn a_build_checks_the_library_once_and_leaves_its_tests_to_check_and_test() {
    let dir = TempDir::new("once");
    // A helper only tests call may use the assertions of a test.
    let helper = "priv fn helper(n: i64): Result<(), AssertError> {\n    assert(n == 42)?\n    Result.Ok(())\n}\n";
    dir.package("kit", "lib", &format!("{KIT}\n{helper}\ntest \"broken\" {{\n    let n: i64 = \"x\"\n}}\n"));
    let out = dir.carrot(&["build", "-v", "kit"]);
    assert!(out.status.success(), "{}", log(&out));
    assert_eq!(log(&out).matches("phase parse and check").count(), 1, "{}", log(&out));
    assert_eq!(dir.library("kit.ctlib"), ("kit".to_string(), true));
    let out = dir.carrot(&["check", "kit"]);
    assert!(log(&out).contains("error[E0003]"), "{}", log(&out));
}

/// `--tests` builds the library's test program, as for any package, whether the package is named by its directory or
/// selected in a workspace. The program runs the test whose index it is given.
#[test]
fn a_build_of_the_tests_of_a_library_writes_the_test_program() {
    let dir = TempDir::new("tests");
    dir.write("carrot.toml", "[workspace]\nmembers = [\"kit\"]\n");
    dir.package("kit", "kit", KIT);
    let exe = dir.0.join("kit_tests.exe");
    let output = exe.to_str().expect("UTF-8");
    for select in [&["kit"][..], &["-p", "kit"][..]] {
        let out = dir.carrot(&[&["build", "--tests", "-o", output][..], select].concat());
        assert!(out.status.success(), "{select:?}: {}", log(&out));
        let ran = Command::new(&exe).arg("0").output().expect("run the test program");
        assert!(ran.status.success(), "{select:?}: {}", log(&ran));
        std::fs::remove_file(&exe).expect("remove the test program");
    }
}

#[test]
fn a_library_builds_without_the_cache_and_with_a_warning() {
    let dir = TempDir::new("no-cache");
    dir.package("kit", "lib", KIT);
    let out = dir.command(&["build", "kit"]).env("CARROT_NO_STD_CACHE", "1").output().expect("run carrot");
    assert!(out.status.success(), "{}", log(&out));
    assert_eq!(dir.library("kit.ctlib"), ("kit".to_string(), false));

    // A package that reports anything has no checked state (`spec/ctlib.md`, CL11), and is still built.
    let shadowed = "struct G {\n    n: i32,\n}\n\nG {\n    fn label(self): i32 {\n        self.n\n    }\n}\n\nfn G.label(self): i32 {\n    1\n}\n";
    dir.package("warns", "lib", shadowed);
    let out = dir.carrot(&["build", "warns"]);
    assert!(out.status.success(), "{}", log(&out));
    assert_eq!(log(&out).matches("warning[E0215]").count(), 1, "{}", log(&out));
    assert_eq!(dir.library("warns.ctlib"), ("warns".to_string(), false));
}

#[test]
fn std_builds() {
    let dir = TempDir::new("std");
    let std = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../std");
    let out = dir.carrot(&["build", std.to_str().expect("UTF-8")]);
    assert!(out.status.success(), "{}", log(&out));
    assert_eq!(dir.library("std.ctlib"), ("std".to_string(), true));
}

#[test]
fn what_is_not_a_library_or_an_option_of_one_is_refused() {
    let dir = TempDir::new("refused");
    dir.package("loose", "util", "fn f() {}\n");
    let out = dir.carrot(&["build", "loose"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(log(&out).contains("has no entry point"), "{}", log(&out));
    dir.package("kit", "lib", KIT);
    for option in [&["--lto"][..], &["--emit-ir", "kit.ll"], &["--emit", "obj"]] {
        let out = dir.carrot(&[&["build", "kit"], option].concat());
        assert_eq!(out.status.code(), Some(2), "{option:?}: {}", log(&out));
    }
}
