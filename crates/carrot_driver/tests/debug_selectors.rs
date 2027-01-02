//! Regression for #1808: CLI and editor DAP launches select from the binary's actual test dispatcher.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fixture(PathBuf);
impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("carrot-debug-selectors-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("src")).unwrap();
        // A list filtered by the manifest must never change the indices the debugger passes to its binary.
        fs::write(
            path.join("carrot.toml"),
            "[package]\nname = \"debugselectors\"\nversion = \"0.1.0\"\n\n[test]\nexclude-tags = [\"slow\"]\n",
        )
        .unwrap();
        fs::write(path.join("src/main.ct"), "fn main() {}\n").unwrap();
        Self(path)
    }

    fn write_tests(&self, reversed: bool) {
        let parse = "test \"parse\" { println(\"parse\") }\n";
        let empty = "#[tag(\"slow\")]\ntest \"parse_empty\" { println(\"empty\") }\n";
        let other = "test \"42\" { println(\"numeric\") }\n\ngroup \"suite\" {\n    test \"works\" { println(\"grouped\") }\n}\n";
        let source = if reversed { format!("{parse}{empty}{other}") } else { format!("{empty}{parse}{other}") };
        fs::write(self.0.join("src/parser.ct"), source).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(args).current_dir(&self.0).env("NO_COLOR", "1").env_remove("CARROT_TARGET_DIR");
        command
    }

    fn prepare(&self, selector: &str, exact: bool) -> (PathBuf, Output) {
        let program = self.0.join("ready").with_extension(std::env::consts::EXE_EXTENSION);
        let mut command = self.command(&["debug", ".", "--test", selector, "--prepare-test"]);
        command.arg(&program);
        if exact {
            command.arg("--test-exact");
        }
        (program, command.output().unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_output(output: &Output, expected: &str) {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
}

fn run_test(program: &Path, index: &str, expected: &str) {
    assert_output(&Command::new(program).arg(index).output().unwrap(), expected);
}

#[test]
fn prepared_dispatcher_is_the_source_of_truth() {
    let fixture = Fixture::new("prepare");
    for reversed in [false, true] {
        fixture.write_tests(reversed);
        let selectors = [
            ("parser.parse", false, "parse"),
            ("parse_empty", false, "empty"),
            ("parser::suite::works", true, "grouped"),
            ("parser.42", true, "numeric"),
        ];
        // Only the overlapping path needs both declaration orders.
        for &(selector, exact, expected) in &selectors[..if reversed { 1 } else { selectors.len() }] {
            let (program, prepared) = fixture.prepare(selector, exact);
            let stdout = String::from_utf8_lossy(&prepared.stdout);
            assert!(prepared.status.success(), "{selector}: {}", String::from_utf8_lossy(&prepared.stderr));
            assert!(stdout.trim().parse::<usize>().is_ok(), "invalid index: {stdout}");
            run_test(&program, stdout.trim(), expected);
        }
        // Preserve positional selection regardless of which test's declaration comes first.
        let (program, prepared) = fixture.prepare("0", false);
        assert_output(&prepared, "0");
        run_test(&program, "0", if reversed { "parse" } else { "empty" });
    }
    // An editor path of "42" is a literal root test name, whereas the CLI's non-exact "42" is an index.
    fs::write(
        fixture.0.join("src/main.ct"),
        r#"fn main() {}
    test "42" { println("root numeric") }
"#,
    )
    .unwrap();
    let (program, prepared) = fixture.prepare("42", true);
    assert!(prepared.status.success(), "{}", String::from_utf8_lossy(&prepared.stderr));
    run_test(&program, String::from_utf8_lossy(&prepared.stdout).trim(), "root numeric");
}

#[test]
fn bad_selectors_do_not_start_the_debugger() {
    let fixture = Fixture::new("reject");
    fixture.write_tests(false);
    for (query, expected) in [
        ("parse", "ambiguous test selector"),
        ("not_present", "no test path contains"),
        ("99999", "past the last test"),
    ] {
        // A missing debugger would report "cannot start" if the command reached its launch stage.
        let missing = fixture.0.join("must-not-start");
        let output = fixture.command(&["debug", ".", "--test", query, "--debugger"]).arg(missing).output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
        assert!(!stderr.contains("cannot start the debugger"), "{stderr}");
        if query == "parse" {
            assert!(stderr.contains("`parser.parse`") && stderr.contains("`parser.parse_empty`"), "{stderr}");
        }
    }
}

#[cfg(unix)]
#[test]
fn cli_and_real_dap_launch_share_the_same_selection() {
    use carrot_lsp::{json::Json, rpc};
    use std::io::BufReader;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;

    let fixture = Fixture::new("launch");
    fixture.write_tests(false);
    // The CLI's custom debugger receives the actual program and dispatcher index and runs them.
    let stub = fixture.0.join("stub-debugger");
    fs::write(&stub, "#!/bin/sh\nwhile [ \"$1\" != --args ]; do shift; done\nshift\nexec \"$@\"\n").unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let output = fixture.command(&["debug", ".", "--test", "parser.parse", "--debugger"]).arg(stub).output().unwrap();
    assert_output(&output, "parse");

    // Run the real DAP server, with the existing scripted backend recording forwarded requests. A bad launch
    // must produce a negative response (not close the protocol), and the backend must receive no bad launch.
    let stub = fixture.0.join("stub-backend");
    let backend_script = fixture.0.join("backend.py");
    fs::write(&backend_script, include_str!("../../../tests/driver/src/programs/dap_stub.txt")).unwrap();
    fs::write(&stub, format!("#!/bin/sh\nexec python3 \"{}\"\n", backend_script.display())).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let log_file = fixture.0.join("dap.log");
    let mut child = fixture
        .command(&["dap"])
        .env("CARROT_DAP_BACKEND", &stub)
        .env("CARROT_DAP_LOG", &log_file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        while let Ok(Some(message)) = rpc::read_message(&mut output) {
            if send.send(message).is_err() {
                break;
            }
        }
    });
    let mut request = |seq: i64, command: &str, args: Json| {
        rpc::write_message(
            &mut input,
            &Json::obj().with("type", "request").with("seq", seq).with("command", command).with("arguments", args),
        )
        .unwrap();
        loop {
            let response = receive.recv_timeout(std::time::Duration::from_secs(120)).unwrap().unwrap();
            if response.get("request_seq").as_i64() == Some(seq) {
                break response;
            }
        }
    };
    let target = fixture.0.to_string_lossy().to_string();
    let launch = |name: &str| Json::obj().with("target", target.as_str()).with("test", name);
    assert_eq!(request(1, "initialize", Json::obj()).get("success").as_bool(), Some(true));
    for (seq, selector, expected) in [(2, "parse", "ambiguous test selector"), (3, "missing", "no test path contains")]
    {
        let response = request(seq, "launch", launch(selector));
        assert_eq!(response.get("success").as_bool(), Some(false), "{response:?}");
        assert!(response.get("message").as_str().unwrap_or_default().contains(expected), "{response:?}");
        assert!(!fs::read_to_string(&log_file).unwrap().contains("\"command\": \"launch\""));
    }
    // This is the exact path and flag used by the editor lens. It must ignore the test manifest's tag filters.
    let response = request(4, "launch", launch("parser.parse").with("testExact", true));
    assert_eq!(response.get("success").as_bool(), Some(true), "{response:?}");
    let log = fs::read_to_string(&log_file).unwrap();
    let launches: Vec<_> = log
        .lines()
        .map(|line| Json::parse(line).unwrap())
        .filter(|message| message.get("command").as_str() == Some("launch"))
        .collect();
    assert_eq!(launches.len(), 1);
    let args = launches[0].get("arguments");
    assert!(args.get("testExact").as_bool().is_none());
    let program = Path::new(args.get("program").as_str().unwrap());
    let index = args.get("args").as_array()[0].as_str().unwrap();
    run_test(program, index, "parse");
    assert_eq!(request(5, "disconnect", Json::obj()).get("success").as_bool(), Some(true));
    drop(input);
    assert!(child.wait().unwrap().success());
    reader.join().unwrap();
}
