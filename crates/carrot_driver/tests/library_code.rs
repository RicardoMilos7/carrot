//! The libraries' compiled code (`spec/ctlib.md`, CL14): made once, linked by every development build that can, and
//! the same program as compiling the libraries with it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// What crosses the line between the program and the archive: output from both sides in order, a library's static set
/// through one library function and read by another, a type's identity, a closure and a user type given to library
/// generics, an instance both sides use, and the task runtime.
const PROGRAM: &str = r#"
use std.task
use std.time.{Duration, Instant, advance_virtual_time, enable_virtual_time}

struct Named: Eq, Ord {
    name: String
}

Named: Drop {
    fn drop(&mut self) {
        println("drop {self.name}")
    }
}


fn io_error(): AnyError {
    IoError.Read { path: "cfg".to_string(), kind: IoErrorKind.NotFound, os_code: Option.None }
}

fn main() {
    let words = "b a c".split(" ").map(|w| w.to_string()).collect<List<String>>()
    println("{words.len()} {words[0]}")
    enable_virtual_time()
    let start = Instant.now()
    advance_virtual_time(Duration.from_millis(25))
    println("{start.elapsed().as_millis()}")
    println("{io_error().is<IoError>()}")
    let mut names: List<Named> = List.new()
    names.push(Named { name: "two".to_string() })
    names.push(Named { name: "one".to_string() })
    names.sort()
    println("{names[0].name}")
    let h = task.spawn(|| 20 + 22)
    println("{h.join()}")
}
"#;

const BASE: &str = r#"
priv fn helper(n: i64): i64 {
    n * 2
}

fn scaled(n: i64): i64 {
    helper(n) + 1
}

fn largest<T: Ord + Copy>(a: T, b: T): T {
    if a > b { a } else { b }
}
"#;

const MIDDLE: &str = r#"
use base.{scaled, largest}

fn summed(n: i64): i64 {
    let mut total: i64 = 0
    for i in 0..n {
        total += scaled(i)
    }
    largest(total, 10)
}
"#;

const APP: &str = r#"
use base.largest
use middle.summed

fn main() {
    println("{summed(5)} {largest(1, 2)}")
}
"#;

const TESTS: &str = r#"
test "passes" {
    let text = "a,b".split(",").map(|w| w.to_string()).collect<List<String>>()
    assert(text.len() == 2)?
}

test "leaks" {
    unsafe {
        let p = __alloc(16, 8)
        assert(p != CPtr.null())?
    }
}
"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("carrot-library-code-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create a temporary directory");
        TempDir(path)
    }

    fn carrot(&self, args: &[&str], inline: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(args).current_dir(&self.0).env("CARROT_HOME", self.0.join("home"));
        for name in ["CARROT_NO_LIBRARY_CODE", "CARROT_NO_STD_CACHE", "CARROT_STD_CACHE_DIR"] {
            command.env_remove(name);
        }
        if inline {
            command.env("CARROT_NO_LIBRARY_CODE", "1");
        }
        command.output().expect("run carrot")
    }

    /// The archives in the cache.
    fn archives(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.0.join("home/cache/std/libraries")) else { return Vec::new() };
        let mut found: Vec<PathBuf> = entries
            .map(|e| e.expect("read the cache").path())
            .filter(|p| p.extension().is_some_and(|e| e == "lib" || e == "a"))
            .collect();
        found.sort();
        found
    }

    /// The stored libraries of `package`.
    fn stored(&self, package: &str) -> Vec<PathBuf> {
        let entries = fs::read_dir(self.0.join("home/cache/std/libraries")).expect("read the cache");
        entries
            .map(|e| e.expect("read the cache").path())
            .filter(|p| file_name(p).starts_with(&format!("{package}-")) && p.extension().is_some_and(|e| e == "ctlib"))
            .collect()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("create the directory");
        fs::write(path, text).expect("write a source file");
    }

    /// Builds the package `app`, and gives the log of the phases and what the program prints.
    fn build_app(&self, inline: bool) -> (String, String) {
        self.build("app", inline)
    }

    fn build(&self, package: &str, inline: bool) -> (String, String) {
        let exe = self.0.join(format!("{package}{}", if cfg!(windows) { ".exe" } else { ".out" }));
        let out = self.carrot(&["build", "-v", package, "-o", exe.to_str().expect("a UTF-8 path")], inline);
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        (log, run(&exe))
    }
}

/// `app` uses `middle`, which uses `base`.
fn workspace(tag: &str) -> TempDir {
    let dir = TempDir::new(tag);
    dir.write("base/carrot.toml", "[package]\nname = \"base\"\nversion = \"0.1.0\"\n");
    dir.write("base/src/base.ct", BASE);
    dir.write(
        "middle/carrot.toml",
        "[package]\nname = \"middle\"\nversion = \"0.1.0\"\n\n[dependencies]\nbase = { path = \"../base\" }\n",
    );
    dir.write("middle/src/middle.ct", MIDDLE);
    dir.write(
        "app/carrot.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nmiddle = { path = \"../middle\" }\nbase = { path = \"../base\" }\n",
    );
    dir.write("app/src/main.ct", APP);
    dir
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// Runs a freshly copied compiler. On Linux another test thread may fork while that copy is still open for
/// writing, and its not-yet-exec'd child briefly holds the copy busy (`ETXTBSY`); wait for that child to exec.
fn run_packaged_compiler(command: &mut Command) -> Output {
    for _ in 0..200 {
        match command.output() {
            Ok(output) => return output,
            Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("run the packaged compiler: {error}"),
        }
    }
    panic!("run the packaged compiler: executable stayed busy");
}

fn run(exe: &Path) -> String {
    let out = Command::new(exe).output().expect("run the program");
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    text(&out.stdout)
}

#[test]
fn exported_c_fn_in_a_library_dependency_is_defined_once() {
    let dir = TempDir::new("exported-library");
    dir.write("base/carrot.toml", "[package]\nname = \"base\"\nversion = \"0.1.0\"\n");
    // Two archive providers and an export in the final executable must compare equal for the
    // same private function. A different target remains distinct. The record also exercises
    // an indirect/sret C ABI rather than just the scalar calling convention.
    let mut module = String::from(
        r#"
        fn scaled(n: i64): i64 { n * 2 }
        type Callback = c fn(i32): i32
        struct Triple : C, Copy { a: i64, b: i64, c: i64 }
        type Transform = c fn(Triple): Triple
        priv c fn plus_one(n: i32): i32 { n + 1 }
        priv c fn minus_one(n: i32): i32 { n - 1 }
        priv c fn rotate(t: Triple): Triple { Triple { a: t.b, b: t.c, c: t.a } }
        fn left(): Callback { unsafe { plus_one } }
        fn right(): Callback { unsafe { plus_one } }
        fn transform(): Transform { unsafe { rotate } }
        c fn exported_answer(): i32 {
            unsafe {
                let f: Callback = plus_one
                let other: Callback = minus_one
                let l = left()
                let r = right()
                if (f as usize) != (l as usize) || (l as usize) != (r as usize) || (f as usize) == (other as usize) { return -10 }
                let work = transform()
                let rotated = work(Triple { a: 12, b: 41, c: 19 })
                f(rotated.a as i32)
            }
        }
    "#,
    );
    // Force multiple actual archive members, not merely an opt-in whose planner returns one.
    for i in 0..80 {
        module.push_str(&format!("fn k{i}(n: i32): i32 {{\n    let mut a = n\n"));
        for j in 0..32 {
            module.push_str(&format!("    a = a ^ {}\n", i + j));
        }
        module.push_str("    a\n}\n");
    }
    dir.write("base/src/base.ct", &module);
    dir.write(
        "app/carrot.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nbase = { path = \"../base\" }\n",
    );
    dir.write(
        "app/src/main.ct",
        "use base.{scaled, k0}\n\nc {\n    priv fn exported_answer(): i32\n}\n\nfn main() {\n    let answer = unsafe { exported_answer() }\n    println(\"{} {answer} {}\", scaled(5), k0(17))\n}\n",
    );
    let exe = dir.0.join(if cfg!(windows) { "app.exe" } else { "app.out" });
    let build = |profile: &str, direct: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
        cmd.env_remove("CARROT_DIRECT_ARCHIVES");
        if !direct {
            cmd.env("CARROT_DIRECT_ARCHIVES", "0");
        }
        cmd.current_dir(&dir.0)
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_TARGET_DIR", dir.0.join("target"))
            .env_remove("CARROT_MAKE_BUNDLE")
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_WHOLE_MODULE")
            .env_remove("CARROT_CODEGEN_UNITS")
            .env_remove("CARROT_EXPERIMENTAL_DIRECT_ARCHIVES")
            .args(["build", "--backend", "llvm", "--offline", "--profile", profile, "-v", "-j1", "app", "-o"])
            .arg(&exe)
            .output()
            .unwrap()
    };
    for profile in ["dev", "release"] {
        for direct in [false, true] {
            let out = build(profile, direct);
            let log = text(&out.stderr);
            assert!(out.status.success(), "{log}");
            assert_eq!(log.contains("direct archive `base`"), direct, "{log}");
            assert!(!log.contains("not kept"), "{log}");
            assert_eq!(run(&exe), "10 42 17\n");
        }
    }
}

#[test]
fn the_archive_is_made_once_and_gives_the_same_program() {
    let dir = TempDir::new("build");
    fs::write(dir.0.join("main.ct"), PROGRAM).expect("write the program");
    let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
    let output = exe.to_str().expect("a UTF-8 path");
    let mut printed = Vec::new();
    for inline in [true, false, false] {
        let out = dir.carrot(&["build", "-v", "main.ct", "-o", output], inline);
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        // The first build that may use the archive makes it, and no other does.
        assert_eq!(log.contains("phase library code `std`:"), !inline && printed.len() == 1, "{log}");
        assert_eq!(dir.archives().len(), usize::from(!inline), "{log}");
        printed.push(run(&exe));
    }
    assert_eq!(printed[0], "3 b\n25\ntrue\none\n42\ndrop one\ndrop two\n");
    assert_eq!(printed[1], printed[0]);
    assert_eq!(printed[2], printed[0]);
    // An optimized build has an optimized archive.
    for _ in 0..2 {
        let out = dir.carrot(&["build", "--release", "-v", "main.ct", "-o", output], false);
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(dir.archives().len(), 2);
        assert_eq!(run(&exe), printed[0]);
    }
}

#[test]
fn native_entry_passes_args_and_flushes_output_inline_and_from_std_archive() {
    let dir = TempDir::new("process-io-abi");
    dir.write(
        "main.ct",
        r#"
use std.env
fn main() {
    let args = env.args()
    println("argc={args.len()}")
    print(args[1].as_str())
    print("|")
    print(args[2].as_str())
    eprint("stderr")
}
"#,
    );
    let exe = dir.0.join(if cfg!(windows) { "process-io.exe" } else { "process-io" });
    for inline in [true, false] {
        let output = dir.carrot(&["build", "--backend", "llvm", "-v", "main.ct", "-o", exe.to_str().unwrap()], inline);
        let log = text(&output.stderr);
        assert!(output.status.success(), "{log}");
        assert_eq!(log.contains("phase library code `std`:"), !inline, "{log}");
        let run = Command::new(&exe).args(["first arg", "second"]).output().expect("run process I/O fixture");
        assert!(run.status.success(), "{}", text(&run.stderr));
        assert_eq!(run.stdout, b"argc=3\nfirst arg|second");
        assert_eq!(run.stderr, b"stderr");
    }
}

#[test]
fn debug_and_release_share_checked_libraries_but_not_error_traces() {
    // Exercise both orders: a library first checked without traces must retain every location for a later build.
    for release_first in [false, true] {
        let dir = workspace(if release_first { "release-first" } else { "debug-first" });
        if release_first {
            // With identical optimization and overflow settings, only debug-assertions (ERR7) separates archives.
            let manifest = fs::read_to_string(dir.0.join("app/carrot.toml")).unwrap();
            dir.write(
                "app/carrot.toml",
                &format!("{manifest}\n[profile.release]\nopt-level = 0\noverflow-checks = true\n"),
            );
        }
        dir.write(
            "base/src/base.ct",
            r#"fn read(): Result<i32, IoError> {
    Result.Err(IoError.Read { path: "cfg".to_string(), kind: IoErrorKind.NotFound, os_code: Option.None })
}

fn load(): Result<i32> {
    let n = read().context("loading")?
    Result.Ok(n)
}
"#,
        );
        dir.write(
            "middle/src/middle.ct",
            "use base.load\n\nfn fetch(): Result<i32> {\n    let n = load()?\n    Result.Ok(n)\n}\n",
        );
        dir.write(
            "app/src/main.ct",
            r#"use middle.fetch

fn main() {
    match fetch() {
        Result.Ok(_) => println("ok"),
        Result.Err(e) => {
            println("{e}")
            for f in e.frames {
                println("{f.func} {f.line}:{f.col}")
            }
        }
    }
}
"#,
        );
        let exe = dir.0.join(format!("out{}", std::env::consts::EXE_SUFFIX));
        for (i, release) in [release_first, !release_first].into_iter().enumerate() {
            let mut args = vec!["build", "-v", "app", "-o", exe.to_str().expect("a UTF-8 path")];
            if release {
                args.push("--release");
            }
            let out = dir.carrot(&args, false);
            let log = text(&out.stderr);
            assert!(out.status.success(), "{log}");
            assert_eq!(made(&log), ["std", "base", "middle"], "{log}");
            assert_eq!(dir.archives().len(), 3 * (i + 1), "{log}");
            if i == 1 {
                // Only main.ct is parsed. The library ASTs and their checked bodies come from the first build.
                assert!(log.contains("  parse (1 files):"), "{log}");
            }
            let mut libraries: Vec<_> = fs::read_dir(dir.0.join("home/cache/std/libraries"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".ctlib"))
                .map(|name| name.split_once('-').unwrap().0.to_string())
                .collect();
            libraries.sort();
            assert_eq!(libraries, ["base", "middle", "std"], "{log}");
            let frames = if release { "" } else { "load 6:13\nload 6:38\nfetch 4:19\n" };
            assert_eq!(run(&exe), format!("loading: cannot read cfg: not found\n{frames}"), "{log}");
        }
    }
}

#[test]
fn a_test_build_has_an_archive_with_the_checking_allocator() {
    let dir = TempDir::new("test");
    fs::write(dir.0.join("main.ct"), TESTS).expect("write the tests");
    for _ in 0..2 {
        let out = dir.carrot(&["test", "main.ct"], false);
        let log = text(&out.stdout) + &text(&out.stderr);
        assert!(!out.status.success(), "{log}");
        // The buffer a library function allocated is the one the program's runtime reports.
        assert!(log.contains("1 passed") && log.contains("1 failed") && log.contains("leak"), "{log}");
        assert_eq!(dir.archives().len(), 1, "{log}");
    }
}

#[test]
fn a_damaged_cache_directory_does_not_fail_the_build() {
    let dir = TempDir::new("blocked");
    fs::write(dir.0.join("main.ct"), "fn main() {\n    println(\"ok\")\n}\n").expect("write the program");
    // A file where the cache directory should be: nothing can be stored.
    fs::write(dir.0.join("home"), "").expect("write the file");
    let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
    let out =
        dir.carrot(&["build", "--backend=llvm", "-v", "main.ct", "-o", exe.to_str().expect("a UTF-8 path")], false);
    let log = text(&out.stderr);
    assert!(out.status.success(), "{log}");
    assert!(log.contains("phase library code `std`: not kept:"), "{log}");
    assert_eq!(run(&exe), "ok\n");
}

/// The packages whose checks or code generation ran, by the `-v` log: an archive that was made names its library.
fn made(log: &str) -> Vec<&str> {
    let names = log.lines().filter_map(|line| line.strip_prefix("phase library code `")?.split_once('`'));
    names.map(|(name, _)| name).collect()
}

const RELINKED: &str = "only private bodies of dependencies changed";

#[test]
fn an_edit_in_a_private_body_of_a_dependency_compiles_that_package_and_links() {
    let dir = workspace("relink");
    let (log, printed) = dir.build_app(false);
    assert_eq!(made(&log), ["std", "base", "middle"], "{log}");
    assert_eq!(printed, "25 2\n");

    // `middle` and `app` see the same interface: neither is checked or compiled.
    dir.write("base/src/base.ct", &BASE.replace("n * 2", "n * 3"));
    let (log, printed) = dir.build_app(false);
    assert_eq!(made(&log), ["base"], "{log}");
    assert!(log.contains(RELINKED) && !log.contains("phase codegen"), "{log}");
    assert_eq!(printed, "35 2\n");
    assert_eq!(dir.build_app(true).1, printed, "the same program as without the archives");

    // Back to a version that has an archive: only the link runs.
    dir.write("base/src/base.ct", BASE);
    let (log, printed) = dir.build_app(false);
    assert_eq!((made(&log), printed.as_str()), (vec![], "25 2\n"), "{log}");

    // An edit in `middle` leaves `base` alone.
    dir.write("middle/src/middle.ct", &MIDDLE.replace("i64 = 0", "i64 = 100"));
    let (log, printed) = dir.build_app(false);
    assert_eq!((made(&log), printed.as_str()), (vec!["middle"], "125 2\n"), "{log}");
    assert!(log.contains(RELINKED), "{log}");
}

/// A library with a private type that only its tests use, and one that a generic function needs.
const HIDING: &str = r#"
interface Named {
    fn title(&self): String
}

fn describe<T: Named>(x: &T): String {
    "<{x.title()}>"
}

priv struct ForTests {
    id: i64,
}

ForTests {
    fn new(): ForTests {
        ForTests { id: 1 }
    }
}

ForTests: Named {
    fn title(&self): String {
        describe_id(self.id)
    }
}

priv fn describe_id(n: i64): String {
    "id {n}"
}

priv struct Doubler {
    by: i64,
}

Doubler {
    fn apply(&self, n: i64): i64 {
        self.by * n
    }
}

fn doubled<T: Named>(x: &T, n: i64): i64 {
    if x.title().len() == 0 { 0 } else { Doubler { by: 2 }.apply(n) }
}

test "a type of the tests" {
    assert_eq(describe(&ForTests.new()).as_str(), "<id 1>")?
}
"#;

const HIDING_APP: &str = r#"
use kit.{Named, describe, doubled}

struct Cat {}

Cat: Named {
    fn title(&self): String {
        "cat".to_string()
    }
}

fn main() {
    println("{describe(&Cat {})} {doubled(&Cat {}, 21)}")
}
"#;

/// An archive holds what another package can use (CL14): not the methods of a private type only the tests use, nor the
/// instances for it. A program compiles the ones a generic function takes it to.
#[test]
fn an_archive_leaves_out_what_only_the_tests_of_its_library_use() {
    let dir = TempDir::new("hiding");
    dir.write("kit/carrot.toml", "[package]\nname = \"kit\"\nversion = \"0.1.0\"\n");
    dir.write("kit/src/kit.ct", HIDING);
    dir.write(
        "app/carrot.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nkit = { path = \"../kit\" }\n",
    );
    dir.write("app/src/main.ct", HIDING_APP);
    for profile in ["dev", "release"] {
        for inline in [false, true] {
            let exe = dir.0.join(if cfg!(windows) { "app.exe" } else { "app.out" });
            let exe_text = exe.to_str().expect("a UTF-8 path");
            let out = dir.carrot(&["build", "-v", "app", "--profile", profile, "-o", exe_text], inline);
            assert!(out.status.success(), "{}", text(&out.stderr));
            assert_eq!(made(&text(&out.stderr)).contains(&"kit"), !inline, "{}", text(&out.stderr));
            assert_eq!(run(&exe), "<cat> 42\n");
        }
    }
    let archives: Vec<PathBuf> = dir.archives().into_iter().filter(|p| file_name(p).starts_with("kit-")).collect();
    assert_eq!(archives.len(), 2, "one for each profile: {archives:?}");
    for path in archives {
        let archive = fs::read(&path).expect("read the archive");
        assert!(!archive.windows(8).any(|w| w == b"ForTests"), "{} has the tests' code", path.display());
    }
    // The tests of the library still have it.
    let out = dir.carrot(&["test", "kit"], false);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
}

/// A library with instances of its generic functions for three types, two of them with the same layout, and enough
/// functions for an archive of several units. `Leaf` calls differ between those two.
fn instances() -> String {
    let mut source = String::from(
        "struct Meters: Copy { value: i64 }\nstruct Grams: Copy { value: i64 }\nstruct Small: Copy { value: i32 }\n\n\
         interface Unit { fn unit(&self): i64 }\nMeters: Unit { fn unit(&self): i64 { 1 } }\n\
         Grams: Unit { fn unit(&self): i64 { 2 } }\n\n",
    );
    for i in 0..160 {
        // No two of them are the same function.
        let limit = 1000 + i;
        let steps: String = (0..6)
            .map(|s| {
                format!(
                    "        if k % {} == {s} {{ y = x }}\n        if k % {} == 1 {{ x = y }}\n",
                    s + 7,
                    s + 3 + i % 5
                )
            })
            .collect();
        source += &format!(
            "fn mix{i}<T: Copy>(a: T, b: T, n: i64): T {{\n    let mut x = a\n    let mut y = b\n    let mut k: i64 = 0\n    \
             while k < n {{\n        let t = x\n        x = y\n        y = t\n{steps}        k += 1\n    }}\n    \
             if n > {limit} {{ mix{i}(y, x, n - {limit}) }} else {{ x }}\n}}\n\n\
             fn meters{i}(a: i64, b: i64): i64 {{ mix{i}(Meters {{ value: a }}, Meters {{ value: b }}, {i}).value }}\n\
             fn grams{i}(a: i64, b: i64): i64 {{ mix{i}(Grams {{ value: a }}, Grams {{ value: b }}, {i}).value }}\n\
             fn small{i}(a: i32, b: i32): i32 {{ mix{i}(Small {{ value: a }}, Small {{ value: b }}, {i}).value }}\n\n"
        );
    }
    let steps: String = (0..12).map(|s| format!("    if n > {s} {{ sum = sum * 3 + x.unit() }}\n")).collect();
    source += &format!("fn weigh<T: Unit>(x: &T, n: i64): i64 {{\n    let mut sum: i64 = 0\n{steps}    sum\n}}\n\n");
    source += "fn weigh_meters(n: i64): i64 { weigh(&Meters { value: 0 }, n) }\n\
               fn weigh_grams(n: i64): i64 { weigh(&Grams { value: 0 }, n) }\n";
    source
}

/// An optimized archive has one copy of the instances that come out the same (CL14), and the program cannot tell.
#[test]
fn an_optimized_archive_compiles_identical_instances_once() {
    let dir = TempDir::new("instances");
    dir.write("kit/carrot.toml", "[package]\nname = \"kit\"\nversion = \"0.1.0\"\n");
    dir.write("kit/src/kit.ct", &instances());
    dir.write(
        "app/carrot.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nkit = { path = \"../kit\" }\n",
    );
    // A direct call of each instance, one a program makes itself, and one through a function value.
    let mut app = String::from("use kit\n\nfn main() {\n    let mut sum: i64 = 0\n");
    for i in 0..160 {
        app += &format!(
            "    sum = (sum * 7 + kit.meters{i}(3, 5) + kit.grams{i}(11, 13) + (kit.small{i}(17, 19) as i64)) % 1000003\n"
        );
    }
    app += "    println(\"{sum}\")\n    println(\"{kit.weigh_meters(20)} {kit.weigh_grams(20)}\")\n    \
            println(\"{kit.mix7(kit.Grams { value: 1 }, kit.Grams { value: 2 }, 2500).value}\")\n}\n";
    dir.write("app/src/main.ct", &app);
    let mut printed = Vec::new();
    for (profile, inline) in [("dev", false), ("release", false), ("release", true)] {
        let exe = dir.0.join(if cfg!(windows) { "app.exe" } else { "app.out" });
        let exe_text = exe.to_str().expect("a UTF-8 path");
        let out = dir.carrot(&["build", "-v", "app", "--profile", profile, "-o", exe_text], inline);
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        if !inline {
            let line = log.lines().find(|l| l.contains("direct archive `kit`")).unwrap_or_else(|| panic!("{log}"));
            // `mix` for `Grams` is the one for `Meters`; `weigh` is not, because the two call different functions.
            assert_eq!(line.contains("160 function(s) the same as another"), profile == "release", "{line}");
        }
        printed.push(run(&exe));
    }
    assert!(printed.iter().all(|p| *p == printed[0]), "{printed:?}");
    assert!(printed[0].contains("265720 531440"), "{printed:?}");
}

fn file_name(path: &Path) -> String {
    path.file_name().expect("a file name").to_string_lossy().to_string()
}

/// The entries a stored library's round added to the state before it, when the file holds them undamaged.
fn entries(path: &Path) -> Option<Vec<u8>> {
    carrot_ctlib::LibraryFile::open(path)?.section(carrot_ctlib::format::ENTRIES)
}

/// The state after a library is what its round added to the states before it, which other files hold (CL12). When one of
/// those is gone, damaged, or another one, the libraries from there on are checked again.
#[test]
fn a_lost_or_damaged_layer_is_checked_again() {
    let dir = workspace("layers");
    assert_eq!(dir.build_app(false).1, "25 2\n");
    let [base] = dir.stored("base").try_into().expect("one `base`");
    let whole = fs::read(&base).expect("read the library");
    let kept = entries(&base).expect("`base` has a state");
    let at = whole.windows(kept.len()).position(|part| part == kept).expect("the entries are in the file");
    let mut changed = whole.clone();
    changed[at + kept.len() / 2] ^= 1;
    // A file that is right on its own, and not the one `middle` is on top of: the checksums of the section and of the
    // section table are those of the changed entries.
    let mut other = changed.clone();
    let section = other.windows(4).position(|tag| tag == b"ENTR").expect("the section's record");
    let sum = carrot_ctlib::format::hash64(&other[at..at + kept.len()]);
    other[section + 16..section + 24].copy_from_slice(&sum.to_le_bytes());
    let sections = u32::from_le_bytes(other[12..16].try_into().expect("four bytes")) as usize;
    let sum = carrot_ctlib::format::hash64(&other[48..48 + 24 * sections]);
    other[24..32].copy_from_slice(&sum.to_le_bytes());
    // What `middle` says of the layers it is on top of.
    let [middle] = dir.stored("middle").try_into().expect("one `middle`");
    let below = |path: &Path| carrot_ctlib::LibraryFile::open(path)?.section(carrot_ctlib::format::BASE);
    let on = below(&middle);
    assert!(on.is_some());
    let forged = 4;
    let cases = [None, Some(changed), Some(whole[..at + 1].to_vec()), Some(whole[..20].to_vec()), Some(other)];
    for (i, case) in cases.into_iter().enumerate() {
        match case {
            Some(bytes) => {
                fs::write(&base, bytes).expect("damage the library");
                assert!(entries(&base).as_ref() != Some(&kept), "case {i} changes nothing");
            }
            None => fs::remove_file(&base).expect("remove the library"),
        }
        // Another text of the program, so that it is checked on top of the libraries.
        dir.write("app/src/main.ct", &APP.replace("(1, 2)", &format!("({i}, 3)")));
        let (log, printed) = dir.build_app(false);
        assert_eq!(printed, format!("25 {}\n", i.max(3)), "case {i}: {log}");
        if i == forged {
            assert!(below(&middle) != on, "`middle` is not checked again on top of the other `base`: {log}");
        } else {
            assert!(entries(&base).as_ref() == Some(&kept), "case {i}: `base` is not stored again: {log}");
            assert!(below(&middle) == on, "case {i}: `middle` is on top of another `base`: {log}");
        }
        // The code of the libraries did not change, so none is compiled again.
        assert!(made(&log).is_empty(), "case {i}: {log}");
    }
}

/// Programs whose chains start alike and go on differently share the layers of the start, and each has its own after it.
#[test]
fn programs_with_different_chains_share_the_layers_they_have_in_common() {
    let dir = workspace("chains");
    let manifest = |name: &str, deps: &[&str]| {
        let deps: String = deps.iter().map(|dep| format!("{dep} = {{ path = \"../{dep}\" }}\n")).collect();
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{deps}")
    };
    dir.write("other/carrot.toml", &manifest("other", &["base"]));
    dir.write(
        "other/src/other.ct",
        "use base.{scaled, largest}\n\nfn shifted(n: i64): i64 {\n    largest(scaled(n) + 100, 7)\n}\n",
    );
    dir.write("second/carrot.toml", &manifest("second", &["base", "other"]));
    let second =
        "use base.largest\nuse other.shifted\n\nfn main() {\n    println(\"{shifted(5)} {largest(1, 2)}\")\n}\n";
    dir.write("second/src/main.ct", second);
    dir.write("third/carrot.toml", &manifest("third", &["middle", "other"]));
    let third = "use middle.summed\nuse other.shifted\n\nfn main() {\n    println(\"{summed(5)} {shifted(5)}\")\n}\n";
    dir.write("third/src/main.ct", third);

    assert_eq!(dir.build("app", false).1, "25 2\n");
    let before = ["std", "base", "middle"].map(|package| dir.stored(package));
    let texts = before.each_ref().map(|files| fs::read(&files[0]).expect("read the library"));
    assert_eq!(dir.build("second", false).1, "111 2\n");
    assert_eq!(dir.build("third", false).1, "25 111\n");
    // Neither program checked again what the first had checked: its files are the ones it wrote.
    assert_eq!(["std", "base", "middle"].map(|package| dir.stored(package)), before);
    assert_eq!(before.each_ref().map(|files| fs::read(&files[0]).expect("read the library")), texts);
    // `other` comes after `base` in one chain and after `middle` in the other. Neither holds what is before it.
    let others = dir.stored("other");
    assert_eq!(others.len(), 2, "{others:?}");
    let std = entries(&before[0][0]).expect("the state of `std`").len();
    for other in &others {
        let own = entries(other).expect("the state of `other`").len();
        assert!(own < std / 20, "{own} bytes on top of the {std} of `std`");
    }
    // Every chain reads back.
    dir.write("app/src/main.ct", &APP.replace("(1, 2)", "(4, 2)"));
    dir.write("second/src/main.ct", &second.replace("(1, 2)", "(4, 2)"));
    dir.write("third/src/main.ct", &third.replace("summed(5)", "summed(4)"));
    for (package, printed) in [("app", "25 4\n"), ("second", "111 4\n"), ("third", "16 111\n")] {
        let (log, got) = dir.build(package, false);
        assert_eq!(got, printed, "{log}");
        assert!(made(&log).is_empty(), "{log}");
    }
}

#[test]
fn a_change_dependents_can_see_compiles_them_again() {
    let dir = workspace("interface");
    assert_eq!(dir.build_app(false).1, "25 2\n");
    // A generic body is compiled into the packages that use it.
    dir.write("base/src/base.ct", &BASE.replace("a > b", "a < b"));
    let (log, printed) = dir.build_app(false);
    assert!(!log.contains(RELINKED) && made(&log).contains(&"middle"), "{log}");
    assert_eq!(printed, "10 1\n");
    // A signature: the error is in the dependent, as in a build without libraries.
    dir.write(
        "base/src/base.ct",
        &BASE.replace("scaled(n: i64)", "scaled(n: String)").replace("helper(n)", "helper(1)"),
    );
    let out = dir.carrot(&["build", "app", "-o", "bad"], false);
    let log = text(&out.stderr);
    assert!(!out.status.success() && log.contains("middle") && log.contains("E0003"), "{log}");
    assert_eq!(log, text(&dir.carrot(&["build", "app", "-o", "bad"], true).stderr));
    // An error in a private body is reported too.
    dir.write("base/src/base.ct", &BASE.replace("n * 2", "\"two\""));
    let out = dir.carrot(&["build", "app", "-o", "bad"], false);
    assert!(!out.status.success() && text(&out.stderr).contains("base"), "{}", text(&out.stderr));
}

#[test]
fn a_constant_made_by_a_dependencys_private_body_follows_it() {
    let dir = workspace("const");
    let app = APP.replace("fn main", "const FIXED: i64 = summed(5)\n\nfn main").replace("{summed(5)}", "{FIXED}");
    dir.write("app/src/main.ct", &app);
    assert_eq!(dir.build_app(false).1, "25 2\n");
    dir.write("base/src/base.ct", &BASE.replace("n * 2", "n * 3"));
    let (log, printed) = dir.build_app(false);
    assert_eq!(printed, "35 2\n", "{log}");
    assert!(!log.contains(RELINKED), "{log}");
}

#[test]
fn builds_at_the_same_time_share_one_cache() {
    let dir = workspace("concurrent");
    // Each builder has a program and a target directory of its own; the libraries are shared, and one is edited.
    let builders = 6;
    for i in 0..builders {
        let manifest = fs::read_to_string(dir.0.join("app/carrot.toml")).expect("read the manifest");
        dir.write(&format!("app{i}/carrot.toml"), &manifest.replace("\"app\"", &format!("\"app{i}\"")));
        dir.write(&format!("app{i}/src/main.ct"), &APP.replace("(1, 2)", &format!("({i}, 0)")));
    }
    for round in 2..4 {
        dir.write("base/src/base.ct", &BASE.replace("n * 2", &format!("n * {round}")));
        std::thread::scope(|scope| {
            for i in 0..builders {
                let dir = &dir;
                scope.spawn(move || {
                    let exe = dir.0.join(format!("out{i}{}", std::env::consts::EXE_SUFFIX));
                    let args = ["build", &format!("app{i}"), "-o", exe.to_str().expect("a UTF-8 path")];
                    let out = dir.carrot(&args, false);
                    assert!(out.status.success(), "{}", text(&out.stderr));
                    assert_eq!(run(&exe), format!("{} {i}\n", 5 + 10 * round));
                });
            }
        });
    }
    // Nothing is left half written, in the cache or in its directory of archive members.
    let mut directories = vec![dir.0.join("home/cache/std/libraries")];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).expect("read the cache") {
            let entry = entry.expect("read the cache");
            if entry.file_type().expect("read the cache").is_dir() {
                directories.push(entry.path());
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let known = [".ctlib", ".code", ".lib", ".a", ".cobj"].iter().any(|end| name.ends_with(end));
            assert!(known, "{name}");
        }
    }
}

#[test]
fn a_package_with_a_module_named_like_a_dependency_links() {
    let dir = workspace("names");
    dir.write("app/src/base.ct", "fn scaled(n: i64): i64 {\n    n + 1000\n}\n");
    dir.write(
        "app/src/main.ct",
        "use base.scaled\nuse middle.summed\n\nfn main() {\n    println(\"{scaled(1)} {summed(5)}\")\n}\n",
    );
    let (log, printed) = dir.build_app(false);
    assert_eq!(printed, "1001 25\n", "{log}");
    assert_eq!(dir.build_app(true).1, printed);
}

#[test]
fn a_packaged_compiler_uses_the_std_it_came_with() {
    let dir = TempDir::new("packaged");
    dir.write("main.ct", "fn main() {\n    println(\"ok\")\n}\n");
    let compiler = Path::new(env!("CARGO_BIN_EXE_carrot"));
    let bytes = fs::read(compiler).expect("read the compiler");
    let identity = format!("{} {}\n", bytes.len(), carrot_sha256::hex(&bytes));
    let name = compiler.file_name().expect("a file name");
    let carrot = |release: &str, variables: &[(&str, PathBuf)]| {
        let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
        let mut command = Command::new(dir.0.join(release).join(name));
        command.args(["build", "--backend=llvm", "-v", "main.ct", "-o"]).arg(&exe).current_dir(&dir.0);
        command
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_STD_CACHE_DIR");
        command.env("CARROT_HOME", dir.0.join(release).join("home")).envs(variables.iter().cloned());
        let out = run_packaged_compiler(&mut command);
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert_eq!(run(&exe), "ok\n");
        log.contains("phase library code `std`:")
    };
    // Two releases made from one compiler, in different places and at different times, hold the same files.
    let library_files = |release: &str| -> Vec<(String, Vec<u8>)> {
        let entries = fs::read_dir(dir.0.join(release).join("lib/carrot/libraries")).expect("read the libraries");
        let mut files: Vec<(String, Vec<u8>)> = entries
            .map(|entry| entry.expect("read an entry"))
            .map(|entry| {
                (entry.file_name().to_string_lossy().to_string(), fs::read(entry.path()).expect("read a file"))
            })
            .collect();
        files.sort();
        files
    };
    for release in ["one", "two"] {
        dir.write(&format!("{release}/lib/carrot/compiler"), &identity);
        fs::copy(compiler, dir.0.join(release).join(name)).expect("copy the compiler");
        assert!(carrot(release, &[("CARROT_STD_CACHE_DIR", dir.0.join(release).join("lib/carrot"))]));
    }
    let names = |files: &[(String, Vec<u8>)]| files.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    let (one, two) = (library_files("one"), library_files("two"));
    assert_eq!(names(&one), names(&two));
    assert!(one == two, "the files of one compiler differ: {:?}", names(&one));

    // An installed release makes nothing again, and leaves the cache alone.
    assert!(!carrot("two", &[]), "the packaged code was not used");
    assert!(!dir.0.join("two/home/cache/std/libraries").exists());
    // Corrupt an actual packaged archive without changing its manifest or size.
    // The linker must never receive it. Rebuild once into the user's writable
    // cache, then reuse the repair without changing the installed distribution.
    let (archive, good) = one.iter().find(|(name, _)| name.ends_with(".a") || name.ends_with(".lib")).unwrap();
    let mut damaged = good.clone();
    let offset = damaged.len() / 2;
    damaged[offset] ^= 0x5a;
    let installed = dir.0.join("one/lib/carrot/libraries").join(archive);
    fs::write(&installed, &damaged).unwrap();
    assert!(carrot("one", &[]), "the corrupt packaged archive was not rebuilt");
    assert_eq!(fs::read(&installed).unwrap(), damaged, "the install must remain read-only");
    let repaired = dir.0.join("one/home/cache/std/libraries").join(archive);
    assert_eq!(&fs::read(&repaired).unwrap(), good, "the rebuilt archive differs from its clean twin");
    assert!(!carrot("one", &[]), "the intact repair was not reused");

    // Files packaged with another compiler are not this one's.
    dir.write("two/lib/carrot/compiler", "1 other\n");
    assert!(carrot("two", &[]), "another compiler's files were used");
}

/// Official packages for a bundle: `shout` uses `mark`, and `tally` has a constant read from a file and a static.
const OFFICIAL: &[(&str, &str)] = &[
    ("mark/carrot.toml", "[package]\nname = \"mark\"\nversion = \"0.1.0\"\n"),
    ("mark/src/mark.ct", "fn bang(): i32 {\n    33\n}\n"),
    ("shout/carrot.toml", "[package]\nname = \"shout\"\nversion = \"0.1.0\"\n"),
    ("shout/src/shout.ct", "use mark.bang\n\nfn loud(): i32 {\n    bang() + 1\n}\n"),
    ("tally/carrot.toml", "[package]\nname = \"tally\"\nversion = \"0.1.0\"\n"),
    ("tally/src/count.txt", "40"),
    (
        "tally/src/tally.ct",
        "const START: str = embed(\"count.txt\")\n\nstatic mut TOTAL: i64 = 2\n\nfn add(n: i64): i64 {\n    unsafe {\n        TOTAL += n\n        TOTAL\n    }\n}\n\nfn start(): str {\n    START\n}\n",
    ),
];

#[test]
fn a_packaged_compiler_uses_the_official_packages_it_came_with() {
    let dir = TempDir::new("bundled");
    dir.write("uses_all.ct", "use mark\nuse shout\nuse tally\n\nfn main() {\n    println(\"all\")\n}\n");
    dir.write("uses_mark.ct", "use mark\n\nfn main() {\n    println(\"{mark.bang()}\")\n}\n");
    dir.write(
        "uses_both.ct",
        "use shout\nuse tally\n\nfn main() {\n    println(\"{shout.loud()} {tally.start()} {tally.add(5)}\")\n}\n",
    );
    let compiler = Path::new(env!("CARGO_BIN_EXE_carrot"));
    let bytes = fs::read(compiler).expect("read the compiler");
    let identity = format!("{} {}\n", bytes.len(), carrot_sha256::hex(&bytes));
    let name = compiler.file_name().expect("a file name");
    // Builds `program` with the compiler of `release` and the packages beside it, and gives the log and the output.
    let carrot = |release: &str, program: &str, variables: &[(&str, PathBuf)]| -> (String, String) {
        let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
        let mut command = Command::new(dir.0.join(release).join(name));
        command.args(["build", "-v", program, "-o"]).arg(&exe).current_dir(&dir.0);
        command
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_STD_CACHE_DIR")
            .env_remove("CARROT_PACKAGES")
            .env_remove("CARROT_MAKE_BUNDLE");
        command.env("CARROT_HOME", dir.0.join(release).join("home")).envs(variables.iter().cloned());
        let out = run_packaged_compiler(&mut command);
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        (log.clone(), run(&exe))
    };
    let library_files = |release: &str| -> Vec<(String, Vec<u8>)> {
        let entries = fs::read_dir(dir.0.join(release).join("lib/carrot/libraries")).expect("read the libraries");
        let mut files: Vec<(String, Vec<u8>)> = entries
            .map(|entry| entry.expect("read an entry"))
            .map(|entry| {
                (entry.file_name().to_string_lossy().to_string(), fs::read(entry.path()).expect("read a file"))
            })
            .collect();
        files.sort();
        files
    };
    // Two releases in different places make the same bundle: the files of the packages, beside the compiler as in a
    // release archive, have portable names.
    for release in ["one", "two"] {
        for (path, source) in OFFICIAL {
            dir.write(&format!("{release}/packages/{path}"), source);
        }
        dir.write(&format!("{release}/lib/carrot/compiler"), &identity);
        fs::copy(compiler, dir.0.join(release).join(name)).expect("copy the compiler");
        let variables = [
            ("CARROT_STD_CACHE_DIR", dir.0.join(release).join("lib/carrot")),
            ("CARROT_MAKE_BUNDLE", PathBuf::from("1")),
        ];
        let (log, printed) = carrot(release, "uses_all.ct", &variables);
        assert_eq!(printed, "all\n");
        let mut previous = 0;
        for package in ["mark", "shout", "tally"] {
            let progress = format!("compiling package `{package}`");
            let at = log.find(progress.as_str()).unwrap_or_else(|| panic!("{package} has no progress line: {log}"));
            assert!(at >= previous, "progress is out of order at {package}: {log}");
            previous = at;
            assert!(log.contains(&format!("compiled package `{package}`")), "{package} finished silently: {log}");
            assert!(log.contains(&format!("phase library code `{package}`:")), "{package} was not compiled: {log}");
        }
    }
    let names = |files: &[(String, Vec<u8>)]| files.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    let (one, two) = (library_files("one"), library_files("two"));
    assert_eq!(names(&one), names(&two));
    assert!(one == two, "the bundles of one compiler differ: {:?}", names(&one));
    assert_eq!(names(&one).iter().filter(|name| name.ends_with(".bundle")).count(), 1, "{:?}", names(&one));
    // Only the last library of the bundle keeps the checked state; the others keep their packages.
    let ctlib = |package: &str| {
        one.iter().find(|(name, _)| name.starts_with(&format!("{package}-")) && name.ends_with(".ctlib"))
    };
    let (mark, tally) = (ctlib("mark").expect("mark's library"), ctlib("tally").expect("tally's library"));
    assert!(mark.1.len() < tally.1.len() / 4, "mark keeps a state: {} and {} bytes", mark.1.len(), tally.1.len());

    // An installed release checks and compiles none of them, whichever it uses, and leaves the cache alone.
    let (log, printed) = carrot("two", "uses_mark.ct", &[]);
    assert_eq!(printed, "33\n");
    assert!(!log.contains("phase library code"), "{log}");
    assert!(!log.contains("compiling package"), "{log}");
    let (log, printed) = carrot("two", "uses_both.ct", &[]);
    assert_eq!(printed, "34 40 7\n");
    assert!(!log.contains("phase library code"), "{log}");
    assert!(!log.contains("compiling package"), "{log}");
    assert!(!dir.0.join("two/home/cache/std/libraries").exists(), "the cache was written");
    // An edited package is not the bundled one: it is checked and compiled again.
    dir.write("two/packages/mark/src/mark.ct", "fn bang(): i32 {\n    32\n}\n");
    let (log, printed) = carrot("two", "uses_mark.ct", &[]);
    assert_eq!(printed, "32\n");
    assert!(log.contains("phase library code `mark`:"), "{log}");
}

/// An official package the program does not use can implement an interface for a type of `std`. Its methods for the
/// program's own instances of that type are not compiled into the program's libraries, so the program does not need
/// the native libraries of that package (issue #2057). A program that does use the package has the methods.
#[test]
fn an_unused_official_package_adds_no_methods_to_a_librarys_types() {
    let dir = TempDir::new("dormant-impl");
    let manifest = |name: &str, rest: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{rest}");
    dir.write("packages/mark/carrot.toml", &manifest("mark", ""));
    dir.write("packages/mark/src/mark.ct", "fn bang(): i32 {\n    33\n}\n");
    dir.write("packages/keeper/carrot.toml", &manifest("keeper", ""));
    // Nothing defines the C function, as when the package's `[link]` libraries are not on the command line.
    dir.write(
        "packages/keeper/src/keeper.ct",
        "c {\n    priv fn carrot_test_no_such_function(): i32\n}\n\ninterface Keep {\n    fn count(&self): i32\n    \
         fn native(&self): i32\n}\n\nShared<T>: Keep {\n    fn count(&self): i32 {\n        9\n    }\n\n    \
         fn native(&self): i32 {\n        unsafe { carrot_test_no_such_function() }\n    }\n}\n\nfn kept<T: Keep>(value: &T): i32 \
         {\n    value.count()\n}\n",
    );
    dir.write("core/carrot.toml", &manifest("core", ""));
    dir.write(
        "core/src/lib.ct",
        "use mark\n\nstruct Progress {\n    done: List<i32>,\n}\n\nfn start(): Shared<Progress> {\n    let mut done = \
         List<i32>.new()\n    done.push(mark.bang())\n    Shared.new(Progress { done })\n}\n",
    );
    for app in ["plain", "keeping"] {
        dir.write(&format!("{app}/carrot.toml"), &manifest(app, "\n[dependencies]\ncore = { path = \"../core\" }\n"));
    }
    let main = "use core\n\nfn main() {\n    println(\"{core.start().get().done[0]}\")\n}\n";
    dir.write("plain/src/main.ct", main);
    dir.write(
        "keeping/src/main.ct",
        "use core\nuse keeper.{Keep, kept}\n\nfn main() {\n    println(\"{core.start().count()} \
         {kept(&core.start())}\")\n}\n",
    );
    dir.write("uses_all.ct", "use keeper\nuse mark\n\nfn main() {\n    println(\"{mark.bang()}\")\n}\n");
    let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
    let carrot = |program: &str, bundle: bool| -> String {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(["build", "--backend", "llvm", "-v", program, "-o"]).arg(&exe).current_dir(&dir.0);
        command
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_MAKE_BUNDLE")
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_STD_CACHE_DIR", dir.0.join("cache"))
            .env("CARROT_PACKAGES", dir.0.join("packages"));
        if bundle {
            command.env("CARROT_MAKE_BUNDLE", "1");
        }
        let out = command.output().expect("run carrot");
        assert!(out.status.success(), "{program}: {}", text(&out.stderr));
        run(&exe)
    };
    assert_eq!(carrot("uses_all.ct", true), "33\n");
    assert_eq!(carrot("plain", false), "33\n");
    let archives = fs::read_dir(dir.0.join("cache/libraries")).expect("read the libraries");
    let code = archives
        .map(|entry| entry.expect("read an entry").path())
        .find(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("core-"))
                && path.extension().is_some_and(|extension| extension == "code")
        })
        .expect("the library was compiled");
    let defined = fs::read_to_string(code).expect("read what the archive defines");
    assert!(!defined.contains("keeper"), "{defined}");
    assert_eq!(carrot("keeping", false), "9 9\n");
}

/// An official package the program does not use may read at run time an annotation a library of the program writes.
/// Nothing calls it, so the program's libraries are still compiled once (issue #2139).
#[test]
fn an_unused_official_package_that_reads_an_annotation_leaves_a_programs_libraries_alone() {
    let dir = TempDir::new("dormant-annotations");
    let manifest = |name: &str, rest: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{rest}");
    dir.write("packages/labels/carrot.toml", &manifest("labels", ""));
    dir.write(
        "packages/labels/src/labels.ct",
        "annotation label on field {\n    name: str,\n}\n\nfn version(): i32 {\n    1\n}\n",
    );
    dir.write("packages/viewer/carrot.toml", &manifest("viewer", ""));
    dir.write(
        "packages/viewer/src/viewer.ct",
        "use labels.{label}\n\nfn label_of(f: FieldInfo): str {\n    match f.get<label>() {\n        Option.Some(l) \
         => l.name,\n        Option.None => \"none\",\n    }\n}\n",
    );
    dir.write("core/carrot.toml", &manifest("core", ""));
    dir.write(
        "core/src/lib.ct",
        "use labels.{label}\n\nstruct Row {\n    #[label(\"first\")]\n    a: i32,\n}\n\nfn answer(): i32 {\n    \
         Row { a: 42 }.a\n}\n",
    );
    dir.write("app/carrot.toml", &manifest("app", "\n[dependencies]\ncore = { path = \"../core\" }\n"));
    dir.write("app/src/main.ct", "use core\n\nfn main() {\n    println(\"{core.answer()}\")\n}\n");
    dir.write("uses_all.ct", "use labels\nuse viewer\n\nfn main() {\n    println(\"{labels.version()}\")\n}\n");
    let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
    let carrot = |program: &str, bundle: bool| -> (String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(["build", "--backend", "llvm", "-v", program, "-o"]).arg(&exe).current_dir(&dir.0);
        command
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_MAKE_BUNDLE")
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_STD_CACHE_DIR", dir.0.join("cache"))
            .env("CARROT_PACKAGES", dir.0.join("packages"));
        if bundle {
            command.env("CARROT_MAKE_BUNDLE", "1");
        }
        let out = command.output().expect("run carrot");
        assert!(out.status.success(), "{program}: {}", text(&out.stderr));
        (text(&out.stderr), run(&exe))
    };
    assert_eq!(carrot("uses_all.ct", true).1, "1\n");
    let (log, printed) = carrot("app", false);
    assert_eq!(printed, "42\n");
    assert!(log.contains("phase library code `core`:"), "{log}");
}

/// A value of 32 words or more is passed and returned through memory (`legalize.rs`), and a program calls a library's
/// archive with the same convention, directly, through a function value, and from a closure (issue #2139).
#[test]
fn large_values_cross_between_a_program_and_an_archive() {
    let dir = TempDir::new("large-values");
    dir.write("wide/carrot.toml", "[package]\nname = \"wide\"\nversion = \"0.1.0\"\n");
    dir.write(
        "wide/src/lib.ct",
        "enum Shape {\n    Empty,\n    Grid([i64; 40]),\n    Named(String, [i64; 36]),\n}\n\nfn grid(from: i64): Shape {\n    \
         let mut cells: [i64; 40] = [0; 40]\n    for i in 0 as usize..40 {\n        cells[i] = from + (i as i64)\n    }\n    \
         Shape.Grid(cells)\n}\n\nfn total(shape: Shape): i64 {\n    match shape {\n        Shape.Empty => 0,\n        \
         Shape.Grid(cells) => {\n            let mut sum: i64 = 0\n            for c in cells.iter() {\n                \
         sum += c\n            }\n            sum\n        }\n        Shape.Named(name, cells) => (name.len() as i64) + \
         cells[35],\n    }\n}\n\nfn renamed(shape: Shape, name: String): Shape {\n    match shape {\n        Shape.Grid(cells) \
         => {\n            let mut kept: [i64; 36] = [0; 36]\n            for i in 0 as usize..36 {\n                kept[i] = \
         cells[i]\n            }\n            Shape.Named(name, kept)\n        }\n        other => other,\n    }\n}\n\nfn \
         twice(make: Fn(i64): Shape, from: i64): i64 {\n    total(make(from)) + total(make(from + 1))\n}\n",
    );
    dir.write(
        "app/src/main.ct",
        "use wide.{Shape, grid, renamed, total, twice}\n\nfn main() {\n    println(\"{total(grid(1))}\")\n    let mut \
         shapes = List<Shape>.new()\n    for i in 0..3 {\n        shapes.push(renamed(grid(i as i64), \"shape\".to_string()))\n    \
         }\n    shapes.push(Shape.Empty)\n    let mut sum: i64 = 0\n    for s in shapes.into_iter() {\n        sum += total(s)\n    }\n    \
         println(\"{sum}\")\n    println(\"{twice(grid, 0)}\")\n    let base: i64 = 10\n    println(\"{twice(|n| grid(n + \
         base), 0)}\")\n}\n",
    );
    let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
    for profile in [&[][..], &["--release"][..]] {
        // One module for the program, and one module for each unit, declare the archive's functions alike.
        for units in [1, 4] {
            dir.write(
                "app/carrot.toml",
                &format!(
                    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nwide = {{ path = \"../wide\" }}\n\n\
                     [profile.dev]\ncodegen-units = {units}\n\n[profile.release]\ncodegen-units = {units}\n"
                ),
            );
            let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
            command.args(["build", "--backend", "llvm", "app", "-o"]).arg(&exe).args(profile).current_dir(&dir.0);
            command
                .env_remove("CARROT_NO_LIBRARY_CODE")
                .env("CARROT_HOME", dir.0.join("home"))
                .env("CARROT_STD_CACHE_DIR", dir.0.join("cache"))
                .env_remove("CARROT_CODEGEN_UNITS")
                .env("CARROT_VERIFY_IR", "1");
            let out = command.output().expect("run carrot");
            assert!(out.status.success(), "{}", text(&out.stderr));
            assert_eq!(run(&exe), "820\n123\n1600\n2400\n", "{profile:?}, {units} units");
        }
        let _ = fs::remove_dir_all(dir.0.join("app/target"));
    }
    // The archive has the functions, so the program does not compile copies of its own.
    let archives = fs::read_dir(dir.0.join("cache/libraries")).expect("read the libraries");
    let defined: Vec<String> = archives
        .map(|entry| entry.expect("read an entry").path())
        .filter(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("wide-"))
                && path.extension().is_some_and(|extension| extension == "code")
        })
        .map(|path| fs::read_to_string(path).expect("read what the archive defines"))
        .collect();
    assert!(!defined.is_empty());
    for list in &defined {
        for function in ["wide.grid", "wide.total", "wide.renamed", "wide.twice"] {
            assert!(list.contains(function), "{function}: {list}");
        }
    }
}

/// Libraries are checked in layers, and each layer knows more packages than the one before. What a layer can use is
/// worked out again for it, not kept from the layer below (issue #2057).
#[test]
fn library_layers_that_extend_one_std_type_each_see_their_own_packages() {
    let dir = TempDir::new("layered-impl");
    let manifest = |name: &str, dependency: &str| {
        let table = if dependency.is_empty() {
            String::new()
        } else {
            format!("\n[dependencies]\n{dependency} = {{ path = \"../{dependency}\" }}\n")
        };
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{table}")
    };
    let mut below = String::new();
    for (value, name) in ["one", "two", "three"].into_iter().enumerate() {
        dir.write(&format!("{name}/carrot.toml"), &manifest(name, &below));
        let (import, sum) = if below.is_empty() {
            (String::new(), "0".to_string())
        } else {
            (format!("use {below}\n\n"), format!("{below}.total()"))
        };
        dir.write(
            &format!("{name}/src/lib.ct"),
            &format!(
                "{import}interface In_{name} {{\n    fn from_{name}(&self): i32\n}}\n\nShared<T>: In_{name} {{\n    \
                 fn from_{name}(&self): i32 {{\n        {value} + 1\n    }}\n}}\n\nstruct Held_{name} {{\n    \
                 value: i32,\n}}\n\nfn total(): i32 {{\n    Shared.new(Held_{name} {{ value: 1 }}).from_{name}() + \
                 {sum}\n}}\n"
            ),
        );
        below = name.to_string();
    }
    dir.write("app/carrot.toml", &manifest("app", &below));
    // The program's own block is on the same type, in the round that follows the last library's without a reload.
    dir.write(
        "app/src/main.ct",
        "use three\n\ninterface InApp {\n    fn from_app(&self): i32\n}\n\nShared<T>: InApp {\n    fn from_app(&self): \
         i32 {\n        10\n    }\n}\n\nfn main() {\n    println(\"{three.total() + \
         Shared.new(true).from_app()}\")\n}\n",
    );
    let exe = dir.0.join(if cfg!(windows) { "main.exe" } else { "main" });
    for arguments in [["check", "app", "--tests"].as_slice(), ["build", "app"].as_slice()] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(arguments).current_dir(&dir.0);
        if arguments[0] == "build" {
            command.args(["--backend", "llvm"]).arg("-o").arg(&exe);
        }
        let out = command
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_STD_CACHE_DIR", dir.0.join("cache"))
            .output()
            .expect("run carrot");
        assert!(out.status.success(), "{arguments:?}: {}", text(&out.stderr));
    }
    assert_eq!(run(&exe), "16\n");
}

#[test]
fn parallel_library_and_program_builds_match_single_job() {
    let dir = TempDir::new("parallel-match");
    for (path, source) in OFFICIAL {
        dir.write(&format!("packages/{path}"), source);
    }
    dir.write(
        "main.ct",
        "use mark\nuse shout\nuse tally\n\nfn main() {\n    println(\"{mark.bang()} {shout.loud()} {tally.start()} {tally.add(5)}\")\n}\n",
    );
    let build = |name: &str, jobs: &str| -> (String, Vec<(String, Vec<u8>)>) {
        let cache = dir.0.join(format!("cache-{name}"));
        let exe = dir.0.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(["build", "-v", "-j", jobs, "main.ct", "-o"]).arg(&exe).current_dir(&dir.0);
        command
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_MAKE_BUNDLE")
            .env("CARROT_STD_CACHE_DIR", &cache)
            .env("CARROT_PACKAGES", dir.0.join("packages"));
        let out = command.output().expect("run carrot");
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert_eq!(run(&exe), "33 34 40 7\n");
        let ext = if cfg!(windows) { ".lib" } else { ".a" };
        let mut files: Vec<(String, Vec<u8>)> = fs::read_dir(cache.join("libraries"))
            .expect("read libraries cache")
            .map(|e| e.expect("entry"))
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.ends_with(".code") || n.ends_with(ext)
            })
            .map(|e| (e.file_name().to_string_lossy().to_string(), fs::read(e.path()).expect("read file")))
            .collect();
        files.sort();
        (log, files)
    };
    let (seq_log, seq_files) = build("seq", "1");
    let (par_log, par_files) = build("par", "4");
    assert!(!seq_files.is_empty(), "no library archives were written: {seq_log}");
    let seq_names: Vec<&str> = seq_files.iter().map(|(n, _)| n.as_str()).collect();
    let par_names: Vec<&str> = par_files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(par_names, seq_names, "archive/manifest filenames differ\nseq:\n{seq_log}\npar:\n{par_log}");
    for ((name, par_bytes), (_, seq_bytes)) in par_files.iter().zip(&seq_files) {
        assert_eq!(par_bytes, seq_bytes, "library cache file `{name}` differs between -j 4 and -j 1");
    }
}

/// Official packages no longer embed compiler-compiled C shims. A `native/*.c` file in an official package
/// directory (or an ordinary dependency named like one) must never be compiled by the installed driver.
#[test]
fn official_packages_do_not_embed_c_shims() {
    let dir = TempDir::new("official-native");
    let manifest = "[package]\nname = \"gpu\"\nversion = \"0.1.0\"\n";
    for root in ["official", "other"] {
        dir.write(&format!("{root}/gpu/carrot.toml"), manifest);
        dir.write(&format!("{root}/gpu/src/gpu.ct"), "fn answer(): i32 {\n    42\n}\n");
        dir.write(&format!("{root}/gpu/native/carrot_gpu.c"), "#error not part of this compiler\n");
    }
    let app = "[package]\nname = \"probe\"\nversion = \"0.1.0\"\n[lib]\nkind = \"static\"\n";
    dir.write("probe/src/lib.ct", "use gpu\n\nc fn probe(): i32 {\n    gpu.answer()\n}\n");
    let archive = dir.0.join(if cfg!(windows) { "probe.lib" } else { "probe.a" });
    for official in [true, false] {
        let dep = if official { "" } else { "[dependencies]\ngpu = { path = \"../other/gpu\" }\n" };
        dir.write("probe/carrot.toml", &format!("{app}{dep}"));
        let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
            .args(["build", "probe", "-o"])
            .arg(&archive)
            .current_dir(&dir.0)
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_PACKAGES", dir.0.join("official"))
            .output()
            .expect("build a static library");
        assert!(out.status.success(), "{}", text(&out.stderr));
        let bytes = fs::read(&archive).expect("a static archive");
        let includes = |name: &str| {
            let member = format!("carrot_{name}.{}", if cfg!(windows) { "obj" } else { "o" });
            bytes.windows(member.len()).any(|window| window == member.as_bytes())
        };
        assert!(!includes("gpu") && !includes("fonts") && !includes("radish") && !includes("window"));
    }
}

/// The test target can be a checkout or a source-test copy, neither matching the installed packages directory.
/// Its wrapper must preserve doc and unit test identity for official and ordinary package names alike.
#[test]
fn official_doc_tests_keep_the_tested_entry_identity() {
    let dir = TempDir::new("official-doc-entry");
    let fixtures = ["fonts", "gpu", "radish", "plain"];
    for name in fixtures {
        let manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
        let source = format!(
            "//! ```\n//! use {name}.probe\n//! let _ = probe()\n//! ```\n\n\
             fn probe(): i32 {{\n    42\n}}\n\n\
             test \"unit official package\" {{\n    assert_eq(probe(), 42)?\n}}\n"
        );
        let original = format!("checkout/packages/{name}");
        let copied = format!("source-test-copy/{name}");
        dir.write(&format!("{original}/carrot.toml"), &manifest);
        dir.write(&format!("{original}/src/{name}.ct"), &source);
        for path in ["carrot.toml".to_string(), format!("src/{name}.ct")] {
            let dest = dir.0.join(&copied).join(&path);
            fs::create_dir_all(dest.parent().expect("a parent")).expect("create copied package");
            fs::copy(dir.0.join(&original).join(&path), dest).expect("copy the test target");
        }
        for target in [&original, &copied] {
            for release in [false, true] {
                for doc_only in [false, true] {
                    let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
                    command.arg("test").arg(target).args(["-j", "1"]);
                    if release {
                        command.arg("--release");
                    }
                    if doc_only {
                        command.arg("--doc");
                    }
                    let out = command
                        .current_dir(&dir.0)
                        .env("CARROT_HOME", dir.0.join("home"))
                        .env_remove("CARROT_PACKAGES")
                        .env_remove("CARROT_MAKE_BUNDLE")
                        .env_remove("CARROT_NO_LIBRARY_CODE")
                        .env_remove("CARROT_NO_STD_CACHE")
                        .env_remove("CARROT_STD_CACHE_DIR")
                        .output()
                        .expect("run official package tests with installed-style package lookup");
                    let log = format!("{}\n{}", text(&out.stdout), text(&out.stderr));
                    assert!(out.status.success(), "{target}, release={release}, doc={doc_only}:\n{log}");
                    let expected = if doc_only { "1 passed" } else { "2 passed" };
                    assert!(log.contains(expected) && log.contains("0 failed"), "{log}");
                }
            }
        }
    }
}

#[test]
fn release_reports_archive_imports_and_runs_the_linked_program() {
    let dir = workspace("direct-imports");
    let exe = dir.0.join(if cfg!(windows) { "direct.exe" } else { "direct" });
    let output = exe.to_str().expect("a UTF-8 path");
    // Emitting IR tells the driver to bypass library archives. Use a normal linked build to test this path.
    let result = dir.carrot(&["build", "--release", "-v", "app", "-o", output], false);
    let log = text(&result.stderr);
    assert!(result.status.success(), "{log}");
    assert!(log.contains("phase library code `middle`:"), "{log}");
    let copies = log.lines().find_map(|line| line.trim().strip_prefix("library inliner copies: "));
    assert!(copies.and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > 0), "{log}");
    assert_eq!(run(&exe), "25 2\n");
}

#[test]
fn shared_codegen_timings_reports_archive_and_program_workers() {
    for workers in ["1", "6"] {
        let dir = workspace(&format!("worker-timings-{workers}"));
        let exe = dir.0.join(if cfg!(windows) { "timed.exe" } else { "timed" });
        let report = dir.0.join("timed.json");
        let out = dir.carrot(
            &[
                "build",
                "--release",
                "-v",
                "-j",
                workers,
                "app",
                "-o",
                exe.to_str().unwrap(),
                "--timings-out",
                report.to_str().unwrap(),
            ],
            false,
        );
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert_eq!(run(&exe), "25 2\n");
        let json = fs::read_to_string(report).expect("read timings");
        for field in [
            "\"codegen_batches\":[{\"index\":1,\"worker_spans\":[",
            "\"job\":\"middle\",\"job_kind\":\"archive\"",
            "\"job_kind\":\"program\"",
            "\"queue_ms\":",
            "\"worker_ms\":",
        ] {
            assert!(json.contains(field), "missing {field}:\n{json}");
        }
        if workers == "1" {
            assert!(json.contains("\"worker\":1,"), "{json}");
            assert!(!json.contains("\"worker\":2,"), "{json}");
        }
    }
}

/// Exercise a real package fingerprint as well as native archive members. An early executable
/// hit used to hide a change of archive mode, making an apparently green comparison meaningless.
#[test]
fn direct_and_legacy_archive_policies_rebuild_parity_instead_of_reusing_the_wrong_executable() {
    let t = TempDir::new("direct-parity");
    t.write("app/carrot.toml", "[package]\nname=\"app\"\nversion=\"0.1.0\"\n");
    t.write("app/src/main.ct", PROGRAM);
    let exe = t.0.join(if cfg!(windows) { "result.exe" } else { "result" });
    for profile in ["dev", "release"] {
        for (direct, fresh) in [(false, false), (true, false), (true, true), (false, false)] {
            let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
                .current_dir(&t.0)
                .env("CARROT_HOME", t.0.join("home"))
                .env("CARROT_TARGET_DIR", t.0.join("target"))
                .env_remove("CARROT_CODEGEN_UNITS")
                .env_remove("CARROT_WHOLE_MODULE")
                .env_remove("CARROT_NO_LIBRARY_CODE")
                .env_remove("CARROT_STD_CACHE_DIR")
                .env_remove("CARROT_NO_STD_CACHE")
                .env_remove("CARROT_EXPERIMENTAL_DIRECT_ARCHIVES")
                .env("CARROT_DIRECT_ARCHIVES", if direct { "1" } else { "0" })
                .args(["build", "--backend", "llvm", "-v", "--profile", profile, "--offline", "-j1", "app", "-o"])
                .arg(&exe)
                .output()
                .unwrap();
            let log = text(&out.stderr);
            assert!(out.status.success(), "{profile}, direct={direct}: {log}");
            assert_eq!(log.contains("the executable is up to date"), fresh, "{log}");
            if direct && !fresh {
                assert!(log.contains("direct archive `std`"), "{log}");
            }
            assert_eq!(run(&exe), "3 b\n25\ntrue\none\n42\ndrop one\ndrop two\n");
        }
    }
}

/// A changed library gets a new archive recipe. Its unchanged codegen members, unlike its
/// input-dependent member, can be reused by an independent compiler process.
#[test]
fn edited_dependency_reuses_verified_members_and_repairs_corruption() {
    let t = TempDir::new("backing-members");
    t.write("base/carrot.toml", "[package]\nname=\"base\"\nversion=\"0.1.0\"\n");
    t.write("app/carrot.toml", "[package]\nname=\"app\"\nversion=\"0.1.0\"\n[dependencies]\nbase={path=\"../base\"}\n");
    t.write("app/src/main.ct", "use base.k0\nfn main() { println(k0(17).to_string()) }\n");
    let binary = t.0.join(if cfg!(windows) { "out.exe" } else { "out" });
    let build = |delta: i32, home: &str| {
        let mut m = String::new();
        for i in 0..96 {
            m.push_str(&format!("fn k{i}(n: i32): i32 {{\n    let mut a = n + {}\n", if i == 0 { delta } else { 0 }));
            for k in 0..32 {
                m.push_str(&format!("    a = a ^ {}\n", (i + k) % 32));
            }
            m.push_str("    a\n}\n");
        }
        t.write("base/src/base.ct", &m);
        let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
            .current_dir(&t.0)
            .env("CARROT_HOME", t.0.join(home))
            .env("CARROT_TARGET_DIR", t.0.join(format!("{home}-target")))
            .env("CARROT_TRACE_ARCHIVE_OBJECTS", "1")
            .env_remove("CARROT_MAKE_BUNDLE")
            .env_remove("CARROT_STD_CACHE_DIR")
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env_remove("CARROT_DIRECT_ARCHIVES")
            .env_remove("CARROT_EXPERIMENTAL_DIRECT_ARCHIVES")
            .env_remove("CARROT_WHOLE_MODULE")
            .args(["build", "--offline", "--backend", "llvm", "-j1", "-v", "app", "-o"])
            .arg(&binary)
            .output()
            .unwrap();
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert!(log.contains("direct archive `base`"), "{log}");
        assert_eq!(run(&binary), format!("{}\n", 17 + delta));
        log.lines().filter_map(|line| line.strip_prefix("archive member hit ").map(str::to_string)).collect::<Vec<_>>()
    };
    assert!(build(0, "warm").is_empty());
    let reused = build(1, "warm");
    assert!(!reused.is_empty(), "private-body edit reused no archive member");
    let archives = t.0.join("warm/cache/std/libraries");
    let base_key = carrot_sha256::hex(b"base");
    let entries = archives.join("archive-members-v1").join(&base_key[..16]);
    let entry = entries.join(format!("{}.cobj", reused[0]));
    let valid = fs::read(&entry).unwrap();
    let mut broken = valid.clone();
    *broken.last_mut().unwrap() ^= 1;
    fs::write(&entry, broken).unwrap();
    assert!(!build(2, "warm").contains(&reused[0]), "damaged object reached archive assembly");
    assert_eq!(fs::read(&entry).unwrap(), valid, "valid bytes not republished");
    assert!(build(2, "fresh").is_empty());
    let fresh = fs::read_dir(t.0.join("fresh/cache/std/libraries"))
        .unwrap()
        .flatten()
        .map(|f| f.path())
        .find(|f| {
            f.file_name().unwrap().to_string_lossy().starts_with("base-")
                && matches!(f.extension().and_then(|e| e.to_str()), Some("a" | "lib"))
        })
        .unwrap();
    assert_eq!(
        fs::read(archives.join(fresh.file_name().unwrap())).unwrap(),
        fs::read(fresh).unwrap(),
        "warm and fresh archive bytes differ"
    );
}

/// Building the runtime for distribution is different from building the throwaway executable:
/// success with an alternate backend is not evidence that any package archives were emitted.
#[cfg(all(feature = "cranelift", target_os = "linux", target_arch = "x86_64"))]
#[test]
fn packaging_an_automatic_eligible_program_still_compiles_its_native_archives() {
    let dir = TempDir::new("bundle-backend");
    dir.write("packages/mark/carrot.toml", OFFICIAL[0].1);
    dir.write("packages/mark/src/mark.ct", OFFICIAL[1].1);
    dir.write("app/carrot.toml", "[package]\nname=\"app\"\nversion=\"0.1.0\"\n");
    dir.write("app/src/main.ct", "use mark\n\nfn main() {\n    println(\"ready\")\n}\n");
    let build = |bundle| {
        let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
            .current_dir(&dir.0)
            .args(["build", "--offline", "-j1", "-v", "app", "-o", "result"])
            .env("CARROT_PACKAGES", dir.0.join("packages"))
            .env("CARROT_TARGET_DIR", dir.0.join("target"))
            .env("CARROT_HOME", dir.0.join("home"))
            .env_remove("CARROT_STD_CACHE_DIR")
            .env_remove("CARROT_NO_LIBRARY_CODE")
            .env_remove("CARROT_NO_STD_CACHE")
            .env("CARROT_MAKE_BUNDLE", if bundle { "1" } else { "0" })
            .output()
            .expect("run compiler");
        let log = text(&out.stderr);
        assert!(out.status.success(), "{log}");
        assert_eq!(run(&dir.0.join("result")), "ready\n");
        log
    };
    let ordinary = build(false);
    assert!(ordinary.contains("codegen backend: Cranelift (automatic)"), "{ordinary}");
    assert!(dir.archives().is_empty(), "{ordinary}");
    let packaged = build(true);
    for name in ["std", "mark"] {
        assert!(packaged.contains(&format!("phase library code `{name}`:")), "{packaged}");
    }
    assert!(dir.archives().len() >= 2, "{packaged}");
}
