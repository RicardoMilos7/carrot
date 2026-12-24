//! A terminal `carrot add --foreign crates` should publish the usable binding before any program build,
//! including in an already-open editor. The local sparse registry exercises the same resolver and Rustdoc
//! generator as crates.io without depending on live network or mutable registry versions.
#[path = "../../carrot_lsp/tests/common/mod.rs"]
mod common;

use carrot_lsp::json::Json;
use carrot_sha256::hex;
use carrot_tir::target::Target;
use common::*;
use miniz_oxide::deflate::compress_to_vec;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A tiny two-file ustar.gz archive. Keeping the sparse index, package checksum, and input independent of
/// Carrot's provider makes this an actual registry lookup test rather than a synthetic binding receipt.
fn package_archive(files: &[(&str, &str)]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, body) in files {
        let mut header = [0u8; 512];
        let named = format!("fixture-math-1.0.0/{name}");
        header[..named.len()].copy_from_slice(named.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", body.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum: u32 = header.iter().map(|b| u32::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
        tar.extend(header);
        tar.extend(body.as_bytes());
        tar.resize(tar.len().next_multiple_of(512), 0);
    }
    tar.extend([0u8; 1024]);
    let mut gzip = vec![31, 139, 8, 0, 0, 0, 0, 0, 0, 255];
    gzip.extend(compress_to_vec(&tar, 6));
    gzip.extend(crc32fast::hash(&tar).to_le_bytes());
    gzip.extend((tar.len() as u32).to_le_bytes());
    gzip
}

fn publish_registry(root: &Path) -> PathBuf {
    let index = root.join("index");
    let archive_path = root.join("fixture-math-1.0.0.crate");
    fs::create_dir_all(index.join("fi/xt")).unwrap();
    let archive = package_archive(&[
        ("Cargo.toml", "[package]\nname=\"fixture-math\"\nversion=\"1.0.0\"\nedition=\"2024\"\n"),
        (
            "src/lib.rs",
            "/// Adds an offset without consuming the caller's value.\npub fn add(value: i32, offset: i32) -> i32 { value + offset }\n",
        ),
    ]);
    fs::write(&archive_path, &archive).unwrap();
    fs::write(
        index.join("config.json"),
        Json::obj().with("dl", format!("{}/{{crate}}-{{version}}.crate", uri(root))).to_text(),
    )
    .unwrap();
    fs::write(
        index.join("fi/xt/fixture-math"),
        Json::obj()
            .with("name", "fixture-math")
            .with("vers", "1.0.0")
            .with("deps", Json::Arr(Vec::new()))
            .with("features", Json::obj())
            .with("cksum", hex(&archive))
            .with("yanked", false)
            .with("links", Json::Null)
            .with("v", 2)
            .to_text(),
    )
    .unwrap();
    index
}

#[test]
fn rust_add_refreshes_unsaved_editor_from_real_generated_bindings_without_build() {
    let fixture = Fixture(fresh_dir("rust-add"));
    let root = &fixture.0;
    let index = publish_registry(root);
    let app = root.join("app");
    fs::create_dir_all(app.join("src")).unwrap();
    let main = app.join("src/main.ct");
    const MAIN: &str = "fn main() {}\n";
    const EDIT: &str = "use arithmetic_fixture\nfn sum_it(): i32 { arithmetic_fixture.add(3, 5) }\n";
    fs::write(&main, MAIN).unwrap();
    fs::write(
        app.join("carrot.toml"),
        "[package]\nname=\"app\"\nversion=\"0.1.0\"\nedition=\"2027\"\n[rust]\ntoolchain=\"1.100.0\"\n",
    )
    .unwrap();

    let mut client = Client::with_project_target(&[&app]);
    let document = uri(&app.join("src/scratch.ct"));
    client.notify(
        "textDocument/didOpen",
        Json::obj().with(
            "textDocument",
            Json::obj().with("uri", &document).with("languageId", "carrot").with("version", 1).with("text", EDIT),
        ),
    );
    let position = client.at(&document, EDIT, "arithmetic_fixture.add(", 0, "arithmetic_fixture.".len() + 1);
    assert!(client.call("textDocument/definition", position.clone()).is_null());
    let binding_index = carrot_query::package::foreign_cache::index_path(&app, Target::host().triple());
    assert!(!binding_index.exists(), "opening the editor must not install dependencies");

    let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
        .args([
            "add",
            "arithmetic_fixture",
            "--foreign",
            "crates",
            "--package",
            "fixture-math",
            "--version",
            "=1.0.0",
            "--foreign-option",
            &format!("registry=\"{}\"", uri(&index)),
            "--offline",
        ])
        .env("CARGO_NET_OFFLINE", "true")
        .env_remove("CARROT_CONFIG")
        .env_remove("CARROT_TARGET_DIR")
        .env("CARROT_HOME", root.join("carrot-home"))
        .current_dir(&app)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let bytes = fs::read(&binding_index).unwrap();
    let published = Json::parse_strict(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let modules = published.get("modules").as_array();
    assert_eq!(modules.len(), 1);
    let module = &modules[0];
    assert!(module.get("note").is_null(), "explicit add still deferred the Rust binding: {module:?}");
    let binding = binding_index.parent().unwrap().join(module.get("file").as_str().unwrap());
    assert!(fs::read_to_string(&binding).unwrap().contains("Adds an offset"));

    // Real terminal add, no manual build/fetch or watcher message. Even if target/ is filtered, bounded polling
    // discovers the published manifest/index while the unrelated unsaved source remains in the same live server.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let hover = client.call("textDocument/hover", position.clone());
        if hover.at(&["contents", "value"]).as_str().is_some_and(|s| s.contains("Adds an offset")) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "typed binding never refreshed: {hover:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let complete = client.call(
        "textDocument/completion",
        client.at(&document, EDIT, "arithmetic_fixture.add(", 0, "arithmetic_fixture.".len() + 1),
    );
    assert!(complete.get("items").as_array().iter().any(|i| i.get("label").as_str() == Some("add")), "{complete:?}");
    let sig = client.call("textDocument/signatureHelp", client.at(&document, EDIT, "add(3, ", 0, 7));
    assert_eq!(sig.get("activeParameter").as_u32(), Some(1), "{sig:?}");
    let signature = &sig.get("signatures").as_array()[0];
    assert!(signature.get("label").as_str().is_some_and(|s| s.contains("value: i32") && s.contains("offset: i32")));
    let locations = client.call("textDocument/definition", position);
    assert!(
        locations.as_array().iter().any(|loc| loc.get("uri").as_str() == Some(uri(&binding).as_str())),
        "{locations:?}"
    );
    assert!(
        locations
            .as_array()
            .iter()
            .any(|loc| loc.get("uri").as_str().is_some_and(|s| s.ends_with("/fixture-math-1.0.0/src/lib.rs"))),
        "{locations:?}"
    );
    assert!(!app.join("src/scratch.ct").exists());
    assert_eq!(fs::read_to_string(main).unwrap(), MAIN);
    assert_eq!(fs::read(binding_index).unwrap(), bytes, "the editor must not rewrite the binding index");
    assert_eq!(client.shutdown(), 0);
}
