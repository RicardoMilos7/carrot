//! Real process tests of the resident analysis endpoint, including edited source and version mismatch.
use carrot_lsp::json::Json;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        // The clock alone repeats: macOS counts microseconds, and the tests start together.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let count = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let path = base.join(format!("carrot-daemon-{}-{nonce}-{count}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        // macOS /tmp and Windows short-name temporary directories may be aliases. A normal
        // (non-verbatim) path to the *actual* source must reach the service so a fallback cannot
        // make the integration tests pass; the service preserves the displayed diagnostic path.
        let path = path.canonicalize().unwrap();
        #[cfg(windows)]
        let path = PathBuf::from(carrot_query::package::source_path_text(&path));
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn cmd(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
    command.env("CARROT_HOME", home).env("CARROT_JOBS", "1");
    command
}
fn send(input: &mut impl Write, output: &mut impl BufRead, req: Json) -> Json {
    writeln!(input, "{}", req.to_text()).unwrap();
    input.flush().unwrap();
    let mut line = String::new();
    assert_ne!(output.read_line(&mut line).unwrap(), 0);
    Json::parse(&line).unwrap()
}
#[test]
fn stdio_reuses_database_refreshes_source_and_rejects_mismatched_client() {
    let temp = Temp::new();
    let src = temp.0.join("main.ct");
    std::fs::write(&src, "fn answer(): i32 { 1 }\nfn main() { println(\"{answer()}\") }\n").unwrap();
    let mut child =
        cmd(&temp.0).args(["daemon", "serve", "--stdio"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let hello = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 0u32));
    let compiler = hello.get("compiler").as_str().unwrap();
    let request = |id, compiler: &str| {
        Json::obj()
            .with("method", "analyze")
            .with("id", id)
            .with("protocol", 1u32)
            .with("compiler", compiler)
            .with("path", src.to_str().unwrap())
    };
    let bad = send(&mut input, &mut output, request(1u32, "older compiler"));
    assert_eq!(bad.get("error").as_str(), Some("incompatible compiler or protocol"));
    let first = send(&mut input, &mut output, request(2u32, compiler));
    assert_eq!(first.at(&["result", "ok"]).as_bool(), Some(true), "{first:?}");
    assert_eq!(first.at(&["result", "revision"]).as_u32(), Some(1));
    let warm = send(&mut input, &mut output, request(3u32, compiler));
    assert_eq!(warm.at(&["result", "revision"]).as_u32(), Some(2));
    assert_eq!(warm.at(&["result", "reused_workspace"]).as_bool(), Some(true));
    assert_eq!(warm.at(&["result", "files_parsed"]).as_u32(), Some(0));
    std::fs::write(&src, "fn answer(): i32 { \"bad\" }\nfn main() { println(\"{answer()}\") }\n").unwrap();
    let edited = send(&mut input, &mut output, request(4u32, compiler));
    assert_eq!(edited.at(&["result", "ok"]).as_bool(), Some(false), "{edited:?}");
    assert!(edited.at(&["result", "diagnostics"]).as_str().unwrap().contains("E0003"));
    std::fs::write(&src, "fn answer(): i32 { 2 }\nfn main() { println(\"{answer()}\") }\n").unwrap();
    let repaired = send(&mut input, &mut output, request(5u32, compiler));
    assert_eq!(repaired.at(&["result", "ok"]).as_bool(), Some(true), "{repaired:?}");
    let invalid = send(&mut input, &mut output, request(7u32, compiler).with("retain_bodies", 40001u32));
    assert!(invalid.get("error").as_str().unwrap().contains("retain_bodies"));
    let cancelled = send(&mut input, &mut output, request(8u32, compiler).with("timeout_ms", 0u32));
    assert_eq!(cancelled.get("error").as_str(), Some("analysis deadline exceeded"));
    let bounded = send(
        &mut input,
        &mut output,
        request(9u32, compiler).with("timeout_ms", 120000u32).with("retain_bodies", 0u32),
    );
    assert_eq!(bounded.at(&["result", "ok"]).as_bool(), Some(true), "{bounded:?}");
    let recovered = send(&mut input, &mut output, request(10u32, compiler));
    assert_eq!(recovered.at(&["result", "ok"]).as_bool(), Some(true), "{recovered:?}");
    let done = send(
        &mut input,
        &mut output,
        Json::obj().with("method", "stop").with("id", 5u32).with("protocol", 1u32).with("compiler", compiler),
    );
    assert_eq!(done.at(&["result", "ok"]).as_bool(), Some(true));
    assert!(child.wait().unwrap().success());
    assert!(
        std::fs::read_dir(temp.0.join("cache/daemon")).unwrap().any(|entry| entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "ctincr"))
    );
    let mut restarted =
        cmd(&temp.0).args(["daemon", "serve", "--stdio"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = restarted.stdin.take().unwrap();
    let mut output = BufReader::new(restarted.stdout.take().unwrap());
    let warm_restart = send(&mut input, &mut output, request(6u32, compiler));
    assert_eq!(warm_restart.at(&["result", "ok"]).as_bool(), Some(true), "{warm_restart:?}");
    assert!(warm_restart.at(&["result", "bodies_reused"]).as_u32().unwrap_or(0) > 0);
    drop(input);
    assert!(restarted.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn owner_private_socket_lifecycle() {
    use std::os::unix::fs::PermissionsExt;
    let temp = Temp::new();
    let src = temp.0.join("main.ct");
    std::fs::write(&src, "fn main() {}\n").unwrap();
    assert!(cmd(&temp.0).args(["daemon", "start"]).status().unwrap().success());
    let permissions = std::fs::metadata(temp.0.join("daemon")).unwrap().permissions().mode();
    assert_eq!(permissions & 0o077, 0);
    assert!(cmd(&temp.0).args(["daemon", "status"]).status().unwrap().success());
    let check = cmd(&temp.0).args(["daemon", "check"]).arg(&src).output().unwrap();
    let cli =
        cmd(&temp.0).env("CARROT_DAEMON", "1").env("CARROT_TRACE_DAEMON", "1").arg("check").arg(&src).output().unwrap();
    let stop = cmd(&temp.0).args(["daemon", "stop"]).status().unwrap();
    assert!(cli.status.success());
    assert!(String::from_utf8_lossy(&cli.stderr).contains("daemon: analyzed resident workspace"));
    assert!(stop.success());
    assert!(check.status.success(), "{}", String::from_utf8_lossy(&check.stderr));
    assert_eq!(Json::parse(std::str::from_utf8(&check.stdout).unwrap()).unwrap().get("ok").as_bool(), Some(true));
}

#[test]
fn ordinary_check_falls_back_when_daemon_unavailable() {
    let temp = Temp::new();
    let src = temp.0.join("main.ct");
    std::fs::write(&src, "fn main() { let n: i32 = \"bad\" }\n").unwrap();
    let plain = cmd(&temp.0).env_remove("CARROT_DAEMON").arg("check").arg(&src).output().unwrap();
    let fallback =
        cmd(&temp.0).env("CARROT_DAEMON", "1").env("CARROT_TRACE_DAEMON", "1").arg("check").arg(&src).output().unwrap();
    assert!(!plain.status.success());
    assert_eq!(fallback.status.code(), plain.status.code());
    assert_eq!(fallback.stdout, plain.stdout);
    assert_eq!(fallback.stderr, plain.stderr);
}

#[cfg(windows)]
#[test]
fn named_pipe_cli_lifecycle_concurrent_checks_edit_and_restart() {
    let temp = Temp::new();
    let src = temp.0.join("main.ct");
    std::fs::write(&src, "fn answer(): i32 { 4 }\nfn main() { println(\"{answer()}\") }\n").unwrap();
    // Always reap the daemon if an assertion fails, not just on the successful path.
    struct Finally<'a>(&'a Path);
    impl Drop for Finally<'_> {
        fn drop(&mut self) {
            let _ = cmd(self.0).args(["daemon", "stop"]).output();
        }
    }
    let _stop = Finally(&temp.0);
    let daemon = |arg| cmd(&temp.0).args(["daemon", arg]).output().unwrap();
    let assert_ok =
        |out: std::process::Output| assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!daemon("status").status.success(), "must not create a service on status");
    assert_ok(daemon("start"));
    assert_ok(daemon("start"));
    assert_ok(daemon("status"));
    let checks: Vec<_> = (0..3)
        .map(|_| {
            cmd(&temp.0)
                .args(["daemon", "check"])
                .arg(&src)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let mut warm = 0;
    for child in checks {
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let result = Json::parse(std::str::from_utf8(&out.stdout).unwrap()).unwrap();
        assert_eq!(result.get("ok").as_bool(), Some(true));
        warm += usize::from(result.get("reused_workspace").as_bool() == Some(true));
    }
    assert_eq!(warm, 2, "three clients share one serialized resident workspace");
    let ordinary =
        cmd(&temp.0).env("CARROT_DAEMON", "1").env("CARROT_TRACE_DAEMON", "1").arg("check").arg(&src).output().unwrap();
    assert!(ordinary.status.success(), "{}", String::from_utf8_lossy(&ordinary.stderr));
    assert!(
        String::from_utf8_lossy(&ordinary.stderr).contains("daemon: analyzed resident workspace"),
        "an ordinary Windows path should use the pipe, not silently fallback"
    );
    std::fs::write(&src, "fn answer(): i32 { \"bad\" }\nfn main() { println(\"{answer()}\") }\n").unwrap();
    let edited = cmd(&temp.0).args(["daemon", "check"]).arg(&src).output().unwrap();
    assert!(!edited.status.success());
    assert_eq!(Json::parse(std::str::from_utf8(&edited.stdout).unwrap()).unwrap().get("ok").as_bool(), Some(false));
    assert_ok(daemon("stop"));
    // The last pipe handle disappears after stop. Do not race that cleanup with a restart.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while daemon("status").status.success() {
        assert!(std::time::Instant::now() < end, "daemon left a live endpoint");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_ok(daemon("start"));
    assert_ok(daemon("status"));
}

/// Ordinary package checks must still run dependency resolution, select the same entry (including
/// tests), honor the requested profile, and print exactly the standalone diagnostics. In
/// particular, an invalid test must not make an otherwise valid executable fail its plain check.
#[cfg(any(unix, windows))]
#[test]
fn ordinary_package_checks_preserve_cli_semantics() {
    let temp = Temp::new();
    let pkg = temp.0.join("app");
    let source = pkg.join("src/main.ct");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(pkg.join("carrot.toml"), "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2027\"\n")
        .unwrap();
    std::fs::write(&source, "fn main() {}\ntest \"in tests only\" { let n: i32 = \"oops\" }\n").unwrap();
    // A package with nothing to pin gets no lockfile, but one that is there is kept current (PKG6).
    let lock = pkg.join("carrot.lock");
    std::fs::write(&lock, "version = 1\n\n[[package]]\nname = \"sample\"\nversion = \"0.0.1\"\ndependencies = []\n")
        .unwrap();
    struct Stop<'a>(&'a Path);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            let _ = cmd(self.0).args(["daemon", "stop"]).output();
        }
    }
    let _stop = Stop(&temp.0);
    let daemon = cmd(&temp.0).args(["daemon", "start"]).output().unwrap();
    assert!(daemon.status.success(), "{}", String::from_utf8_lossy(&daemon.stderr));
    let check = |args: &[&str], want_success, should_forward| {
        let run = |enabled| {
            let mut c = cmd(&temp.0);
            c.current_dir(&pkg)
                .arg("check")
                .arg(".")
                .args(args)
                .env_remove("CARROT_DAEMON")
                .env_remove("CARROT_TRACE_DAEMON");
            if enabled {
                c.env("CARROT_DAEMON", "1").env("CARROT_TRACE_DAEMON", "1");
            }
            c.output().unwrap()
        };
        let resident = run(true);
        let plain = run(false);
        let traced = String::from_utf8(resident.stderr).unwrap();
        let marker = "daemon: analyzed resident workspace";
        let lines: Vec<_> = traced.lines().filter(|s| s.starts_with(marker)).collect();
        assert_eq!(!lines.is_empty(), should_forward, "{args:?}: {traced}");
        let stderr: String = traced.split_inclusive('\n').filter(|s| !s.starts_with(marker)).collect();
        assert_eq!(resident.status.success(), want_success, "{args:?}: {stderr}");
        assert_eq!(resident.status.code(), plain.status.code());
        assert_eq!(resident.stdout, plain.stdout);
        assert_eq!(stderr.as_bytes(), plain.stderr, "{args:?}");
    };
    check(&["--offline"], true, true);
    let updated = std::fs::read_to_string(&lock).unwrap();
    assert!(updated.contains("version = \"0.1.0\""), "a resident check updates the lockfile: {updated}");
    check(&["--tests", "--locked", "--release", "--offline"], false, true);
    check(&["--tests", "--error-limit", "1"], false, false);
    std::fs::write(&source, "fn main() { let n: i32 = \"bad\" }\n").unwrap();
    check(&["--color", "never"], false, true);
    std::fs::write(&source, "fn main() {}\n").unwrap();
    check(&["--const-steps", "700000", "-j1"], true, true);
    // A prechecked standalone program has no package-local .ctincr. The cold compile requests
    // real resident state, then runs the real linker, executable and test runner in the client.
    let exec = temp.0.join("execute.ct");
    std::fs::write(
        &exec,
        "fn main() { println(\"from actual codegen\") }\ntest \"actually executes\" { assert(7 == 7)? }\n",
    )
    .unwrap();
    let invoke = |verb: &str, flags: &[&str]| {
        let out = cmd(&temp.0)
            .current_dir(&temp.0)
            .env("CARROT_DAEMON", "1")
            .env("CARROT_TRACE_DAEMON", "1")
            .arg(verb)
            .arg(&exec)
            .args(flags)
            .output()
            .unwrap();
        assert!(out.status.success(), "{verb}: {}", String::from_utf8_lossy(&out.stderr));
        out
    };
    invoke("check", &[]);
    let run = invoke("run", &["--backend", "llvm"]);
    assert!(String::from_utf8_lossy(&run.stderr).contains("daemon: seeded compilation"), "{run:?}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "from actual codegen");
    invoke("check", &["--tests", "--profile", "test"]);
    let test = invoke("test", &[]);
    assert!(String::from_utf8_lossy(&test.stderr).contains("daemon: seeded compilation"), "{test:?}");
    assert_eq!(String::from_utf8_lossy(&test.stdout).trim(), "test result: 1 passed, 0 failed");
    // A package needing an external build step has to go through the ordinary frontend exactly once.
    std::fs::write(pkg.join("build.ct"), "fn main() {}\n").unwrap();
    let normal = cmd(&temp.0).current_dir(&pkg).args(["check", ".", "--offline"]).output().unwrap();
    check(&["--offline"], normal.status.success(), false);
}

/// Exercise the strict request against a real resident process even on hosts that permit pipes
/// but no socket listener. The standalone driver is the diagnostic oracle, not a golden snippet.
#[test]
fn stdio_package_profile_and_test_mode_match_the_standalone_frontend() {
    let temp = Temp::new();
    let pkg = temp.0.join("app");
    let source = pkg.join("src/main.ct");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(pkg.join("carrot.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n")
        .unwrap();
    let write = |text| std::fs::write(&source, text).unwrap();
    write("fn value(): i32 { 4 }\nfn main() { println(\"{value()}\") }\ntest \"works\" { assert(value() == 4) }\n");
    let mut child =
        cmd(&temp.0).args(["daemon", "serve", "--stdio"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let hello = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 1u32));
    let compiler = hello.get("compiler").as_str().unwrap();
    let request = |mode: &str, profile: &str| {
        Json::obj()
            .with("method", "analyze")
            .with("id", 2u32)
            .with("protocol", hello.get("protocol").clone())
            .with("compiler", compiler)
            .with("strict_cli", true)
            .with("path", pkg.to_str().unwrap())
            .with("config", hello.at(&["result", "config"]).clone())
            .with("target", hello.at(&["result", "target"]).clone())
            .with("mode", mode)
            .with("profile", profile)
            .with("release", profile == "release")
            .with("debug_assertions", profile != "release")
            .with("overflow_checks", profile != "release")
            .with("color", false)
            .with("width", 80u32)
            .with("hyperlinks", false)
            .with("jobs", 1u32)
    };
    let mut compare = |mode: &str, profile: &str| {
        let mut command = cmd(&temp.0);
        command
            .current_dir(&pkg)
            .args(["check", ".", "--profile", profile, "--offline", "--color", "never", "--width", "80"])
            .env_remove("CARROT_DAEMON");
        if mode == "test" {
            command.arg("--tests");
        }
        let plain = command.output().unwrap();
        let reply = send(&mut input, &mut output, request(mode, profile));
        let result = reply.get("result");
        assert_eq!(
            result.get("ok").as_bool(),
            Some(plain.status.success()),
            "resident: {reply:?}; CLI: {}",
            String::from_utf8_lossy(&plain.stderr)
        );
        let mut want = result.get("human").as_str().unwrap().to_string();
        if !plain.status.success() {
            let count = result.get("errors").as_u32().unwrap();
            let plural = if count == 1 { "" } else { "s" };
            want.push_str(&format!("error: could not check . ({count} error{plural})\nnote: for an explanation of an error code, run `carrot explain <code>`\n"));
        }
        assert_eq!(want.as_bytes(), plain.stderr, "{mode:?} {profile:?}: {}", String::from_utf8_lossy(&plain.stderr));
        result.clone()
    };
    assert_eq!(compare("check", "dev").get("reused_workspace").as_bool(), Some(false));
    assert_eq!(compare("check", "dev").get("files_parsed").as_u32(), Some(0));
    write("fn main() {}\ntest \"broken\" { let n: i32 = \"not a number\" }\n");
    assert_eq!(compare("test", "release").get("ok").as_bool(), Some(false));
    assert_eq!(compare("check", "dev").get("ok").as_bool(), Some(true));
    write("fn main() { let n: i32 = \"also broken\" }\n");
    assert_eq!(compare("check", "dev").get("ok").as_bool(), Some(false));
    std::fs::write(pkg.join("build.ct"), "fn main() {}\n").unwrap();
    let refused = send(&mut input, &mut output, request("check", "dev"));
    assert!(refused.get("error").as_str().is_some_and(|s| s.contains("standalone")), "{refused:?}");
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// Even without a compatible daemon, a watch check reuses the ordinary frontend and observes
/// every edit. Crucially its fallback never selects the one-shot ("forget on exit") memory policy.
#[test]
#[cfg(any(unix, windows))]
fn opted_in_watch_check_recovers_after_a_failed_edit() {
    watch_edit_cycle(false);
}

/// The positive path is distinct from fallback: a traced watch must actually reach the existing
/// socket/pipe for both the successful check and the invalid edit. Stopping that service between
/// edits must not kill the watcher or cause its last invalid verdict to leak into the repair.
#[test]
#[cfg(any(unix, windows))]
fn opted_in_watch_reuses_a_live_service_then_recovers_if_it_stops() {
    watch_edit_cycle(true);
}

#[cfg(any(unix, windows))]
fn watch_edit_cycle(live: bool) {
    struct Stop<'a>(&'a Path, bool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            if self.1 {
                let _ = cmd(self.0).args(["daemon", "stop"]).output();
            }
        }
    }
    struct Kill(std::process::Child);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let temp = Temp::new();
    let _stop = Stop(&temp.0, live);
    if live {
        let start = cmd(&temp.0).args(["daemon", "start"]).output().unwrap();
        assert!(start.status.success(), "{}", String::from_utf8_lossy(&start.stderr));
    }
    let source = temp.0.join("watch.ct");
    let log = temp.0.join("watch.log");
    std::fs::write(&source, "fn main() {}\n").unwrap();
    let child = cmd(&temp.0)
        .env("CARROT_DAEMON", "1")
        .env("CARROT_TRACE_DAEMON", "1")
        .args(["watch", "check", "--no-clear"])
        .arg(&source)
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&log).unwrap())
        .spawn()
        .unwrap();
    let _kill = Kill(child);
    let read = |needle: &str, count: usize| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(90);
        loop {
            let text = std::fs::read_to_string(&log).unwrap();
            if text.matches(needle).count() >= count {
                break;
            }
            assert!(std::time::Instant::now() < until, "never saw {needle}: {text}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    read("watch: waiting for changes", 1);
    if live {
        read("daemon: analyzed resident workspace", 1);
    }
    std::fs::write(&source, "fn main() { let n: i32 = \"broken\" }\n").unwrap();
    read("watch: check failed with exit status 1", 1);
    read("E0003", 1);
    if live {
        read("daemon: analyzed resident workspace", 2);
        let stop = cmd(&temp.0).args(["daemon", "stop"]).output().unwrap();
        assert!(stop.status.success(), "{}", String::from_utf8_lossy(&stop.stderr));
    }
    std::fs::write(&source, "fn main() { println(\"fixed\") }\n").unwrap();
    read("watch: check finished", 2);
    let trace = std::fs::read_to_string(&log).unwrap();
    assert_eq!(trace.matches("daemon: analyzed resident workspace").count(), if live { 2 } else { 0 }, "{trace}");
}

/// A fresh real codegen frontend can import a warm analysis without using its results as code:
/// shared bodies still pass through the normal backend and final CTFE policy. A mismatched
/// or unsaved editor text must be rechecked even when the last published revision is valid.
#[test]
fn stdio_checkpoint_seeds_codegen_bodies_and_respects_editor_buffers() {
    use carrot_query::{Db, EntryMode, Options, package};
    let temp = Temp::new();
    let src = temp.0.join("seed.ct");
    std::fs::write(
        &src,
        "fn keep(): i32 { 4 }\nfn change(): i32 { 5 }\nfn main() { println(\"{keep() + change()}\") }\n",
    )
    .unwrap();
    let src = src.canonicalize().unwrap();
    let mut child = cmd(&temp.0)
        // The integration-test process and the CLI are different executable images from the
        // same build. Negotiate that single identity for this test only; production does not
        // accept a memo written by an incompatible binary.
        .env("CARROT_STD_CACHE_BUILD_ID", carrot_query::library::compiler_identity().split_once(' ').unwrap().1)
        .args(["daemon", "serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let hi = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 1u32));
    let msg = |method: &str, path: &Path| {
        Json::obj()
            .with("method", method)
            .with("protocol", hi.get("protocol").clone())
            .with("compiler", hi.get("compiler").clone())
            .with("path", package::source_path_text(path))
            .with("config", hi.at(&["result", "config"]).clone())
            .with("id", 2u32)
    };
    let no_workspace = send(&mut input, &mut output, msg("checkpoint", &src));
    assert!(no_workspace.get("error").as_str().is_some(), "{no_workspace:?}");
    assert_eq!(send(&mut input, &mut output, msg("analyze", &src)).at(&["result", "ok"]).as_bool(), Some(true));
    let cp = send(&mut input, &mut output, msg("checkpoint", &src));
    let name = cp.at(&["result", "key"]).as_str().unwrap();
    assert!(name.len() == 64 && name.bytes().all(|c| c.is_ascii_hexdigit()));
    let file = temp.0.join("cache/daemon").join(format!("{name}.ctincr"));
    let options =
        Options { mode: EntryMode::Build, every_const: true, lazy_methods: true, jobs: 1, ..Default::default() };
    let mut compiler = Db::open(&src, options).unwrap();
    assert!(compiler.seed_if_cold(&file));
    let checked = compiler.analyze().unwrap();
    assert!(!checked.diagnostics.has_errors());
    assert_eq!(compiler.stats().files_parsed.len(), 0);
    assert!(compiler.stats().bodies_reused > 0, "the codegen path must reuse actual checked bodies");
    assert!(!compiler.seed_if_cold(&file), "cannot replace a live analysis");
    let ws = package::load_selected(&src, EntryMode::Lint, &Default::default()).unwrap();
    let unsaved =
        std::collections::HashMap::from([(src.clone(), "fn main() { let n: i32 = \"unsaved\" }\n".to_string())]);
    let mut editor =
        Db::from_workspace(&ws, &unsaved, Options { mode: EntryMode::Lint, ..Default::default() }).unwrap();
    assert!(editor.seed_if_cold(&file));
    let diag = editor.analyze().unwrap();
    assert!(diag.diagnostics.render(editor.sources()).contains("E0003"), "the editor must not adopt a disk result");
    std::fs::write(&file, b"broken incremental checkpoint").unwrap();
    let mut cold = Db::open(&src, Default::default()).unwrap();
    assert!(!cold.seed_if_cold(&file));
    assert!(!cold.analyze().unwrap().diagnostics.has_errors());
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// Test the actual framed protocol without an OS socket or a runnable Carrot target. An accepted
/// batch must preserve row order; a lookup after revocation cannot reuse a previous affirmative reply.
#[test]
fn stdio_verdicts_check_config_batch_order_and_revocation() {
    let temp = Temp::new();
    let pkg = temp.0.join("application");
    let target = temp.0.join("separate target");
    std::fs::create_dir(&pkg).unwrap();
    std::fs::write(pkg.join("carrot.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n")
        .unwrap();
    let mut child = cmd(&temp.0)
        .env("CARROT_TARGET_DIR", &target)
        .args(["daemon", "serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let hello = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 1u32));
    let identity = "a".repeat(64);
    let digest = "b".repeat(64);
    let directory = target.join("carrot/verdicts/v1").join(&identity[..2]).join(&identity[2..]);
    std::fs::create_dir_all(&directory).unwrap();
    let pass = format!("carrot-verdict 1 pass {digest}\n");
    std::fs::write(directory.join(&digest), &pass).unwrap();
    std::fs::write(directory.join("current"), &pass).unwrap();
    let config = hello.at(&["result", "config"]);
    let request = |rows, stamp: &Json| {
        Json::obj()
            .with("id", 2u32)
            .with("method", "verdicts")
            .with("compiler", hello.get("compiler").clone())
            .with("protocol", hello.get("protocol").clone())
            .with("config", stamp.clone())
            .with("path", pkg.to_str().unwrap())
            .with("entries", Json::Arr(rows))
    };
    let row = |hash: &str| Json::Arr(vec![Json::Str(identity.clone()), Json::Str(hash.into())]);
    let req = request(vec![row(&digest)], &Json::Str("different-config".into()));
    assert_eq!(send(&mut input, &mut output, req).get("error").as_str(), Some("incompatible verdict configuration"));
    let batch = |count: usize| (0..count).map(|i| if i % 2 == 0 { row(&digest) } else { row(&identity) }).collect();
    let valid = send(&mut input, &mut output, request(batch(256), config));
    assert_eq!(valid.get("result"), &Json::Arr((0..256).map(|i| Json::Bool(i % 2 == 0)).collect()));
    let over = send(&mut input, &mut output, request(batch(257), config));
    assert!(over.get("error").as_str().unwrap().contains("256"));
    let malformed = send(&mut input, &mut output, request(vec![Json::Bool(true)], config));
    assert!(malformed.get("error").as_str().is_some());
    std::fs::remove_file(directory.join("current")).unwrap();
    let after_revoke = send(&mut input, &mut output, request(vec![row(&digest)], config));
    assert_eq!(after_revoke.get("result"), &Json::Arr(vec![Json::Bool(false)]));
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// Alternate real workspaces, edit one while parked, then force a cancellation and LRU eviction.
/// Failure in one client cannot make the other's checkpoint unusable or advertise a stale success.
#[test]
fn stdio_workspace_lru_shares_budget_refreshes_parked_sources_and_expires_cleanly() {
    let temp = Temp::new();
    let paths = ["a.ct", "b.ct", "c.ct"].map(|name| temp.0.join(name));
    let good = "fn value(): i32 { 4 }\nfn main() { let n = value() + 1 }\n";
    for path in &paths {
        std::fs::write(path, good).unwrap();
    }
    let mut child =
        cmd(&temp.0).args(["daemon", "serve", "--stdio"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let hello = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 1u32));
    let request = |method, i: usize| {
        Json::obj()
            .with("id", 2u32)
            .with("method", method)
            .with("compiler", hello.get("compiler").clone())
            .with("protocol", hello.get("protocol").clone())
            .with("config", hello.at(&["result", "config"]).clone())
            .with("path", paths[i].to_str().unwrap())
    };
    let mut run = |req| send(&mut input, &mut output, req);
    let warm = run(request("analyze", 0));
    assert_eq!(warm.at(&["result", "ok"]).as_bool(), Some(true), "{warm:?}");
    assert_eq!(warm.at(&["result", "resident_workspaces"]).as_u32(), Some(1));
    let b = run(request("analyze", 1));
    assert_eq!(b.at(&["result", "reused_workspace"]).as_bool(), Some(false));
    assert_eq!(b.at(&["result", "resident_workspaces"]).as_u32(), Some(2));
    let a = run(request("analyze", 0));
    assert_eq!(a.at(&["result", "reused_workspace"]).as_bool(), Some(true), "{a:?}");
    assert_eq!(a.at(&["result", "files_parsed"]).as_u32(), Some(0));
    assert_eq!(a.at(&["result", "body_checks"]).as_u32(), Some(0));
    assert!(run(request("checkpoint", 1)).at(&["result", "key"]).as_str().is_some(), "parked B is checkpointable");
    // A hit on the workspace **graph** cannot hide an edit to a parked file's text.
    std::fs::write(&paths[1], good.replace("{ 4 }", "{ \"wrong\" }")).unwrap();
    let edited = run(request("analyze", 1).with("retain_bodies", 7u32));
    assert_eq!(edited.at(&["result", "reused_workspace"]).as_bool(), Some(true));
    assert_eq!(edited.at(&["result", "ok"]).as_bool(), Some(false));
    assert!(edited.at(&["result", "diagnostics"]).as_str().unwrap().contains("E0003"));
    assert!(edited.at(&["result", "resident_bodies"]).as_u32().unwrap() <= 7);
    assert!(run(request("checkpoint", 1)).get("error").as_str().is_some(), "no previous B success");
    assert!(run(request("checkpoint", 0)).get("error").as_str().is_none(), "other root A remains valid");
    std::fs::write(&paths[1], good).unwrap();
    let repaired = run(request("analyze", 1));
    assert_eq!(repaired.at(&["result", "ok"]).as_bool(), Some(true));
    let expired = run(request("analyze", 1).with("timeout_ms", 0u32).with("retain_bodies", 0u32));
    assert_eq!(expired.get("error").as_str(), Some("analysis deadline exceeded"));
    assert!(run(request("checkpoint", 1)).get("error").as_str().is_some());
    let zero = run(request("analyze", 0).with("retain_bodies", 0u32));
    assert_eq!(zero.at(&["result", "resident_bodies"]).as_u32(), Some(0));
    let c = run(request("analyze", 2)); // A is most recent; B must be evicted.
    assert_eq!(c.at(&["result", "resident_workspaces"]).as_u32(), Some(2));
    assert_eq!(run(request("checkpoint", 1)).get("error").as_str(), Some("no warm workspace"));
    assert!(run(request("checkpoint", 0)).get("error").as_str().is_none());
    let new_b = run(request("analyze", 1));
    assert_eq!(new_b.at(&["result", "reused_workspace"]).as_bool(), Some(false));
    assert_eq!(new_b.at(&["result", "ok"]).as_bool(), Some(true));
    drop(input);
    assert!(child.wait().unwrap().success());
}

/// Three roots force real disk restoration with a two-root LRU. A raw body from an old string
/// table must not be copied into an unrelated new table when a restored revision is saved again.
#[test]
fn stdio_repeated_eviction_and_resave_match_fresh_typed_function_bodies() {
    use carrot_query::{Db, EntryMode, Options};
    let temp = Temp::new();
    let roots = ["a", "b", "c"].map(|name| temp.0.join(name).join("main.ct"));
    for file in &roots {
        std::fs::create_dir(file.parent().unwrap()).unwrap();
    }
    let source = |which: usize, n: usize| {
        let marker = 97 + which + n;
        let mut s = format!("fn f0(x: i32): i32 {{ x + {marker} }}\n");
        for i in 1..16 {
            s += &format!("fn f{i}(x: i32): i32 {{ f{}(x) + 1 }}\n", i - 1);
        }
        s + "fn main() { println(\"{f15(1)}\") }\n"
    };
    let mut child = cmd(&temp.0)
        .env("CARROT_STD_CACHE_BUILD_ID", carrot_query::library::compiler_identity().split_once(' ').unwrap().1)
        .args(["daemon", "serve", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let hello = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 1u32));
    let msg = |method, path: &Path| {
        Json::obj()
            .with("id", 2u32)
            .with("method", method)
            .with("protocol", hello.get("protocol").clone())
            .with("compiler", hello.get("compiler").clone())
            .with("config", hello.at(&["result", "config"]).clone())
            .with("path", path.to_str().unwrap())
    };
    for n in [0, 1, 1, 2, 2, 3] {
        for (i, path) in roots.iter().enumerate() {
            std::fs::write(path, source(i, n)).unwrap();
            let reply = send(&mut input, &mut output, msg("analyze", path));
            assert_eq!(reply.at(&["result", "ok"]).as_bool(), Some(true), "root {i} revision {n}: {reply:?}");
            assert_eq!(reply.at(&["result", "reused_workspace"]).as_bool(), Some(false));
        }
    }
    let path = &roots[2];
    let cp = send(&mut input, &mut output, msg("checkpoint", path));
    let key = cp.at(&["result", "key"]).as_str().expect("exported checkpoint");
    let file = temp.0.join("cache/daemon").join(format!("{key}.ctincr"));
    // Compare the actual decoded user function bodies to a fresh analysis. A wrong in-range
    // string number cannot hide behind an apparently successful analysis with wrong names/code.
    let bodies = |seed: bool| {
        let options =
            Options { mode: EntryMode::Build, every_const: true, lazy_methods: true, jobs: 1, ..Default::default() };
        let mut db = Db::open(path, options).unwrap();
        if seed {
            assert!(db.seed_if_cold(&file));
        }
        let analyzed = db.analyze().unwrap();
        assert!(!analyzed.diagnostics.has_errors());
        let program = analyzed.program.unwrap();
        let found: std::collections::BTreeMap<_, _> = program
            .functions
            .iter()
            .filter_map(|f| {
                let short = f.name.rsplit('.').next()?;
                let n = short.strip_prefix('f')?.parse::<usize>().ok()?;
                (n < 16).then(|| (n, format!("{:?}", *f.code)))
            })
            .collect();
        assert_eq!(found.len(), 16, "all fixture functions must be checked");
        found
    };
    assert_eq!(bodies(true), bodies(false));
    std::fs::write(path, source(2, 4).replace("x + 103", "x + \"bad\"")).unwrap();
    let bad = send(&mut input, &mut output, msg("analyze", path));
    assert_eq!(bad.at(&["result", "ok"]).as_bool(), Some(false), "{bad:?}");
    assert!(bad.at(&["result", "diagnostics"]).as_str().unwrap().contains("E0003"));
    drop(input);
    assert!(child.wait().unwrap().success());
    // Each run below starts a new process and restores/resaves a previously recovered program.
    // In particular, repairing the last failed edit must never resurrect the previous diagnostics.
    for revision in [4, 4, 5] {
        std::fs::write(path, source(2, revision)).unwrap();
        let mut restarted = cmd(&temp.0)
            .env("CARROT_STD_CACHE_BUILD_ID", carrot_query::library::compiler_identity().split_once(' ').unwrap().1)
            .args(["daemon", "serve", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = restarted.stdin.take().unwrap();
        let mut output = BufReader::new(restarted.stdout.take().unwrap());
        let greeting = send(&mut input, &mut output, Json::obj().with("method", "hello").with("id", 1u32));
        assert_eq!(greeting.get("compiler"), hello.get("compiler"));
        assert_eq!(greeting.get("protocol"), hello.get("protocol"));
        let checked = send(&mut input, &mut output, msg("analyze", path));
        assert_eq!(checked.at(&["result", "ok"]).as_bool(), Some(true), "{checked:?}");
        assert_eq!(checked.at(&["result", "reused_workspace"]).as_bool(), Some(false));
        assert!(send(&mut input, &mut output, msg("checkpoint", path)).at(&["result", "key"]).as_str().is_some());
        drop(input);
        assert!(restarted.wait().unwrap().success());
    }
}
