//! A workspace member must neither see another member's same-name binding nor keep an obsolete target-dir on a
//! project config edit. The driver integration test builds and runs the actual Rust projects; this fixture lets
//! the standalone LSP suite exercise target changes strictly offline, without a Rust toolchain.
mod common;

use carrot_lsp::json::Json;
use carrot_query::package::rust_cache::{KEY_VERSION, RECEIPT};
use carrot_sha256::hex;
use carrot_tir::target::Target;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn publish(workspace: &Path, target: &str, member: &str, value: &str) {
    let dir = workspace.join(member);
    let out = workspace.join(target).join("carrot/debug/packages").join(member);
    let work = out.join("rust/facade");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(out.join("rust-src")).unwrap();
    let source = format!("/// {value} binding.\npub fn value(): i32 {{ 1 }}\n");
    let manifest = fs::read(dir.join("carrot.toml")).unwrap();
    let key = format!(
        "{KEY_VERSION}\nfixture manifest={} target={}\ntoolchain 1.100.0\nprofile debug\nname facade\npackage facade\ndir {}\n",
        hex(&manifest),
        Target::host().triple(),
        dir.join("facade").canonicalize().unwrap().display()
    );
    fs::write(work.join("rust.key"), &key).unwrap();
    fs::write(work.join("bindings.ct"), &source).unwrap();
    fs::write(out.join("rust-src/facade.ct"), &source).unwrap();
    fs::write(
        work.join(RECEIPT),
        Json::obj()
            .with("schema", 1)
            .with("key_sha256", hex(key.as_bytes()))
            .with("module_sha256", hex(source.as_bytes()))
            .with("origins", Json::Arr(Vec::new()))
            .to_text(),
    )
    .unwrap();
}

#[test]
fn path_bindings_follow_workspace_profile_config_and_target_without_crossing_members() {
    let fixture = Fixture(fresh_dir("workspace-path-rust"));
    let root = &fixture.0;
    fs::write(root.join("carrot.toml"), "[workspace]\nmembers = [\"first\", \"second\"]\n").unwrap();
    fs::create_dir(root.join(".carrot")).unwrap();
    let config = root.join(".carrot/config.toml");
    fs::write(&config, "[build]\ntarget-dir = \"generated\"\n").unwrap();
    const SOURCE: &str = "use facade\nfn main() { assert(facade.value() == 1) }\n";
    for member in ["first", "second"] {
        let dir = root.join(member);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir(dir.join("facade")).unwrap();
        fs::write(dir.join("carrot.toml"), format!("[package]\nname = \"{member}\"\nversion = \"0.1.0\"\nedition = \"2027\"\n[rust]\ntoolchain = \"1.100.0\"\n[rust.crates]\nfacade = {{ path = \"facade\" }}\n")).unwrap();
        fs::write(dir.join("src/main.ct"), SOURCE).unwrap();
        publish(root, "generated", member, member);
        publish(root, "other", member, &format!("updated {member}"));
    }
    let mut client = Client::with_project_target(&[root]);
    let first = client.open(&root.join("first/src/main.ct")).0;
    let second = client.open(&root.join("second/src/main.ct")).0;
    let hover = |client: &mut Client, doc: &str| {
        let p = client.at(doc, SOURCE, "facade.value()", 0, 9);
        client.call("textDocument/hover", p).at(&["contents", "value"]).as_str().unwrap_or("").to_string()
    };
    assert!(hover(&mut client, &first).contains("first binding"));
    assert!(hover(&mut client, &second).contains("second binding"));
    fs::write(&config, "[build]\ntarget-dir = \"other\"\n").unwrap();
    let change = Json::obj().with("uri", uri(&config)).with("type", 2);
    client.notify("workspace/didChangeWatchedFiles", Json::obj().with("changes", Json::Arr(vec![change])));
    assert!(hover(&mut client, &first).contains("updated first binding"));
    assert!(hover(&mut client, &second).contains("updated second binding"));
    let target = |client: &mut Client, target: &str| {
        client.notify(
            "workspace/didChangeConfiguration",
            Json::obj().with("settings", Json::obj().with("carrot", Json::obj().with("target", target))),
        )
    };
    target(&mut client, "wasm32-browser");
    assert!(!hover(&mut client, &first).contains("updated first binding"), "native bindings leaked to Wasm");
    target(&mut client, "");
    assert!(hover(&mut client, &second).contains("updated second binding"));
    assert_eq!(client.shutdown(), 0);
}
