//! An editor's resident process and a fresh compiler process must agree on when an evaluation
//! is reusable. Every invocation below shares the same project text and checkpoint path.
use carrot_query::{Db, Options};
use carrot_tir::ExprKind;
use carrot_tir::target::{self, Target};
use std::path::PathBuf;
use std::process::Command;

const CHILD: &str = "CARROT_TEST_CTFE_PROCESS_CACHE";
const TEST_NAME: &str = "persistent_results_respect_compiler_identity_target_and_options";

#[test]
fn persistent_results_respect_compiler_identity_target_and_options() {
    if let Some(cache) = std::env::var_os(CHILD) {
        let target = std::env::var("CARROT_TEST_CTFE_TARGET").unwrap();
        let checked = std::env::var("CARROT_TEST_CTFE_OVERFLOW").unwrap() == "1";
        let should_hit = std::env::var("CARROT_TEST_CTFE_HIT").unwrap() == "1";
        target::set(Some(Target::parse(&target).unwrap()));
        let mut db = Db::from_files(
            &[("main.ct", "fn width(): i32 {\n let mut sum = 0\n for _i in 0..100 { sum = sum + usize.size() as i32 }\n sum\n}\nconst TOTAL: i32 = width()\nfn main() {}\n")],
            Options { keep_in: Some(cache.into()), overflow_checks: checked, ..Options::default() },
        )
        .unwrap();
        let a = db.analyze().unwrap();
        assert!(!a.diagnostics.has_errors(), "{}", a.diagnostics.render(db.sources()));
        let p = a.program.unwrap();
        let c = p.consts.iter().find(|c| c.name.ends_with("TOTAL")).unwrap();
        let expected = if target == "wasm32-browser" { 400 } else { 800 };
        assert!(matches!(c.value.kind, ExprKind::Int(n) if n == expected), "{:?}", c.value);
        assert_eq!(db.stats().const_hits > 0, should_hit, "{:?}", db.stats());
        return;
    }
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-context-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cache: PathBuf = dir.join("app.ctincr");
    let run = |compiler, triple, overflow, hit| {
        let result = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(CHILD, &cache)
            .env("CARROT_STD_CACHE_BUILD_ID", compiler)
            .env("CARROT_TEST_CTFE_TARGET", triple)
            .env("CARROT_TEST_CTFE_OVERFLOW", overflow)
            .env("CARROT_TEST_CTFE_HIT", hit)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{compiler}/{triple}/overflow={overflow}/hit={hit}: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    };
    let native = "x86_64-unknown-linux-gnu";
    run("ctfe-test-A", native, "1", "0");
    run("ctfe-test-A", native, "1", "1");
    run("ctfe-test-B", native, "1", "0");
    run("ctfe-test-B", native, "1", "1");
    run("ctfe-test-B", "wasm32-browser", "1", "0");
    run("ctfe-test-B", "wasm32-browser", "1", "1");
    run("ctfe-test-B", "wasm32-browser", "0", "0");
    run("ctfe-test-B", "wasm32-browser", "0", "1");
    std::fs::remove_dir_all(dir).unwrap();
}
