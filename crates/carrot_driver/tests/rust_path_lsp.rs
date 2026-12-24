//! Exercise the real path-crate pipeline: a live `carrot lsp`, an independent trusted `carrot build`, and an
//! unsaved editor module. No package registry, network or pre-generated binding fixture is involved.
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

const SOURCE: &str = "use facade\nfn sum_it(): i32 { unsafe { facade.facade_sum(2, 3) } }\n";
const RUST: &str = "/// Add two numbers from a path crate.\npub fn sum(a: i32, b: i32) -> i32 { a + b }\n";
const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2027\"\n[rust]\ntoolchain = \"1.100.0\"\n[rust.crates]\nfacade = { path = \"facade\" }\n";

fn run(root: &Path, release: bool) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
    command.arg("run");
    if release {
        command.arg("--release");
    }
    let output = command
        .arg(".")
        .current_dir(root)
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("CARROT_TARGET_DIR")
        .env_remove("CARROT_CONFIG")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "5");
}

fn watch(client: &mut Client, path: &Path) {
    client.notify(
        "workspace/didChangeWatchedFiles",
        Json::obj().with("changes", Json::Arr(vec![Json::obj().with("uri", uri(path)).with("type", 2)])),
    );
}

fn hover(client: &mut Client, pos: &Json) -> String {
    client.call("textDocument/hover", pos.clone()).at(&["contents", "value"]).as_str().unwrap_or("").to_string()
}

#[test]
fn trusted_path_crate_loads_in_live_editor_without_restarting_or_saving() {
    let fixture = Fixture(fresh_dir("rust-path"));
    let root = &fixture.0;
    for dir in ["src", "facade/src", ".carrot"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let manifest = root.join("carrot.toml");
    let rust = root.join("facade/src/lib.rs");
    fs::write(&manifest, MANIFEST).unwrap();
    fs::write(root.join(".carrot/config.toml"), "[build]\ntarget-dir = \"generated\"\n").unwrap();
    fs::write(
        root.join("facade/Cargo.toml"),
        "[package]\nname = \"facade\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(&rust, RUST).unwrap();
    fs::write(
        root.join("src/main.ct"),
        "use facade\nfn main() {\n    let n = unsafe { facade.facade_sum(2, 3) }\n    println(\"{n}\")\n}\n",
    )
    .unwrap();
    let mut client = Client::with_project_target(&[root]);
    let doc_path = root.join("src/scratch.ct");
    let document = uri(&doc_path);
    client.notify(
        "textDocument/didOpen",
        Json::obj().with(
            "textDocument",
            Json::obj().with("uri", &document).with("languageId", "carrot").with("version", 1).with("text", SOURCE),
        ),
    );
    let diag = client.diagnostics(&uri(&manifest), |p| !p.get("diagnostics").as_array().is_empty());
    assert!(
        diag.iter().any(|d| d.get("code").as_str() == Some("rust-binding-cache")
            && d.get("message").as_str().unwrap_or("").contains("trusted `carrot build`")
            && line_char(d.at(&["range", "start"])).0 == 7),
        "{diag:?}"
    );
    let target = root.join("generated/carrot/debug");
    assert!(!target.exists(), "opening the editor must not run the Rust build");
    assert!(!doc_path.exists(), "open unsaved documents must be in-memory modules");
    let pos = client.at(&document, SOURCE, "facade_sum(2", 0, 2);
    assert!(client.call("textDocument/definition", pos.clone()).is_null());

    run(root, false);
    // No watch notification: the request's bounded metadata probe discovers the first completed build.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !hover(&mut client, &pos).contains("facade_sum") {
        assert!(std::time::Instant::now() < deadline, "trusted path module never became available");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let doc_text = hover(&mut client, &pos);
    assert!(doc_text.contains("Add two numbers from a path crate"), "{doc_text}");
    let binding = target.join("rust-src/facade.ct");
    let definitions = client.call("textDocument/definition", pos.clone());
    let defs = definitions.as_array();
    assert!(defs.iter().any(|d| d.get("uri").as_str() == Some(uri(&binding).as_str())), "{definitions:?}");
    assert!(defs.iter().any(|d| d.get("uri").as_str() == Some(uri(&rust).as_str())), "{definitions:?}");
    let completion = client.call("textDocument/completion", client.at(&document, SOURCE, "facade.facade_sum", 0, 7));
    assert!(
        completion.get("items").as_array().iter().any(|item| item.get("label").as_str() == Some("facade_sum")),
        "{completion:?}"
    );
    let sig = client.call("textDocument/signatureHelp", client.at(&document, SOURCE, "facade_sum(2, ", 0, 14));
    assert_eq!(sig.get("activeParameter").as_u32(), Some(1), "{sig:?}");
    assert!(
        sig.get("signatures").as_array()[0]
            .at(&["documentation", "value"])
            .as_str()
            .is_some_and(|s| s.contains("Add two numbers from a path crate")),
        "{sig:?}"
    );
    let mut params = pos.clone();
    params.set("context", Json::obj().with("includeDeclaration", true));
    let refs = client.call("textDocument/references", params);
    assert!(refs.as_array().iter().any(|r| r.get("uri").as_str() == Some(&document)), "{refs:?}");
    // Updating the Rust crate hides the stale result, then a second build changes its signature.
    fs::write(&rust, RUST.replace("a: i32, b: i32) -> i32", "a: i64, b: i64) -> i64")).unwrap();
    watch(&mut client, &rust);
    assert!(client.call("textDocument/definition", pos.clone()).is_null());
    run(root, false);
    watch(&mut client, &target.join("rust/facade/editor.json"));
    assert!(hover(&mut client, &pos).contains("i64"));
    fs::write(&manifest, MANIFEST.replace("1.100.0", "1.99.0")).unwrap();
    watch(&mut client, &manifest);
    assert!(client.call("textDocument/definition", pos.clone()).is_null());
    fs::write(&manifest, MANIFEST).unwrap();
    watch(&mut client, &manifest);
    watch(&mut client, &root.join("carrot.lock"));
    assert!(hover(&mut client, &pos).contains("i64"));
    run(root, true);
    let release = root.join("generated/carrot/release/rust-src/facade.ct");
    assert!(release.is_file());
    // Prefer a valid dev build but never let a corrupt/stale dev binding shadow a valid release build.
    let locations = client.call("textDocument/definition", pos.clone());
    assert!(locations.as_array().iter().any(|d| d.get("uri").as_str() == Some(uri(&binding).as_str())));
    // Replacing both copies of the module cannot satisfy the build receipt's recorded digest.
    let bad = "fn injected() {}\n";
    fs::write(&binding, bad).unwrap();
    fs::write(target.join("rust/facade/bindings.ct"), bad).unwrap();
    watch(&mut client, &binding);
    let locations = client.call("textDocument/definition", pos.clone());
    assert!(
        locations.as_array().iter().any(|d| d.get("uri").as_str() == Some(uri(&release).as_str())),
        "{locations:?}"
    );
    assert!(!locations.as_array().iter().any(|d| d.get("uri").as_str() == Some(uri(&binding).as_str())));
    fs::write(&release, bad).unwrap();
    watch(&mut client, &release);
    assert!(client.call("textDocument/definition", pos).is_null());
    assert!(!doc_path.exists());
    assert_eq!(client.shutdown(), 0);
}
