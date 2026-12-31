//! The live language server accepts build-script output written by a real `carrot check` (BS4, issue #2284).
#[path = "../../carrot_lsp/tests/common/mod.rs"]
mod common;

use carrot_lsp::json::Json;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const OWNER: &str = r#"fn main() {
    let args = env.args()
    let out = args[2]
    match write_file("{out}/src/generated.ct", "const ANSWER: i32 = 42\n") {
        Result.Ok(_) => {}
        Result.Err(_) => panic("cannot write the generated module"),
    }
}
"#;
const MAIN: &str = "use generated\n\nfn main() {\n    assert(generated.ANSWER == 42)\n}\n";

fn check(root: &Path) {
    let output = Command::new(env!("CARGO_BIN_EXE_carrot"))
        .arg("check")
        .arg(".")
        .current_dir(root)
        .env("NO_COLOR", "1")
        .env_remove("CARROT_TARGET_DIR")
        .env_remove("CARROT_CONFIG")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "carrot check failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn definition_has(reply: &Json, expected: &str) -> bool {
    reply.get("uri").as_str() == Some(expected)
        || reply.as_array().iter().any(|loc| loc.get("uri").as_str() == Some(expected))
}

#[test]
fn live_editor_loads_modules_generated_by_a_real_build_script() {
    let fixture = Fixture(fresh_dir("build-script-lsp"));
    let root = &fixture.0;
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("carrot.toml"), "[package]\nname = \"lspgen\"\nversion = \"0.1.0\"\n").unwrap();
    fs::write(root.join("build.ct"), OWNER).unwrap();
    fs::write(root.join("src/main.ct"), MAIN).unwrap();

    let mut client = Client::new(&[root]);
    let (uri_main, _) = client.open(&root.join("src/main.ct"));
    let diagnostics = client.diagnostics(&uri_main, |_| true);
    assert!(
        diagnostics.iter().any(|d| d.get("code").as_str() == Some("E0002")),
        "before the script runs, the generated module is missing: {diagnostics:?}"
    );

    check(root);
    let generated = root.join("target/carrot/debug/src/generated.ct");
    assert!(generated.is_file(), "carrot check ran build.ct");
    let position = client.at(&uri_main, MAIN, "generated.ANSWER", 0, 10);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let definitions = client.call("textDocument/definition", position.clone());
        if definition_has(&definitions, &uri(&generated)) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the generated module never became visible: {}",
            definitions.to_text()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        client
            .diagnostics(&uri_main, |p| {
                p.get("diagnostics").as_array().iter().all(|d| d.get("severity").as_i64() != Some(1))
            })
            .iter()
            .all(|d| d.get("severity").as_i64() != Some(1)),
        "the generated module resolves with no errors"
    );
    assert_eq!(client.shutdown(), 0);
}
