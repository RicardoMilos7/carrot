#![cfg(all(feature = "cranelift", target_os = "linux"))]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "carrot-dev-backend-tests-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn driver(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command
            .current_dir(&self.0)
            .env("CARROT_HOME", self.0.join("home"))
            .env("CARROT_JOBS", "1")
            .env_remove("CARROT_CRANELIFT_RUNTIME_EXPERIMENT");
        command
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn output(command: &mut Command) -> Output {
    command.output().unwrap()
}

const PROGRAM: &str = include_str!("dev_backend_cases/scalar_calls.ct");
const OWNED_STRING: &str = include_str!("dev_backend_cases/owned_string.ct");

// Explicit modes must provide their own execution marker, not succeed via automatic selection or fallback.
// Match line prefixes rather than timing values.
const LLVM: (&str, &str, &str) = ("LLVM", "--backend=llvm", "phase codegen:");
const AOT: (&str, &str, &str) = ("Cranelift AOT", "--backend=cranelift", "phase Cranelift codegen:");
const JIT: (&str, &str, &str) = ("Cranelift JIT", "--jit", "phase Cranelift JIT compile and run:");
const MODES: [(&str, &str, &str); 3] = [LLVM, AOT, JIT];

fn fixture(program: &str) -> Temp {
    let tmp = Temp::new();
    std::fs::write(tmp.0.join("main.ct"), program).unwrap();
    tmp
}

fn verbose_run(tmp: &Temp, flag: &str) -> Output {
    output(tmp.driver().args(["run", flag, "--offline", "-v", "main.ct"]))
}

fn assert_result(name: &str, mode: &str, result: &Output, code: i32, stdout: &[u8]) {
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(code), "{name} ({mode}): {stderr}");
    assert_eq!(
        result.stdout,
        stdout,
        "{name} ({mode}): unexpected stdout {:?}; stderr:\n{stderr}",
        String::from_utf8_lossy(&result.stdout)
    );
}

fn assert_backend(name: &str, mode: &str, result: &Output, expected_phase: Option<&str>) {
    let stderr = String::from_utf8_lossy(&result.stderr);
    for (_, _, phase) in MODES {
        let seen = stderr.lines().any(|line| line.starts_with(phase));
        assert_eq!(seen, Some(phase) == expected_phase, "{name} ({mode}): phase {phase:?}; stderr:\n{stderr}");
    }
    assert!(!stderr.contains("codegen backend: "), "{name} ({mode}): entered automatic dispatch:\n{stderr}");
}

fn supported(name: &str, program: &str, stdout: &[u8]) {
    let tmp = fixture(program);
    for (mode, flag, phase) in MODES {
        let result = verbose_run(&tmp, flag);
        assert_result(name, mode, &result, 0, stdout);
        assert_backend(name, mode, &result, Some(phase));
    }
}

// This is the explicit parity manifest. Each row generates its own named libtest case.
// Never auto-discover, ignore, or fall back on a fixture that a backend cannot execute.
macro_rules! parity_cases {
    ($($name:ident => ($program:expr, $stdout:expr);)+) => {
        $(
            #[test]
            fn $name() {
                supported(stringify!($name), $program, $stdout);
            }
        )+
    };
}

parity_cases! {
    parity_scalar_calls_and_while => (PROGRAM, b"same output\n");
    parity_loop_break_continue_and_if_value =>
        (include_str!("dev_backend_cases/control_flow.ct"), b"loop and branches\n");
    parity_float_and_integer_widths =>
        (include_str!("dev_backend_cases/numeric_widths.ct"), b"numeric widths\n");
    parity_scalar_borrows_and_short_circuit =>
        (include_str!("dev_backend_cases/scalar_borrows.ct"), b"scalar borrows\n");
    parity_local_copy_arrays =>
        (include_str!("dev_backend_cases/local_arrays.ct"), b"array parity\n");
    parity_local_array_value_copies =>
        (include_str!("dev_backend_cases/local_array_copies.ct"), b"array copy parity\n");
    parity_literal_utf8_stdout =>
        (include_str!("dev_backend_cases/literal_output.ct"), "first 🌱\nsecond line\n".as_bytes());
}

fn unsupported(name: &str, program: &str, llvm_stdout: &[u8], reason: &str) {
    let tmp = fixture(program);
    // Establish that this is a valid, runnable Carrot program, not a generic front-end failure.
    let llvm = verbose_run(&tmp, LLVM.1);
    assert_result(name, LLVM.0, &llvm, 0, llvm_stdout);
    assert_backend(name, LLVM.0, &llvm, Some(LLVM.2));
    for (mode, flag, _) in [AOT, JIT] {
        let rejected = verbose_run(&tmp, flag);
        assert_result(name, mode, &rejected, 1, b"");
        assert_backend(name, mode, &rejected, None);
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert!(
            stderr.lines().any(|line| line.starts_with("error: Cranelift: ") && line.contains(reason)),
            "{name} ({mode}): expected Cranelift rejection {reason:?}; stderr:\n{stderr}"
        );
    }
}

#[test]
fn unsupported_owned_string_does_not_run_or_fall_back() {
    unsupported("owned String", OWNED_STRING, b"before owned string\nabc\n", "unsupported experimental Cranelift type");
}

#[test]
fn unsupported_reachable_static_does_not_run_or_fall_back() {
    unsupported(
        "reachable static",
        include_str!("dev_backend_cases/reachable_static.ct"),
        b"before static read\nstatic value\n",
        "static storage is not supported",
    );
}

#[test]
fn explicit_jit_does_not_require_a_system_linker() {
    let tmp = fixture(PROGRAM);
    let jit =
        output(tmp.driver().env("CARROT_CC", tmp.0.join("missing-cc")).args(["run", "--jit", "--offline", "main.ct"]));
    assert_result("missing-cc", "Cranelift JIT", &jit, 0, b"same output\n");
    assert!(jit.stderr.is_empty(), "{}", String::from_utf8_lossy(&jit.stderr));
}

#[test]
fn dev_backend_rejects_release_and_preserves_output_on_unsupported_code() {
    let tmp = fixture(OWNED_STRING);
    let release = output(tmp.driver().args(["run", "--jit", "--release", "--offline", "main.ct"]));
    assert_result("release profile", "Cranelift JIT", &release, 2, b"");
    assert!(String::from_utf8_lossy(&release.stderr).contains("unoptimized dev profile"));

    std::fs::write(tmp.0.join("existing"), b"keep this").unwrap();
    let unsupported =
        output(tmp.driver().args(["build", "--backend", "cranelift", "--offline", "main.ct", "-o", "existing"]));
    assert_result("existing output", "Cranelift AOT", &unsupported, 1, b"");
    assert!(String::from_utf8_lossy(&unsupported.stderr).contains("unsupported experimental Cranelift type"));
    assert_eq!(std::fs::read(tmp.0.join("existing")).unwrap(), b"keep this");
}

#[cfg(target_arch = "x86_64")]
const AUTO_PROGRAM: &str = r#"
fn predicate(bits: u64): bool { (bits & 3) == 3 }
fn main() {
    if !predicate(7) { return }
    println("automatic AOT")
}
"#;

#[test]
#[cfg(target_arch = "x86_64")]
fn automatic_aot_matches_explicit_llvm_and_unsupported_falls_back() {
    let tmp = Temp::new();
    let source = tmp.0.join("main.ct");
    std::fs::write(&source, AUTO_PROGRAM).unwrap();
    let automatic = output(tmp.driver().args(["run", "--offline", "-v", "main.ct"]));
    assert!(automatic.status.success(), "{}", String::from_utf8_lossy(&automatic.stderr));
    assert!(String::from_utf8_lossy(&automatic.stderr).contains("Cranelift (automatic)"));
    let llvm = output(tmp.driver().args(["run", "--backend", "llvm", "--offline", "-v", "main.ct"]));
    assert!(llvm.status.success(), "{}", String::from_utf8_lossy(&llvm.stderr));
    assert!(!String::from_utf8_lossy(&llvm.stderr).contains("Cranelift"));
    assert_eq!(automatic.stdout, llvm.stdout);
    assert_eq!(automatic.stdout, b"automatic AOT\n");

    let built = output(tmp.driver().args(["build", "--offline", "-v", "main.ct", "-o", "standalone"]));
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    assert!(String::from_utf8_lossy(&built.stderr).contains("Cranelift (automatic)"));
    assert_eq!(output(&mut Command::new(tmp.0.join("standalone"))).stdout, automatic.stdout);

    // Checked integer additions and assertions are accepted deliberately in explicit mode, but their different
    // failure diagnostics mean that the default must use LLVM. A typed aggregate takes the same fallback.
    std::fs::write(&source, PROGRAM).unwrap();
    let fallback = output(tmp.driver().args(["run", "--offline", "-v", "main.ct"]));
    assert!(fallback.status.success(), "{}", String::from_utf8_lossy(&fallback.stderr));
    assert!(String::from_utf8_lossy(&fallback.stderr).contains("LLVM (Cranelift not selected"));
    assert_eq!(fallback.stdout, b"same output\n");
    std::fs::write(&source, "fn main() { let x = \"abc\".to_string(); println(\"{}\", x) }\n").unwrap();
    let fallback = output(tmp.driver().args(["run", "--offline", "-v", "main.ct"]));
    assert!(fallback.status.success(), "{}", String::from_utf8_lossy(&fallback.stderr));
    assert!(String::from_utf8_lossy(&fallback.stderr).contains("LLVM (Cranelift not selected"));
    assert_eq!(fallback.stdout, b"abc\n");
}

#[test]
#[cfg(target_arch = "x86_64")]
fn automatic_file_cache_is_reused_and_isolated_from_explicit_llvm() {
    let tmp = Temp::new();
    std::fs::write(tmp.0.join("main.ct"), AUTO_PROGRAM).unwrap();
    let first = output(tmp.driver().args(["run", "--offline", "main.ct"]));
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    let missing_cc = tmp.0.join("missing-cc");
    let cached = output(tmp.driver().env("CARROT_CC", &missing_cc).args(["run", "--offline", "main.ct"]));
    assert!(cached.status.success(), "{}", String::from_utf8_lossy(&cached.stderr));
    assert_eq!(cached.stdout, first.stdout);
    let llvm =
        output(tmp.driver().env("CARROT_CC", &missing_cc).args(["run", "--backend=llvm", "--offline", "main.ct"]));
    assert!(!llvm.status.success(), "explicit LLVM cannot take the automatic artifact");
    assert!(llvm.stdout.is_empty());
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_aot_flushes_and_uses_native_panic_header() {
    let tmp = Temp::new();
    let source = tmp.0.join("main.ct");
    let native = |backend: &str| {
        let mut command = tmp.driver();
        if backend == "cranelift" {
            command.env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1");
        }
        output(command.args(["run", "--backend", backend, "--offline", "main.ct"]))
    };
    std::fs::write(
        &source,
        r#"
fn main() {
    print("first ")
    println("♠")
    println("")
    eprint("err")
    eprintln("")
    print("flush on return")
}
"#,
    )
    .unwrap();
    let llvm = native("llvm");
    let canonical = native("cranelift");
    assert!(llvm.status.success(), "{}", String::from_utf8_lossy(&llvm.stderr));
    assert!(canonical.status.success(), "{}", String::from_utf8_lossy(&canonical.stderr));
    assert_eq!(canonical.stdout, "first ♠\n\nflush on return".as_bytes());
    assert_eq!(canonical.stdout, llvm.stdout);
    assert_eq!(canonical.stderr, b"err\n");
    assert_eq!(canonical.stderr, llvm.stderr);

    std::fs::write(
        &source,
        r#"
fn main() {
    print("flush on panic")
    panic("explicit native panic")
}
"#,
    )
    .unwrap();
    let llvm = native("llvm");
    let canonical = native("cranelift");
    assert_eq!(llvm.status.code(), Some(134));
    assert_eq!(canonical.status.code(), llvm.status.code());
    assert_eq!(canonical.stdout, b"flush on panic");
    assert_eq!(canonical.stdout, llvm.stdout);
    // Compare canonical message and snippet; this probe does not promise native unwinding/frame parity.
    let llvm = String::from_utf8_lossy(&llvm.stderr);
    let canonical = String::from_utf8_lossy(&canonical.stderr);
    let llvm = llvm.split("stack backtrace:").next().unwrap();
    let canonical = canonical.split("stack backtrace:").next().unwrap();
    assert!(canonical.contains("panic: explicit native panic"), "{canonical}");
    assert_eq!(canonical, llvm);
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_aot_declines_unmatched_dynamic_panic_without_writing_output() {
    let tmp = Temp::new();
    let source = tmp.0.join("main.ct");
    std::fs::write(
        &source,
        "fn divide(n: i32, d: i32): i32 { n / d }\nfn main() { if divide(6, 2) == 3 { println(\"valid\") } }\n",
    )
    .unwrap();
    let llvm = verbose_run(&tmp, "--backend=llvm");
    assert_result("checked division", "LLVM", &llvm, 0, b"valid\n");
    let expected = tmp.0.join("unchanged");
    std::fs::write(&expected, b"do not replace").unwrap();
    let status = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "build",
        "--backend",
        "cranelift",
        "--offline",
        "main.ct",
        "-o",
        "unchanged",
    ]));
    assert_eq!(status.status.code(), Some(1));
    let diagnostics = String::from_utf8_lossy(&status.stderr);
    assert!(diagnostics.contains("dynamic checked arithmetic or assertions"), "{diagnostics}");
    assert_eq!(std::fs::read(expected).unwrap(), b"do not replace");
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_dynamic_array_place_matches_llvm() {
    let tmp = Temp::new();
    std::fs::write(tmp.0.join("main.ct"), include_str!("dev_backend_cases/dynamic_arrays.ct")).unwrap();
    let llvm = output(tmp.driver().args(["run", "--backend", "llvm", "--offline", "main.ct"]));
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "main.ct",
    ]));
    assert!(llvm.status.success(), "{}", String::from_utf8_lossy(&llvm.stderr));
    assert!(canonical.status.success(), "{}", String::from_utf8_lossy(&canonical.stderr));
    assert_eq!(canonical.stdout, b"dynamic array parity\n");
    assert_eq!(canonical.stdout, llvm.stdout);
    assert_eq!(canonical.stderr, llvm.stderr);
    let unsupported = output(tmp.driver().args(["run", "--backend", "cranelift", "--offline", "main.ct"]));
    assert!(!unsupported.status.success());
    assert!(unsupported.stdout.is_empty());
    assert!(String::from_utf8_lossy(&unsupported.stderr).contains("canonical bounds runtime"));
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_array_bounds_preserves_full_width_panic_details() {
    let tmp = Temp::new();
    let native = |backend| {
        let mut command = tmp.driver();
        if backend == "cranelift" {
            command.env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1");
        }
        output(command.args(["run", "--backend", backend, "--offline", "main.ct"]))
    };
    for (index_expr, index_text) in [("3", "3"), ("negative as usize", "18446744073709551615")] {
        std::fs::write(
            tmp.0.join("main.ct"),
            format!(
                r#"
fn main() {{
    let data: [u64; 3] = [7, 8, 9]
    let negative: i64 = -1
    let index: usize = {index_expr}
    print("flush before bounds panic")
    let item = data[index]
    if item == 9 {{ println("unexpected in-range result") }}
}}
"#
            ),
        )
        .unwrap();
        let llvm = native("llvm");
        let canonical = native("cranelift");
        assert_eq!(llvm.status.code(), Some(134));
        assert_eq!(canonical.status.code(), llvm.status.code(), "{}", String::from_utf8_lossy(&canonical.stderr));
        assert_eq!(canonical.stdout, b"flush before bounds panic");
        assert_eq!(canonical.stdout, llvm.stdout);
        let llvm = String::from_utf8_lossy(&llvm.stderr);
        let canonical = String::from_utf8_lossy(&canonical.stderr);
        let llvm = llvm.split("stack backtrace:").next().unwrap();
        let canonical = canonical.split("stack backtrace:").next().unwrap();
        assert!(
            canonical.contains(&format!("index out of bounds: the index is {index_text} but the length is 3")),
            "{canonical}"
        );
        assert_eq!(canonical, llvm);
    }
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_immutable_literal_str_views_match_llvm() {
    let name = "immutable literal str views";
    let tmp = fixture(include_str!("dev_backend_cases/local_str_views.ct"));
    let expected = "inner ♠\0leaf\n♠\0leaf".as_bytes();
    let llvm = output(tmp.driver().args(["run", "--backend", "llvm", "--offline", "main.ct"]));
    assert_result(name, LLVM.0, &llvm, 0, expected);
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "main.ct",
    ]));
    assert_result(name, "canonical Cranelift AOT", &canonical, 0, expected);
    assert_eq!(canonical.stderr, "♠\0leaf\n".as_bytes());
    assert_eq!(canonical.stderr, llvm.stderr);
    for (mode, flag, _) in [AOT, JIT] {
        let rejected = verbose_run(&tmp, flag);
        assert_result(name, mode, &rejected, 1, b"");
        assert_backend(name, mode, &rejected, None);
        let diagnostics = String::from_utf8_lossy(&rejected.stderr);
        assert!(diagnostics.contains("unsupported experimental Cranelift type `str`"), "{diagnostics}");
    }
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_immutable_literal_str_views_do_not_accept_mutable_storage() {
    let source = r#"
fn main() {
    println("before the mutable view")
    let mut text: str = "initial"
    text = "changed"
    println(text)
}
"#;
    let tmp = fixture(source);
    let llvm = verbose_run(&tmp, LLVM.1);
    assert_result("mutable str view", LLVM.0, &llvm, 0, b"before the mutable view\nchanged\n");
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "main.ct",
    ]));
    assert_result("mutable str view", "canonical Cranelift AOT", &canonical, 1, b"");
    let diagnostics = String::from_utf8_lossy(&canonical.stderr);
    assert!(diagnostics.contains("unsupported experimental Cranelift type `str`"), "{diagnostics}");
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_small_result_layout_matches_llvm() {
    let source = include_str!("dev_backend_cases/local_small_result.ct");
    let tmp = fixture(source);
    let name = "small standard Result";
    let expected = b"construct ok\nzero\nnegative\n";
    let llvm = verbose_run(&tmp, LLVM.1);
    assert_result(name, LLVM.0, &llvm, 0, expected);
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "-v",
        "main.ct",
    ]));
    assert_result(name, "canonical Cranelift AOT", &canonical, 0, expected);
    assert!(String::from_utf8_lossy(&canonical.stderr).contains("private canonical-runtime AOT probe"));
    for (mode, flag, _) in [AOT, JIT] {
        let rejected = verbose_run(&tmp, flag);
        assert_result(name, mode, &rejected, 1, b"");
        assert_backend(name, mode, &rejected, None);
    }
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_small_result_rejects_other_payloads_and_borrows() {
    for source in [
        "fn main() { let value: Result<()> = Result.Ok(()); println(\"ordinary\") }",
        "fn inspect(value: &Result<(), i32>) { println(\"ordinary\") }\nfn main() { let value: Result<(), i32> = Result.Err(8); inspect(&value) }",
    ] {
        let tmp = fixture(source);
        let name = "unsupported Result layout or convention";
        let llvm = verbose_run(&tmp, LLVM.1);
        assert_result(name, LLVM.0, &llvm, 0, b"ordinary\n");
        let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
            "run",
            "--backend",
            "cranelift",
            "--offline",
            "main.ct",
        ]));
        assert_result(name, "canonical Cranelift AOT", &canonical, 1, b"");
    }
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_small_option_layout_matches_llvm() {
    let source = include_str!("dev_backend_cases/local_small_option.ct");
    let tmp = fixture(source);
    let name = "small standard Option";
    let expected = b"none\nzero\nnegative\n";
    let llvm = verbose_run(&tmp, LLVM.1);
    assert_result(name, LLVM.0, &llvm, 0, expected);
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "-v",
        "main.ct",
    ]));
    assert_result(name, "canonical Cranelift AOT", &canonical, 0, expected);
    assert!(String::from_utf8_lossy(&canonical.stderr).contains("private canonical-runtime AOT probe"));
    for (mode, flag, _) in [AOT, JIT] {
        let rejected = verbose_run(&tmp, flag);
        assert_result(name, mode, &rejected, 1, b"");
        assert_backend(name, mode, &rejected, None);
    }
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_small_sum_owned_arguments_match_llvm() {
    let source = include_str!("dev_backend_cases/small_sum_arguments.ct");
    let tmp = fixture(source);
    let name = "owned small sum arguments";
    let expected = b"owned sum arguments\n";
    let llvm = verbose_run(&tmp, LLVM.1);
    assert_result(name, LLVM.0, &llvm, 0, expected);
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "-v",
        "main.ct",
    ]));
    assert_result(name, "canonical Cranelift AOT", &canonical, 0, expected);
    assert!(String::from_utf8_lossy(&canonical.stderr).contains("private canonical-runtime AOT probe"));
}

#[test]
#[cfg(all(target_arch = "x86_64", target_env = "gnu"))]
fn canonical_runtime_small_result_propagation_matches_llvm() {
    let source = include_str!("dev_backend_cases/small_result_propagation.ct");
    let tmp = fixture(source);
    let name = "small Result propagation";
    let expected = b"ok accepted\nreturned\n";
    let llvm = verbose_run(&tmp, LLVM.1);
    assert_result(name, LLVM.0, &llvm, 0, expected);
    let canonical = output(tmp.driver().env("CARROT_CRANELIFT_RUNTIME_EXPERIMENT", "1").args([
        "run",
        "--backend",
        "cranelift",
        "--offline",
        "-v",
        "main.ct",
    ]));
    assert_result(name, "canonical Cranelift AOT", &canonical, 0, expected);
    assert!(String::from_utf8_lossy(&canonical.stderr).contains("private canonical-runtime AOT probe"));
}

#[test]
#[cfg(target_arch = "x86_64")]
fn package_binaries_use_the_checked_graph_in_aot_and_jit() {
    let tmp = Temp::new();
    std::fs::create_dir_all(tmp.0.join("src")).unwrap();
    std::fs::write(tmp.0.join("carrot.toml"), "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\n").unwrap();
    std::fs::write(tmp.0.join("src/main.ct"), AUTO_PROGRAM).unwrap();
    for (mode, flags, marker) in [
        ("auto", vec![], "Cranelift (automatic)"),
        ("explicit", vec!["--backend=cranelift"], "phase Cranelift codegen:"),
        ("jit", vec!["--jit"], "phase Cranelift JIT compile and run:"),
    ] {
        let run = output(tmp.driver().args(["run", "--offline", "-v"]).args(flags).arg("."));
        assert_result("package", mode, &run, 0, b"automatic AOT\n");
        if mode == "auto" {
            assert!(String::from_utf8_lossy(&run.stderr).contains(marker));
        } else {
            assert_backend("package", mode, &run, Some(marker));
        }
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn automatic_package_cache_is_fresh_only_for_its_backend_and_sources() {
    let tmp = Temp::new();
    std::fs::create_dir_all(tmp.0.join("src")).unwrap();
    std::fs::write(tmp.0.join("carrot.toml"), "[package]\nname = \"cached\"\nversion = \"0.1.0\"\n").unwrap();
    let src = tmp.0.join("src/main.ct");
    std::fs::write(&src, AUTO_PROGRAM).unwrap();
    let run = |llvm: bool| {
        let mut cmd = tmp.driver();
        cmd.args(["run", "--offline", "-v"]);
        if llvm {
            cmd.arg("--backend=llvm");
        }
        output(cmd.arg("."))
    };
    for (llvm, phase) in [
        (false, "Cranelift (automatic)"),
        (false, "phase cache:"),
        (true, "phase codegen:"),
        (true, "phase cache:"),
        (false, "Cranelift (automatic)"),
    ] {
        let result = run(llvm);
        assert_result("package cache", phase, &result, 0, b"automatic AOT\n");
        assert!(String::from_utf8_lossy(&result.stderr).contains(phase), "{}", String::from_utf8_lossy(&result.stderr));
    }
    std::fs::write(&src, AUTO_PROGRAM.replace("automatic AOT", "edited package")).unwrap();
    let result = run(false);
    assert_result("package cache", "changed source", &result, 0, b"edited package\n");
    assert!(String::from_utf8_lossy(&result.stderr).contains("Cranelift (automatic)"));
}

#[test]
#[cfg(target_arch = "x86_64")]
fn workspace_members_and_examples_use_the_real_selected_package_in_all_modes() {
    let tmp = Temp::new();
    let write = |path: &str, body: &str| {
        let path = tmp.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    };
    write("carrot.toml", "[workspace]\nmembers = [\"app\", \"util\"]\n");
    write("app/carrot.toml", "[package]\nname=\"app\"\nversion=\"0.1.0\"\n[dependencies]\nutil={path=\"../util\"}\n");
    write("util/carrot.toml", "[package]\nname=\"util\"\nversion=\"0.1.0\"\n");
    write("util/src/lib.ct", "fn yes(): bool { true }\n");
    write("app/src/main.ct", "use util.yes\nfn main() { if !yes() { return }; println(\"member\") }\n");
    write("app/src/lib.ct", "fn phrase(): bool { true }\n");
    write("app/examples/hello.ct", "use app.phrase\nfn main() { if !phrase() { return }; println(\"example\") }\n");
    for (flag, phase) in
        [("--backend=llvm", LLVM.2), ("--backend=cranelift", AOT.2), ("--jit", JIT.2), ("", "Cranelift (automatic)")]
    {
        for (is_example, stdout) in [(false, b"member\n".as_slice()), (true, b"example\n".as_slice())] {
            let mut cmd = tmp.driver();
            cmd.args(["run", "--offline", "-v", "-p", "app"]);
            if !flag.is_empty() {
                cmd.arg(flag);
            }
            if is_example {
                cmd.args(["--example", "hello"]);
            }
            let result = output(cmd.arg("."));
            assert_result("workspace", flag, &result, 0, stdout);
            assert!(
                String::from_utf8_lossy(&result.stderr).contains(phase),
                "missing {phase}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
    let built = output(tmp.driver().args(["build", "--workspace", "--backend=cranelift", "--offline", "-v", "."]));
    assert_result("workspace build", "AOT", &built, 0, b"");
    assert_eq!(output(&mut Command::new(tmp.0.join("target/carrot/debug/bin/app"))).stdout, b"member\n");
}

#[test]
#[cfg(target_arch = "x86_64")]
fn documentation_tests_use_the_checked_runtime_subset_and_real_runner() {
    let t = Temp::new();
    let path = t.0.join("examples.ct");
    std::fs::write(&path, "/// ```\n/// println(\"from actual doc test\")\n/// ```\nfn example() {}\n").unwrap();
    for selection in [None, Some("llvm"), Some("cranelift")] {
        let mut cmd = t.driver();
        cmd.args(["test", "--doc", "-v", "-j1", "examples.ct"]);
        if let Some(b) = selection {
            cmd.args(["--backend", b]);
        }
        let out = cmd.output().unwrap();
        let messages = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(
            out.status.success() && messages.contains("1 passed") && messages.contains("from actual doc test"),
            "{messages}"
        );
        assert_eq!(messages.contains("codegen backend: Cranelift"), selection != Some("llvm"), "{messages}");
    }
    std::fs::write(path, "/// ```\n/// let owned = String.from(\"unsupported owned value\")\n/// println(owned.as_str())\n/// ```\nfn example() {}\n").unwrap();
    let auto = t.driver().args(["test", "--doc", "-v", "-j1", "examples.ct"]).output().unwrap();
    assert!(auto.status.success(), "{}", String::from_utf8_lossy(&auto.stderr));
    assert!(String::from_utf8_lossy(&auto.stdout).contains("unsupported owned value"));
    let strict = t.driver().args(["test", "--doc", "--backend", "cranelift", "-j1", "examples.ct"]).output().unwrap();
    assert!(!strict.status.success());
    assert!(String::from_utf8_lossy(&strict.stderr).contains("outside Cranelift's native O0"));
}

#[path = "dev_backend_cases/native_doc.rs"]
mod native_doc;

#[test]
#[cfg(target_arch = "x86_64")]
fn relocation_free_aot_leaf_cache_reuses_unedited_function_and_repairs_corruption() {
    let tmp = Temp::new();
    let source = tmp.0.join("leaves.ct");
    let write = |v: i64| {
        std::fs::write(&source, format!(
            "fn left(n: i64): i64 {{ n ^ {v} }}\nfn right(n: i64): i64 {{ n | 512 }}\n\nfn main() {{\n    assert(left(5) == {})\n    assert(right(5) == 517)\n    println(\"leaves\")\n}}\n",
            5 ^ v,
        )).unwrap();
    };
    let run = |arg: &str| {
        let out = tmp
            .driver()
            .env("CARROT_CRANELIFT_LEAF_CACHE", "1")
            .env("CARROT_TRACE_CRANELIFT_CACHE", "1")
            .args(["run", "--offline", arg, "-j1", "leaves.ct"])
            .output()
            .unwrap();
        assert_result("leaves", arg, &out, 0, b"leaves\n");
        let log = String::from_utf8_lossy(&out.stderr);
        log.lines().find_map(|s| s.strip_prefix("Cranelift AOT cached leaves: ")).map(|pair| {
            let (hits, total) = pair.split_once('/').unwrap();
            (hits.parse::<usize>().unwrap(), total.parse::<usize>().unwrap())
        })
    };
    write(19);
    assert_eq!(run("--backend=cranelift"), Some((0, 4)));
    assert_eq!(run("--backend=cranelift"), Some((2, 4)));
    write(31);
    assert_eq!(run("--backend=cranelift"), Some((1, 4)));
    assert_eq!(run("--backend=cranelift"), Some((2, 4)));
    assert_eq!(run("--backend=llvm"), None);
    assert_eq!(run("--jit"), None);

    let cache = tmp.0.join("target/carrot/debug/objects/cranelift");
    let mut damaged = 0;
    for file in std::fs::read_dir(cache).unwrap() {
        let f = file.unwrap().path();
        if f.extension().is_some_and(|ext| ext == "cgu") {
            let mut bytes = std::fs::read(&f).unwrap();
            *bytes.last_mut().unwrap() ^= 0x5a;
            std::fs::write(f, bytes).unwrap();
            damaged += 1;
        }
    }
    assert!((2..=256).contains(&damaged));
    assert_eq!(run("--backend=cranelift"), Some((0, 4)));
    assert_eq!(run("--backend=cranelift"), Some((2, 4)));
}

#[test]
#[cfg(target_arch = "x86_64")]
fn ordinary_mixed_tests_use_real_leaves_and_preserve_structured_failure() {
    let source = r#"fn mix(n: i64): i64 { n ^ 73 }

test "mixed scalar and owned runtime" {
    let word = String.from("owned")
    assert(word.len() == 5)?
    assert(mix(9) == 64)?
}
"#;
    let temp = fixture(source);
    let test = |backend: Option<&str>| {
        let mut cmd = temp.driver();
        cmd.args(["test", "--lib", "--offline", "-j1", "-v", "main.ct"]);
        if let Some(b) = backend {
            cmd.args(["--backend", b]);
        }
        cmd.env("CARROT_NO_VERDICT_CACHE", "1");
        cmd.output().unwrap()
    };
    for backend in [None, Some("cranelift"), Some("llvm")] {
        let out = test(backend);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        assert_eq!(text.contains("1 test leaves; LLVM test harness"), backend != Some("llvm"), "{text}");
    }

    // Same typed failure under both modes, rather than a crash or a false pass through a stub.
    std::fs::write(temp.0.join("main.ct"), source.replace("== 64", "== 65")).unwrap();
    for b in ["cranelift", "llvm"] {
        let out = test(Some(b));
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.status.code(), Some(1), "{text}");
        assert!(text.contains("1 failed") && text.contains("mix(9) == 65"), "{text}");
    }
    std::fs::write(temp.0.join("main.ct"), "test \"no leaves\" { assert(true)? }\n").unwrap();
    let out = test(Some("cranelift"));
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("no supported reachable"));
    assert!(test(None).status.success());
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn ordinary_linker_free_jit_preserves_case_abi_outputs_isolation_and_panic() {
    let source = r#"fn mix(n: i64): i64 { n ^ 73 }

#[pass_env("CARROT_JIT_ALLOWED")]
test "first isolated case" {
    assert(env.get("CARROT_JIT_ALLOWED").unwrap().as_str() == "opt-in")?
    assert_snapshot(List<i32>.new(), @"[]")
    assert(mix(9) == 64)?
    assert(env.get("CARROT_JIT_MUST_NOT_LEAK").is_none())?
    assert(env.args().len() == 2)?
    assert(env.args()[0].as_str().ends_with("/main"))?
    assert(fs.read_dir(".").unwrap().is_empty())?
    assert(!fs.exists("fresh-case-token"))?
    fs.create_dir("fresh-case-token").unwrap()
    println("jit stdout: hello")
    eprintln("jit stderr: hello")
}

test "second isolated case" {
    assert(env.get("CARROT_JIT_ALLOWED").is_none())?
    assert(!fs.exists("fresh-case-token"))?
    println("second stdout")
}

#[should_panic("expected jit panic")]
test "expected panic" { panic("expected jit panic") }
#[should_fail]
test "expected failure" { assert(false)? }
"#;
    let t = fixture(source);
    let run = |arg: &str| {
        let mut cmd = t.driver();
        cmd.env("CARROT_NO_VERDICT_CACHE", "1")
            .env("CARROT_JIT_MUST_NOT_LEAK", "1")
            .env("CARROT_JIT_ALLOWED", "opt-in")
            .args(["test", "--lib", "--offline", "-v", "-j1", arg, "main.ct"]);
        if arg == "--jit" {
            cmd.env("CARROT_CC", t.0.join("no-such-linker"));
        }
        let out = cmd.output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    for arg in ["--backend=llvm", "--jit"] {
        let (code, text) = run(arg);
        assert_eq!(code, Some(0), "{arg}: {text}");
        for wanted in ["4 passed", "jit stdout: hello", "jit stderr: hello", "second stdout"] {
            assert!(text.contains(wanted), "{arg}: missing {wanted}: {text}");
        }
        assert_eq!(text.contains("JIT; dynamic dispatcher"), arg == "--jit", "{text}");
    }
    // AOT already excludes compilation from case deadlines; explicit JIT must do the same.
    // Conversely, cancelling native code *after* materialization must still honor its timeout.
    std::fs::write(t.0.join("main.ct"), "#[timeout(50)]\ntest \"quick\" { println(\"fast result\") }\n#[timeout(50)]\ntest \"loop\" { while true { thread.yield_now() } }\n").unwrap();
    for arg in ["--backend=llvm", "--jit"] {
        let (code, text) = run(arg);
        assert_eq!(code, Some(1), "{arg}: {text}");
        for want in ["PASS quick", "fast result", "FAIL loop", "timed out after 50 ms", "1 passed, 1 failed"] {
            assert!(text.contains(want), "{arg}: missing {want}: {text}");
        }
    }
    std::fs::write(t.0.join("main.ct"), r#"test "no scalar helpers" { println("table only") }"#).unwrap();
    let (code, text) = run("--jit");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("0 test leaves") && text.contains("table only") && text.contains("1 passed"), "{text}");
    std::fs::write(t.0.join("main.ct"), r#"test "honest failure" { assert(false)? }"#).unwrap();
    let (code, text) = run("--jit");
    assert_eq!(code, Some(1), "{text}");
    assert!(text.contains("1 failed") && text.contains("assert(false)"), "{text}");

    std::fs::write(t.0.join("main.ct"), "/// ```\n/// println(\"dynamic doc\")\n/// ```\nfn documented() {}\n")
        .unwrap();
    let doc = t
        .driver()
        .env("CARROT_CC", t.0.join("no-such-linker"))
        .args(["test", "--doc", "--jit", "-v", "-j1", "main.ct"])
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&doc.stdout), String::from_utf8_lossy(&doc.stderr));
    assert!(doc.status.success() && text.contains("dynamic doc") && text.contains("1 passed"), "{text}");
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn mixed_program_jit_passes_native_argv_cwd_env_streams_and_exit_without_a_linker() {
    let source = r#"fn token(n: i64): i64 { n ^ 42 }
fn main() {
    let a = env.args()
    assert(a.len() == 3)
    assert(a[1].as_str() == "two words")
    assert(a[2].as_str() == "café")
    assert(env.get("CARROT_MIXED_JIT_VALUE").unwrap().as_str() == "from-parent")
    assert(fs.exists("from-current-dir"))
    assert(token(8) == 34)
    print("flushed on exit")
    eprintln("err from native app")
    process.exit(17)
}
"#;
    let t = fixture(source);
    std::fs::write(t.0.join("from-current-dir"), b"").unwrap();
    for mode in ["--backend=llvm", "--jit"] {
        let mut cmd = t.driver();
        cmd.env("CARROT_MIXED_JIT_VALUE", "from-parent").args([
            "run",
            mode,
            "--offline",
            "main.ct",
            "--",
            "two words",
            "café",
        ]);
        if mode == "--jit" {
            cmd.env("CARROT_CC", t.0.join("missing-linker"));
        }
        let out = cmd.output().unwrap();
        assert_result("native process behavior", mode, &out, 17, b"flushed on exit");
        assert_eq!(out.stderr, b"err from native app\n");
    }
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn mixed_jit_executes_real_task_switch_os_thread_and_shared_static() {
    // Do not settle for linking the context switcher: run a yielding task and a native thread.
    // Both closures call a real Cranelift leaf through the canonical task/atomic runtime.
    let t = fixture(
        r#"use std.atomic.AtomicU64
priv static COUNT: AtomicU64 = AtomicU64.new(10)
fn token(x: i64): i64 { x ^ 73 }
test "native scheduling crosses Cranelift and canonical task runtime" {
    let t = task.spawn(|| {
        task.yield()
        let _ = COUNT.fetch_add(1)
        token(9)
    })
    let h = thread.spawn(|| {
        let _ = COUNT.fetch_add(2)
        token(8)
    })
    assert_eq(t.join(), 64)?
    assert_eq(h.join(), 65)?
    assert_eq(COUNT.load(), 13)?
    println("native task/thread/static parity")
}
"#,
    );
    for mode in ["--backend=llvm", "--jit"] {
        let mut cmd = t.driver();
        cmd.env("CARROT_NO_VERDICT_CACHE", "1").args(["test", mode, "--offline", "--lib", "-v", "-j1", "main.ct"]);
        if mode == "--jit" {
            cmd.env("CARROT_CC", t.0.join("no-linker"));
        }
        let out = cmd.output().unwrap();
        let messages = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(
            out.status.success()
                && messages.contains("native task/thread/static parity")
                && messages.contains("1 passed"),
            "{mode}: {messages}"
        );
        assert_eq!(
            messages.contains("1 test leaves; LLVM test harness; JIT; dynamic dispatcher"),
            mode == "--jit",
            "{mode}: {messages}"
        );
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn selected_dispatch_omits_other_cranelift_leaves_and_preserves_jit_identity() {
    let source = r#"priv fn omitted(n: i64): i64 { n ^ 99 }
priv fn selected(n: i64): i64 { n ^ 73 }

test "excluded" { assert(omitted(9) == 106)? }
test "selected" { assert(selected(9) == 64)? }
"#;
    let t = fixture(source);
    let run = |arg: &str, full: bool| {
        let mut cmd = t.driver();
        cmd.env("CARROT_NO_VERDICT_CACHE", "1").env_remove("CARROT_FULL_TEST_DISPATCH").args([
            "test",
            "--lib",
            "--offline",
            "-v",
            "-j1",
            arg,
            "main.ct",
            "--exact",
            "--filter",
            "selected",
        ]);
        if full {
            cmd.env("CARROT_FULL_TEST_DISPATCH", "1");
        }
        if arg == "--jit" {
            cmd.env("CARROT_CC", t.0.join("no-such-linker"));
        }
        let out = cmd.output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    for arg in ["--backend=cranelift", "--jit"] {
        for (full, leaves) in [(true, 2), (false, 1)] {
            let (code, text) = run(arg, full);
            assert_eq!(code, Some(0), "{arg}: {text}");
            assert!(text.contains("1 passed, 0 failed") && text.contains("1 filtered out"), "{text}");
            assert!(text.contains(&format!("{leaves} test leaves; LLVM test harness")), "{text}");
        }
    }
    std::fs::write(t.0.join("main.ct"), source.replace("== 64", "== 65")).unwrap();
    for arg in ["--backend=cranelift", "--jit"] {
        let (code, text) = run(arg, false);
        assert_eq!(code, Some(1), "{arg}: {text}");
        assert!(text.contains("selected(9) == 65") && text.contains("0 passed, 1 failed"), "{text}");
    }
}
