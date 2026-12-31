//! #2327: excluding test-only helper roots must not reinterpret production assertions.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carrot"))
        .current_dir(root)
        .env("CARROT_HOME", root.join("home"))
        .args(args)
        .output()
        .expect("run carrot")
}

fn assert_success(out: &Output) {
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

#[test]
fn production_artifacts_exclude_private_test_helpers_but_check_real_callers() {
    let root = Temp(std::env::temp_dir().join(format!("carrot-2327-library-{}", std::process::id())));
    std::fs::create_dir_all(root.0.join("src")).unwrap();
    let manifest = root.0.join("carrot.toml");
    std::fs::write(&manifest, "[package]\nname = \"helper_test\"\nversion = \"0.1.0\"\n[lib]\nkind = \"static\"\n")
        .unwrap();
    let source = root.0.join("src/lib.ct");
    let valid = r#"priv fn assertion_helper(): Result<()> {
    assert(true)?
    Result.Ok(())
}
priv fn forwarded_helper(): Result<()> { assertion_helper() }
priv fn native_helper(): Result<()> {
    fs.write("proof.txt", "ok".as_bytes())?
    Result.Ok(())
}
fn answer(): i32 { 42 }
c fn exported_answer(): i32 { answer() }
test "native and assertion helpers" {
    forwarded_helper()?
    native_helper()?
}
"#;
    std::fs::write(&source, valid).unwrap();
    assert_success(&run(&root.0, &["check", "--lib", "--offline"]));
    assert_success(&run(&root.0, &["test", "--lib", "--offline", "-j1"]));
    for target in [
        "wasm32-browser",
        "x86_64-pc-windows-msvc",
        "aarch64-apple-darwin",
        "aarch64-linux-android",
        "aarch64-apple-ios",
    ] {
        // A declared C export is valid on native targets; browser uses only the source-library check.
        if target == "wasm32-browser" {
            std::fs::write(&source, valid.replace("c fn exported_answer(): i32 { answer() }\n", "")).unwrap();
        } else {
            std::fs::write(&source, valid).unwrap();
        }
        assert_success(&run(&root.0, &["check", "--lib", "--no-tests", "--target", target, "--offline"]));
    }
    std::fs::write(&source, valid).unwrap();
    let native = if cfg!(windows) { "helper_test.lib" } else { "helper_test.a" };
    assert_success(&run(&root.0, &["build", "--lib", "--offline", "-o", native]));
    assert!(root.0.join(native).is_file());

    // A real production caller still demands the very same private helper.
    std::fs::write(&source, format!("{valid}\nfn used_by_production(): Result<()> {{ forwarded_helper() }}\n"))
        .unwrap();
    let failure = run(&root.0, &["check", "--lib", "--no-tests", "--offline"]);
    assert!(!failure.status.success() && String::from_utf8_lossy(&failure.stderr).contains("E0003"));
    // An unrelated unused private production declaration remains eagerly checked.
    std::fs::write(
        &source,
        format!("{valid}\npriv fn bad_unrelated(): Result<()> {{ assert(true)?\n Result.Ok(()) }}\n"),
    )
    .unwrap();
    let failure = run(&root.0, &["check", "--lib", "--no-tests", "--offline"]);
    assert!(!failure.status.success() && String::from_utf8_lossy(&failure.stderr).contains("E0003"));
    // Generic production references can be symbolic placeholder calls: their
    // source-level references must also preserve the ordinary helper check.
    std::fs::write(
        &source,
        format!("{valid}\nfn public_generic<T>(x: T): Result<()> {{ let _ = x\n forwarded_helper() }}\n"),
    )
    .unwrap();
    let failure = run(&root.0, &["check", "--lib", "--no-tests", "--offline"]);
    assert!(!failure.status.success() && String::from_utf8_lossy(&failure.stderr).contains("E0003")); // A test's local callable of the same name is not a reference to an otherwise unused
    // private module function: the latter cannot silently avoid its production diagnostics.
    std::fs::write(&source,
        "priv fn shadowed(): Result<()> { assert(true)?\n Result.Ok(()) }\nfn answer(): i32 { 42 }\ntest \"local shadows\" { let shadowed = || 7\n assert_eq(shadowed(), 7)? }\n").unwrap();
    let failure = run(&root.0, &["check", "--lib", "--no-tests", "--offline"]);
    assert!(!failure.status.success() && String::from_utf8_lossy(&failure.stderr).contains("E0003"));
    // Also cover a private *generic* helper reached from a public generic declaration, whose
    // symbolic call uses a sentinel instead of the callee's identity in TIR.
    std::fs::write(&source, format!("{valid}\nfn public_generic_with_helper<T>(x: T): Result<()> {{ helper_generic(x) }}\npriv fn helper_generic<T>(x: T): Result<()> {{ let _ = x\n assert(true)?\n Result.Ok(()) }}\ntest \"generic helper\" {{ helper_generic(1)? }}\n")).unwrap();
    let failure = run(&root.0, &["check", "--lib", "--no-tests", "--offline"]);
    assert!(!failure.status.success() && String::from_utf8_lossy(&failure.stderr).contains("E0003"));

    // A production-only browser source-library artifact is valid; deliberately compiling its
    // native filesystem tests still reports the target capability error. The source library
    // has no native C ABI export or native archive kind.
    std::fs::write(&source, valid.replace("c fn exported_answer(): i32 { answer() }\n", "")).unwrap();
    std::fs::write(&manifest, "[package]\nname = \"helper_test\"\nversion = \"0.1.0\"\n").unwrap();
    assert_success(&run(
        &root.0,
        &["build", "--lib", "--target", "wasm32-browser", "--offline", "-o", "helper_test.ctlib"],
    ));
    assert!(root.0.join("helper_test.ctlib").is_file());
    let failure = run(&root.0, &["check", "--lib", "--target", "wasm32-browser", "--offline"]);
    assert!(!failure.status.success() && String::from_utf8_lossy(&failure.stderr).contains("E0315"));
}
