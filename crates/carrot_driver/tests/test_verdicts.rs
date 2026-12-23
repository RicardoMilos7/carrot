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

#[track_caller]
fn counts(text: &str, executed: u32, cached: u32) {
    let summary = text.lines().find(|line| line.contains("\"suite_finished\"")).expect(text);
    assert!(
        summary.contains(&format!("\"executed\":{executed},")) && summary.contains(&format!("\"cached\":{cached},")),
        "expected {executed} executed, {cached} cached; actual report: {text}"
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

/// The tests people write compare structs, text, and collections. A pass recorded by the run that checked the code is
/// found by the next one, which reads the same code back from the check cache.
#[test]
fn value_tests_replay_after_the_run_that_checked_them() {
    const VALUES: &str = r#"
struct Point: Debug, Eq, Clone { x: i32, y: i32 }
fn shift(p: &Point, by: i32): Point { Point { x: p.x + by, y: p.y } }
fn words(text: str): List<String> { text.split(" ").map(|w| w.to_string()).collect() }
test "struct" { assert_eq(shift(&Point { x: 1, y: 2 }, 3), Point { x: 4, y: 2 })? }
test "text" { assert_eq(words("a b").len(), 2)? }
test "format" { assert_eq(format("{:?}", shift(&Point { x: 1, y: 2 }, 0)).len(), 20)? }
"#;
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let project = Project(std::env::temp_dir().join(format!("carrot-vv-{}-{unique}", std::process::id())));
    let pkg = &project.0;
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(pkg.join("carrot.toml"), "[package]\nname = \"values\"\nedition = \"2027\"\n").unwrap();
    let src = pkg.join("src/main.ct");
    fs::write(&src, VALUES).unwrap();
    counts(&run(pkg, &[], &[], true), 3, 0);
    counts(&run(pkg, &[], &[], true), 0, 3);
    fs::write(&src, VALUES.replace("p.x + by", "by + p.x")).unwrap();
    counts(&run(pkg, &[], &[], true), 2, 1);
    counts(&run(pkg, &[], &[], true), 0, 3);
}

#[cfg(any(unix, windows))]
#[test]
fn real_daemon_uses_the_same_receipts_across_restart_standalone_and_revocation() {
    // Unix domain sockets have a short pathname limit. Do not rely on a system temp directory with
    // a long CI/build prefix. Each runner uses a private, independently named package and daemon.
    let tmp = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let project = Project(tmp.join(format!("cv-{}-{unique}", std::process::id())));
    let pkg = &project.0;
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(pkg.join("carrot.toml"), "[package]\nname = \"ledger_client\"\nedition = \"2027\"\n").unwrap();
    let src = pkg.join("src/main.ct");
    fs::write(&src, SOURCE).unwrap();
    let command = |root: &Path| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_carrot"));
        cmd.current_dir(root)
            .env("CARROT_HOME", root.join("home"))
            .env("CARROT_TARGET_DIR", root.join("out"))
            .env("CARROT_JOBS", "1")
            .env("CARROT_TRACE_DAEMON", "1")
            .env_remove("CARROT_NO_VERDICT_CACHE")
            .env_remove("CARROT_TEST_TRACE");
        cmd
    };
    let lifecycle = |verb: &str| command(pkg).args(["daemon", verb]).output().unwrap();
    // Reap the daemon before removing the endpoint and fixture, including on assertion failures.
    struct Finally<F: Fn()>(F);
    impl<F: Fn()> Drop for Finally<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }
    let _stop = Finally(|| {
        let _ = lifecycle("stop");
    });
    let service = |verb: &str| {
        let out = lifecycle(verb);
        assert!(out.status.success(), "{verb}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let run = |daemon: bool, exec, cached, ok, batches| {
        let out = command(pkg)
            .env("CARROT_DAEMON", if daemon { "1" } else { "0" })
            .args(["test", ".", "--changed", "--format", "json", "-j", "1"])
            .output()
            .unwrap();
        let summary = String::from_utf8_lossy(&out.stdout);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), ok, "{summary}\n{err}");
        counts(&summary, exec, cached);
        assert_eq!(err.matches("daemon: verified test verdict batch").count(), batches, "{summary}\n{err}");
        assert_eq!(summary.matches("\"event\":\"test_skipped\"").count(), cached as usize);
    };
    run(false, 3, 0, true, 0); // standalone pass is durable before the daemon exists
    service("start");
    run(true, 1, 2, true, 1);
    let mut markers = Vec::new();
    receipts(&pkg.join("out/carrot/verdicts/v1"), &mut markers);
    assert_eq!(markers.len(), 2);
    fs::remove_file(&markers[0]).unwrap();
    run(true, 2, 1, true, 1); // cached positive was revoked outside the resident process
    fs::write(&src, SOURCE.replace("x + 1", "x + 2")).unwrap();
    run(false, 2, 1, false, 0); // ordinary failing run also revokes the old pass
    fs::write(&src, SOURCE).unwrap();
    run(true, 2, 1, true, 1);
    service("stop");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while lifecycle("status").status.success() {
        assert!(std::time::Instant::now() < deadline, "daemon failed to stop");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    run(true, 1, 2, true, 0); // transport unavailable: no lost receipts, no fabricated passes
    service("start");
    run(true, 1, 2, true, 1); // new daemon reads only current, verified disk evidence
}

#[test]
fn stdio_daemon_replays_and_revokes_passes_written_by_real_runner_processes() {
    use carrot_lsp::json::Json;
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let tmp = std::env::temp_dir();
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let project = Project(tmp.join(format!("carrot-verdict-stdio-{}-{unique}", std::process::id())));
    let pkg = &project.0;
    let target = pkg.join("custom-out");
    let env = [("CARROT_TARGET_DIR", target.to_str().unwrap()), ("CARROT_DAEMON", "0")];
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(pkg.join("carrot.toml"), "[package]\nname = \"proofs\"\nedition = \"2027\"\n").unwrap();
    let src = pkg.join("src/main.ct");
    let good = "fn value(): i32 { 4 }\ntest \"value\" { assert(value() == 4)? }\n";
    fs::write(&src, good).unwrap();
    counts(&run(pkg, &[], &env, true), 1, 0);
    let mut markers = Vec::new();
    receipts(&target.join("carrot/verdicts/v1"), &mut markers);
    assert_eq!(markers.len(), 1);
    let shard = markers[0].parent().unwrap();
    let id = format!(
        "{}{}",
        shard.parent().unwrap().file_name().unwrap().to_str().unwrap(),
        shard.file_name().unwrap().to_str().unwrap()
    );
    let marker = fs::read_to_string(&markers[0]).unwrap();
    let digest = marker.split_whitespace().last().unwrap();
    for first in [true, false] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_carrot"))
            .args(["daemon", "serve", "--stdio"])
            .current_dir(pkg)
            .env("CARROT_HOME", pkg.join("home"))
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut send = |req: Json| {
            writeln!(input, "{}", req.to_text()).unwrap();
            input.flush().unwrap();
            let mut line = String::new();
            assert_ne!(output.read_line(&mut line).unwrap(), 0);
            Json::parse(&line).unwrap()
        };
        let hello = send(Json::obj().with("method", "hello").with("id", 0u32));
        let req = Json::obj()
            .with("id", 1u32)
            .with("method", "verdicts")
            .with("protocol", hello.get("protocol").clone())
            .with("compiler", hello.get("compiler").clone())
            .with("config", hello.at(&["result", "config"]).clone())
            .with("path", pkg.canonicalize().unwrap().to_str().unwrap())
            .with("entries", Json::Arr(vec![Json::Arr(vec![Json::Str(id.clone()), Json::Str(digest.into())])]));
        let mut assert_pass = |want| {
            let response = send(req.clone());
            assert_eq!(response.get("result"), &Json::Arr(vec![Json::Bool(want)]), "{response:?}");
        };
        assert_pass(true);
        if first {
            fs::write(&src, good.replace("{ 4 }", "{ 5 }")).unwrap();
            counts(&run(pkg, &["--changed"], &env, false), 1, 0);
            assert_pass(false); // immutable historical receipt is not enough after a real failure
            fs::write(&src, good).unwrap();
            counts(&run(pkg, &[], &env, true), 1, 0);
            assert_pass(true);
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn embedded_bytes_materialized_constants_and_isolation_environment_invalidate_only_eligible_passes() {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let project = Project(std::env::temp_dir().join(format!("carrot-verdict-input-{}-{t}", std::process::id())));
    let pkg = &project.0;
    fs::create_dir_all(pkg.join("src")).unwrap();
    fs::write(pkg.join("carrot.toml"), "[package]\nname=\"proof_inputs\"\nedition=\"2027\"\n").unwrap();
    let src = pkg.join("src/main.ct");
    let fixture = pkg.join("src/weight.bin");
    let text = concat!(
        "const OFFSET: i32 = 1\n",
        "fn byte(): i32 { let bytes: [u8] = embed(\"weight.bin\")\n bytes[0] as i32 }\n",
        "test \"input\" { assert(byte() + OFFSET > 0)? }\n",
        "test \"unrelated\" { assert(7 == 7)? }\n"
    );
    fs::write(&src, text).unwrap();
    fs::write(&fixture, [2]).unwrap();
    counts(&run(pkg, &[], &[], true), 2, 0);
    counts(&run(pkg, &[], &[], true), 0, 2);
    fs::write(&fixture, [3]).unwrap(); // no Carrot source or timestamp receipt changes are needed
    counts(&run(pkg, &["--changed"], &[], true), 1, 1);
    fs::write(&src, text.replace("OFFSET: i32 = 1", "OFFSET: i32 = 2")).unwrap();
    counts(&run(pkg, &["--changed"], &[], true), 1, 1);
    // PATH is part of the actual isolated child environment. Append a previously nonexistent tool
    // directory without removing any linker or host tools; do not mutate process-global settings.
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let changed = std::env::join_paths(std::env::split_paths(&paths).chain([pkg.join("no-tools-here")])).unwrap();
    let changed = changed.to_str().unwrap();
    counts(&run(pkg, &[], &[("PATH", changed)], true), 2, 0);
    counts(&run(pkg, &[], &[("PATH", changed)], true), 0, 2);
    // Backend verification must execute even when both cases just passed in the same profile.
    counts(&run(pkg, &["--backend", "llvm"], &[("PATH", changed)], true), 2, 0);
    counts(&run(pkg, &["--changed", "--backend", "llvm"], &[("PATH", changed)], true), 2, 0);
    counts(&run(pkg, &["--seed", "42"], &[("PATH", changed)], true), 2, 0);
    counts(&run(pkg, &["--release"], &[("PATH", changed)], true), 2, 0);
    counts(&run(pkg, &["--release"], &[("PATH", changed)], true), 0, 2);
}
