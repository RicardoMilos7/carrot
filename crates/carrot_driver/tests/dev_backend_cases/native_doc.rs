//! Shared by native Linux, Apple and MSVC workflow lanes. This tests real doc discovery,
//! child-process dispatch, captured bytes and native link/execute, not merely object format.
use std::{fs, path::PathBuf, process::Command};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn explicit_native_doc_backend_uses_real_runner_and_keeps_default_host_policy() {
    let dir = Fixture(std::env::temp_dir().join(format!("carrot-doc-aot-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let source = dir.0.join("lib.ct");
    fs::write(&source, "/// ```\n/// println(\"native café\")\n/// ```\nfn sample() {}\n").unwrap();
    let run = |selection: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
        cmd.current_dir(&dir.0)
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_TARGET_DIR", dir.0.join("target"))
            .env_remove("CARROT_CRANELIFT_RUNTIME_EXPERIMENT")
            .args(["test", "--doc", "-v", "-j1", "--offline"]);
        if let Some(name) = selection {
            cmd.args(["--backend", name]);
        }
        cmd.arg(&source).output().unwrap()
    };
    for choice in [Some("llvm"), Some("cranelift"), None] {
        let out = run(choice);
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && text.contains("1 passed") && text.contains("native café"), "{text}");
        let clif =
            choice == Some("cranelift") || (choice.is_none() && cfg!(all(target_os = "linux", target_arch = "x86_64")));
        assert_eq!(text.contains("codegen backend: Cranelift"), clif, "{choice:?}: {text}");
    }

    fs::write(
        &source,
        "/// ```\n/// let s = String.from(\"owned\")\n/// println(s.as_str())\n/// ```\nfn sample() {}\n",
    )
    .unwrap();
    let strict = run(Some("cranelift"));
    assert!(!strict.status.success());
    assert!(String::from_utf8_lossy(&strict.stderr).contains("outside Cranelift's native O0"));
    assert!(run(None).status.success());
}

/// Shared native Linux, Apple Silicon and Windows ABI exercise. The string and error case stay
/// in the canonical harness; the externally referenced word function is real machine code.
#[test]
fn mixed_native_test_abi_matches_the_checked_llvm_dispatcher() {
    let dir = Fixture(std::env::temp_dir().join(format!("carrot-test-mixed-aot-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    let source = dir.0.join("lib.ct");
    fs::write(
        &source,
        r#"fn word(n:i64):i64 { n ^ 73 }
test "ABI" {
    let s = String.from("héllo")
    assert(s.len() == 6)?
    assert(word(-1) == -74)?
    println("mixed ABI passed")
}
#[should_fail]
test "negative" { assert(word(9) != 64)? }
"#,
    )
    .unwrap();
    for backend in ["llvm", "cranelift"] {
        let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
            .current_dir(&dir.0)
            .env("CARROT_HOME", dir.0.join("home"))
            .env("CARROT_NO_VERDICT_CACHE", "1")
            .args(["test", "--lib", "--offline", "--backend", backend, "-j1", "-v"])
            .arg(&source)
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(
            out.status.success() && text.contains("2 passed") && text.contains("mixed ABI passed"),
            "{backend}: {text}"
        );
        assert_eq!(text.contains("1 test leaves"), backend == "cranelift", "{text}");
    }
}
