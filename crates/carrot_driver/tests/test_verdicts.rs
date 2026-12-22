//! Exercise the real compiled package and child test runner, not just serialization of fingerprints.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SOURCE: &str = r#"
fn bump(x: i32): i32 { x + 1 }
fn twice(x: i32): i32 { bump(bump(x)) }
fn show() { println("effect") }
test "uses helper" { assert(twice(2) == 4)? }
test "constant" { assert(7 == 7)? }
test "has effect" { show() }
"#;

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(package: &Path, args: &[&str], env: &[(&str, &str)], ok: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_carrot"))
        .current_dir(package)
        .env("CARROT_HOME", package.join("home"))
        .env_remove("CARROT_NO_VERDICT_CACHE")
        .env_remove("CARROT_TEST_TRACE")
        .envs(env.iter().copied())
        .args(["test", ".", "--format", "json", "-j", "1"])
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.success(), ok, "{text}\n{}", String::from_utf8_lossy(&output.stderr));
    text.into()
}

fn counts(text: &str, executed: u32, cached: u32) {
    let summary = text.lines().find(|line| line.contains("\"suite_finished\"")).expect(text);
    assert!(
        summary.contains(&format!("\"executed\":{executed},")) && summary.contains(&format!("\"cached\":{cached},")),
        "{text}"
    );
}

fn receipts(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            receipts(&path, out);
        } else if path.file_name().unwrap() == "current" {
            out.push(path);
        }
    }
}

#[test]
fn actual_pass_replay_changed_selection_failure_revocation_and_corruption() {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let project = Project(std::env::temp_dir().join(format!("carrot-vd-{}-{unique}", std::process::id())));
    let pkg = &project.0;
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(pkg.join("carrot.toml"), "[package]\nname = \"verdicts\"\nedition = \"2027\"\n").unwrap();
    let src = pkg.join("src/main.ct");
    fs::write(&src, SOURCE).unwrap();
    counts(&run(pkg, &[], &[], true), 3, 0);
    counts(&run(pkg, &[], &[], true), 1, 2);
    // Budget probes must run even when a normal passing receipt exists.
    let measured = run(pkg, &["--metrics"], &[], true);
    counts(&measured, 3, 0);
    assert!(measured.contains("heap_allocs"), "{measured}");
    let unchanged = run(pkg, &["--changed"], &[], true);
    counts(&unchanged, 1, 2);
    assert_eq!(unchanged.matches("\"event\":\"test_skipped\"").count(), 2);
    assert!(!unchanged.lines().any(|l| l.contains("\"test_passed\"") && l.contains("unchanged")));
    counts(&run(pkg, &["--exact", "--filter", "constant"], &[], true), 1, 0);
    counts(&run(pkg, &[], &[("CARROT_NO_VERDICT_CACHE", "1")], true), 3, 0);
    fs::write(&src, SOURCE.replace("x + 1", "x + 2")).unwrap();
    let fails = run(pkg, &["--changed"], &[], false);
    counts(&fails, 2, 1);
    assert!(fails.contains("\"test_failed\"") && fails.contains("uses helper"));
    counts(&run(pkg, &["--failed"], &[], false), 1, 0);
    // Reverting now still runs the previously failing test; its former pass was revoked.
    fs::write(&src, SOURCE).unwrap();
    counts(&run(pkg, &[], &[], true), 2, 1);
    let mut records = Vec::new();
    receipts(&pkg.join("target/carrot/verdicts/v1"), &mut records);
    assert_eq!(records.len(), 2);
    let content = fs::read_to_string(&records[0]).unwrap();
    let digest = content.split_whitespace().last().unwrap();
    fs::write(records[0].parent().unwrap().join(digest), b"corrupt").unwrap();
    counts(&run(pkg, &[], &[], true), 2, 1);
}
