//! Real process tests of the resident analysis endpoint, including edited source and version mismatch.
use carrot_lsp::json::Json;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let path = base.join(format!("carrot-daemon-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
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
