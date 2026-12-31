//! Build-script generated modules in the editor (`spec/build-scripts.md`, BS4; issue #2284).
mod common;

use carrot_lsp::json::Json;
use carrot_query::package::build_output::{BUILD_SCRIPT, KEY_FILE, KEY_VERSION, hash_bytes, walk_files};
use carrot_tir::target::Target;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};

const MAIN: &str = "use generated\n\nfn main() {\n    assert(generated.ANSWER == 42)\n}\n";
const SCRIPT: &str = "fn main() {}\n";

struct Project(PathBuf);

impl Project {
    fn new() -> Project {
        let root = fresh_dir("build-script");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("carrot.toml"), "[package]\nname = \"lspgen\"\nversion = \"0.1.0\"\n").unwrap();
        fs::write(root.join(BUILD_SCRIPT), SCRIPT).unwrap();
        fs::write(root.join("src/main.ct"), MAIN).unwrap();
        Project(root)
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn output_dir(&self, profile: &str) -> PathBuf {
        self.0.join("target/carrot").join(profile)
    }

    /// Replaces one profile's generated modules and writes a matching successful build key.
    fn publish(&self, profile: &str, files: &[(&str, &str)]) -> (PathBuf, PathBuf) {
        let out = self.output_dir(profile);
        let src = out.join("src");
        let _ = fs::remove_dir_all(&src);
        fs::create_dir_all(&src).unwrap();
        for (relative, text) in files {
            let path = src.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let mut outputs = Vec::new();
        walk_files(&src, &src, &mut outputs).unwrap();
        outputs.sort();
        let manifest = fs::read(self.0.join("carrot.toml")).unwrap();
        let script = fs::read(self.0.join(BUILD_SCRIPT)).unwrap();
        let mut key = format!(
            "{KEY_VERSION}\ncompiler fixture\nprofile fixture\ntarget {}\nscript {:016x}\nmanifest {:016x}\n",
            Target::host().triple(),
            hash_bytes(&script),
            hash_bytes(&manifest)
        );
        for (relative, path) in &outputs {
            let bytes = fs::read(path).unwrap();
            key.push_str(&format!("output {:016x} {relative}\n", hash_bytes(&bytes)));
        }
        let key_path = out.join(KEY_FILE);
        fs::write(&key_path, key).unwrap();
        (src, key_path)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn watched(client: &mut Client, path: &Path, kind: u32) {
    let change = Json::obj().with("uri", uri(path)).with("type", kind);
    client.notify("workspace/didChangeWatchedFiles", Json::obj().with("changes", Json::Arr(vec![change])));
}

fn definition_has(reply: &Json, expected: &str) -> bool {
    reply.get("uri").as_str() == Some(expected)
        || reply.as_array().iter().any(|loc| loc.get("uri").as_str() == Some(expected))
}

fn has_error(params: &Json) -> bool {
    params.get("diagnostics").as_array().iter().any(|d| d.get("severity").as_i64() == Some(1))
}

#[test]
fn generated_modules_resolve_refresh_when_replaced_and_disappear_when_removed() {
    let project = Project::new();
    let mut client = Client::new(&[project.root()]);
    let main_uri = client.open(&project.root().join("src/main.ct")).0;
    let diagnostics = client.diagnostics(&main_uri, |_| true);
    assert!(
        diagnostics.iter().any(|d| d.get("code").as_str() == Some("E0002")),
        "the missing generated module is reported: {diagnostics:?}"
    );

    // A completed build outside the editor is discovered by the bounded metadata probe without a watch event.
    let (src, key) = project.publish("debug", &[("generated.ct", "const ANSWER: i32 = 42\n")]);
    let source = fs::read_to_string(project.root().join("src/main.ct")).unwrap();
    let position = client.at(&main_uri, &source, "generated.ANSWER", 0, 10);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let definitions = client.call("textDocument/definition", position.clone());
        if definition_has(&definitions, &uri(&src.join("generated.ct"))) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "generated module never became visible: {}",
            definitions.to_text()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(
        client.diagnostics(&main_uri, |p| !has_error(p)).iter().all(|d| d.get("severity").as_i64() != Some(1)),
        "the generated module clears E0002"
    );

    // Replacing the output and its key refreshes the analyzed module when the build key is watched.
    project.publish("debug", &[("generated.ct", "const OTHER: i32 = 7\n")]);
    watched(&mut client, &key, 2);
    let diagnostics = client.diagnostics(&main_uri, has_error);
    assert!(!diagnostics.is_empty(), "the removed generated name is reported after the refresh");

    // Restoring the name clears the diagnostics again.
    project.publish("debug", &[("generated.ct", "const ANSWER: i32 = 42\n")]);
    watched(&mut client, &key, 2);
    let diagnostics = client.diagnostics(&main_uri, |p| !has_error(p));
    assert!(diagnostics.iter().all(|d| d.get("severity").as_i64() != Some(1)), "{diagnostics:?}");

    // Removing the build output and its key removes the generated module from the package.
    fs::remove_file(&key).unwrap();
    fs::remove_dir_all(src).unwrap();
    watched(&mut client, &key, 3);
    let diagnostics = client.diagnostics(&main_uri, has_error);
    assert!(
        diagnostics.iter().any(|d| d.get("code").as_str() == Some("E0002")),
        "the removed generated module is reported: {diagnostics:?}"
    );
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn invalid_debug_output_falls_back_to_release_and_debug_takes_over_when_rebuilt() {
    let project = Project::new();
    let (release_src, _) = project.publish("release", &[("generated.ct", "const ANSWER: i32 = 42\n")]);
    // A corrupt debug output (its key does not match the generated file) must not shadow the valid release build.
    let (debug_src, debug_key) = project.publish("debug", &[("generated.ct", "const ANSWER: i32 = 42\n")]);
    fs::write(debug_src.join("generated.ct"), "const ANSWER: str = \"corrupt\"\n").unwrap();

    let mut client = Client::new(&[project.root()]);
    let main_uri = client.open(&project.root().join("src/main.ct")).0;
    assert!(client.diagnostics(&main_uri, |_| true).iter().all(|d| d.get("severity").as_i64() != Some(1)));
    let source = fs::read_to_string(project.root().join("src/main.ct")).unwrap();
    let position = client.at(&main_uri, &source, "generated.ANSWER", 0, 10);
    let definitions = client.call("textDocument/definition", position.clone());
    let release_file = uri(&release_src.join("generated.ct"));
    assert!(
        definition_has(&definitions, &release_file),
        "the valid release output answers while debug is corrupt: {}",
        definitions.to_text()
    );

    // Rebuilding debug with a valid matching key is picked up by the editor's metadata probe.
    project.publish("debug", &[("generated.ct", "const ANSWER: i32 = 42\nconst EXTRA: i32 = 1\n")]);
    let debug_file = uri(&debug_src.join("generated.ct"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        let definitions = client.call("textDocument/definition", position.clone());
        if definition_has(&definitions, &debug_file) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the rebuilt debug output was never preferred: {}",
            definitions.to_text()
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(debug_key.is_file());
    assert_eq!(client.shutdown(), 0);
}
