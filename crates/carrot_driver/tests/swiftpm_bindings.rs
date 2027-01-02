//! Real SwiftPM native bindings: local path and versioned Git source packages,
//! locked/offline builds, tamper rejection, static types and ARC-owned handles.
#![cfg(target_os = "linux")]
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Project {
    fn carrot(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_carrot"))
            .args(args)
            .current_dir(&self.0)
            .env("CARROT_HOME", self.0.join("home"))
            .env_remove("CARROT_CONFIG")
            .env_remove("CARROT_TARGET_DIR")
            .output()
            .expect("run Carrot")
    }
}
fn ok(out: Output) -> Output {
    assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    out
}
fn git(path: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(path)
        .env("GIT_AUTHOR_NAME", "Swift Fixture")
        .env("GIT_AUTHOR_EMAIL", "fixture@example.invalid")
        .env("GIT_COMMITTER_NAME", "Swift Fixture")
        .env("GIT_COMMITTER_EMAIL", "fixture@example.invalid")
        .output()
        .unwrap();
    ok(out);
}
#[test]
fn swiftpm_path_and_git_bindings_build_offline() {
    if std::env::var_os("CARROT_SWIFT_TEST").is_none() {
        return;
    }
    let project = Project(std::env::temp_dir().join(format!("carrot-swiftpm-test-{}", std::process::id())));
    let root = &project.0;
    fs::create_dir(root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let fixture = root.join("fixture");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/swift");
    fs::create_dir_all(fixture.join("Sources/Fixture")).unwrap();
    fs::create_dir_all(fixture.join("LocalDep/Sources/LocalDep")).unwrap();
    for file in [
        "Package.swift",
        "Sources/Fixture/Fixture.swift",
        "LocalDep/Package.swift",
        "LocalDep/Sources/LocalDep/LocalDep.swift",
    ] {
        fs::copy(source.join("registry_fixture").join(file), fixture.join(file)).unwrap();
    }
    fs::copy(source.join("registry_fixture_program.ct"), root.join("src/main.ct")).unwrap();
    fs::write(
        root.join("carrot.toml"),
        "[package]\nname=\"interop\"\nversion=\"0.1.0\"\n[swift]\ntoolchain=\"6.4.4\"\n",
    )
    .unwrap();
    ok(project.carrot(&[
        "add",
        "fixture",
        "--foreign",
        "swiftpm",
        "--version",
        "path",
        "--foreign-option",
        "path=\"fixture\"",
        "--offline",
    ]));
    let index = carrot_query::package::foreign_cache::index_path(root, carrot_tir::target::Target::host().triple());
    let index_data = carrot_lsp::json::Json::parse_strict(&fs::read_to_string(&index).unwrap()).unwrap();
    let binding = index.parent().unwrap().join(index_data.get("modules").as_array()[0].get("file").as_str().unwrap());
    ok(project.carrot(&["fmt", "--check", binding.to_str().unwrap()]));
    ok(project.carrot(&["lint", binding.to_str().unwrap(), "--deny-warnings"]));
    let lock = fs::read(root.join("carrot.foreign.lock")).unwrap();
    assert!(String::from_utf8_lossy(&lock).contains("path#"));
    assert!(String::from_utf8_lossy(&lock).contains("localdep"));
    ok(project.carrot(&["check", "--locked", "--offline"]));
    for mode in [vec!["run", "--locked", "--offline"], vec!["run", "--release", "--locked", "--offline"]] {
        assert_eq!(String::from_utf8_lossy(&ok(project.carrot(&mode)).stdout).trim(), "typed Swift values: PASS");
        assert_eq!(fs::read(root.join("carrot.foreign.lock")).unwrap(), lock);
    }
    ok(project.carrot(&["test", "--locked", "--offline"]));
    ok(project.carrot(&["build", "--locked", "--offline", "--emit-deps", "resolved-deps.txt"]));
    let inputs = fs::read_to_string(root.join("resolved-deps.txt")).unwrap();
    assert!(inputs.contains("Fixture.swift") && inputs.contains("LocalDep.swift"), "{inputs}");
    let declaration = fs::read_to_string(root.join("carrot.toml")).unwrap();
    fs::write(root.join("carrot.toml"), declaration.replace("6.4.4", "6.4.3")).unwrap();
    let bad = project.carrot(&["check", "--offline"]);
    assert!(!bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains("toolchain mismatch"));
    fs::write(root.join("carrot.toml"), &declaration).unwrap();
    let bad = project.carrot(&["check", "--target", "wasm32-browser", "--offline"]);
    assert!(!bad.status.success() && String::from_utf8_lossy(&bad.stderr).contains("E0316"));
    let original = fs::read(fixture.join("Sources/Fixture/Fixture.swift")).unwrap();
    fs::write(fixture.join("Sources/Fixture/Fixture.swift"), b"public func other() {}\n").unwrap();
    let out = project.carrot(&["check", "--locked", "--offline"]);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("integrity"));
    fs::write(fixture.join("Sources/Fixture/Fixture.swift"), original).unwrap();
    // Same source, now as an actual local Git repository. The exact commit and
    // version are pinned and reused rather than trusting a moved branch/tag.
    git(&fixture, &["init", "--quiet"]);
    git(&fixture, &["add", "."]);
    git(&fixture, &["commit", "--quiet", "-m", "fixture"]);
    git(&fixture, &["tag", "v1.0.0"]);
    ok(project.carrot(&[
        "add",
        "fixture",
        "--foreign",
        "swiftpm",
        "--version",
        "=1.0.0",
        "--foreign-option",
        "url=\"fixture\"",
        "--offline",
    ]));
    let pin = fs::read(root.join("carrot.foreign.lock")).unwrap();
    assert!(String::from_utf8_lossy(&pin).contains("1.0.0@"));
    assert_eq!(
        String::from_utf8_lossy(&ok(project.carrot(&["run", "--locked", "--offline"])).stdout).trim(),
        "typed Swift values: PASS"
    );
    assert_eq!(fs::read(root.join("carrot.foreign.lock")).unwrap(), pin);
    // Pin a branch through a configured local mirror; then select the precise
    // revision explicitly and run both generated modules in one application.
    let commit = String::from_utf8(
        ok(Command::new("git").current_dir(&fixture).args(["rev-parse", "HEAD"]).output().unwrap()).stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    git(&fixture, &["branch", "fixture-branch"]);
    fs::create_dir(root.join(".carrot")).unwrap();
    fs::write(root.join(".carrot/config.toml"),"[source.\"https://example.invalid/fixture.git\"]\nreplace-with=\"fixture-mirror\"\n[source.fixture-mirror]\ngit=\"fixture\"\n").unwrap();
    for (requirement, expected) in [
        ("branch:fixture-branch".to_owned(), "branch:fixture-branch@".to_owned()),
        (format!("revision:{commit}"), format!("revision:{commit}@")),
    ] {
        ok(project.carrot(&[
            "add",
            "mirrored",
            "--foreign",
            "swiftpm",
            "--package",
            "fixture",
            "--version",
            &requirement,
            "--foreign-option",
            "url=\"https://example.invalid/fixture.git\"",
            "--offline",
        ]));
        let lock = fs::read_to_string(root.join("carrot.foreign.lock")).unwrap();
        assert!(lock.contains(&expected) && lock.contains(&commit));
    }
    let main = root.join("src/main.ct");
    let program = fs::read_to_string(&main).unwrap();
    fs::write(
        &main,
        format!(
            "use mirrored\n{}",
            program.replace(
                "println(\"typed Swift values: PASS\")",
                "assert_eq(mirrored.add(40, 2).unwrap(), 42)\n    println(\"typed Swift values: PASS\")"
            )
        ),
    )
    .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ok(project.carrot(&["run", "--locked", "--offline"])).stdout).trim(),
        "typed Swift values: PASS"
    );
    fs::write(&main, &program).unwrap();
    ok(project.carrot(&["remove", "mirrored", "--foreign", "swiftpm", "--offline"]));
    assert!(!fs::read_to_string(root.join("carrot.toml")).unwrap().contains("mirrored"));
    // Moving the local tag does not change an already verified locked graph.
    let fixture_source = fixture.join("Sources/Fixture/Fixture.swift");
    let previous = fs::read_to_string(&fixture_source).unwrap();
    fs::write(&fixture_source, previous.replace("a + b", "-1")).unwrap();
    git(&fixture, &["add", "."]);
    git(&fixture, &["commit", "--quiet", "-m", "change"]);
    git(&fixture, &["tag", "-f", "v1.0.0"]);
    assert_eq!(
        String::from_utf8_lossy(&ok(project.carrot(&["run", "--locked", "--offline"])).stdout).trim(),
        "typed Swift values: PASS"
    );
}

#[test]
fn swiftpm_refuses_executable_build_targets_without_publishing() {
    if std::env::var_os("CARROT_SWIFT_TEST").is_none() {
        return;
    }
    let project = Project(std::env::temp_dir().join(format!("carrot-swiftpm-policy-{}", std::process::id())));
    let root = &project.0;
    fs::create_dir(root).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let fixture = root.join("fixture");
    fs::create_dir_all(fixture.join("Sources/Fixture")).unwrap();
    fs::write(fixture.join("Sources/Fixture/Fixture.swift"), "public func value() -> Int32 { 42 }").unwrap();
    fs::write(root.join("src/main.ct"), "fn main() {}\n").unwrap();
    let manifest = "[package]\nname=\"interop\"\nversion=\"0.1.0\"\n[swift]\ntoolchain=\"6.4.4\"\n";
    fs::write(root.join("carrot.toml"), manifest).unwrap();
    for (target, word) in [
        (
            ".binaryTarget(name: \"Danger\", url: \"https://example.invalid/never-fetch.zip\", checksum: \"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\")",
            "binary",
        ),
        (".plugin(name: \"Danger\", capability: .buildTool())", "plugin"),
        (
            ".target(name: \"Danger\", swiftSettings: [.unsafeFlags([\"-load-plugin-executable\", \"/unsafe\"])])",
            "settings",
        ),
    ] {
        let source = format!(
            "// swift-tools-version: 6.0\nimport PackageDescription\nlet package = Package(name: \"Fixture\", products: [.library(name: \"Fixture\", targets: [\"Fixture\"])], targets: [.target(name: \"Fixture\"), {target}])\n"
        );
        fs::write(fixture.join("Package.swift"), source).unwrap();
        let out = project.carrot(&[
            "add",
            "fixture",
            "--foreign",
            "swiftpm",
            "--version",
            "path",
            "--foreign-option",
            "path=\"fixture\"",
            "--offline",
        ]);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(word),
            "expected policy refusal {word}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(fs::read_to_string(root.join("carrot.toml")).unwrap(), manifest);
        assert!(!root.join("carrot.foreign.lock").exists());
    }
}

#[path = "../../carrot_lsp/tests/common/mod.rs"]
mod common;

#[test]
fn swiftpm_editor_generates_local_bindings_without_a_manual_build() {
    if std::env::var_os("CARROT_SWIFT_TEST").is_none() {
        return;
    }
    use carrot_lsp::json::Json;
    use common::*;
    let project = Project(fresh_dir("swiftpm-editor"));
    let root = &project.0;
    fs::create_dir(root.join("src")).unwrap();
    let fixture = root.join("fixture");
    fs::create_dir_all(fixture.join("Sources/Fixture")).unwrap();
    fs::write(fixture.join("Package.swift"),"// swift-tools-version: 6.0\nimport PackageDescription\nlet package = Package(name: \"Fixture\", products: [.library(name: \"Fixture\", targets: [\"Fixture\"])], targets: [.target(name: \"Fixture\")])\n").unwrap();
    fs::write(fixture.join("Sources/Fixture/Fixture.swift"),"/// Adds an offset without consuming the caller's value.\npublic func add(value: Int32, offset: Int32) -> Int32 { value + offset }\n").unwrap();
    fs::write(root.join("src/main.ct"), "fn main() {}\n").unwrap();
    fs::write(root.join("carrot.toml"),"[package]\nname=\"interop\"\nversion=\"0.1.0\"\n[swift]\ntoolchain=\"6.4.4\"\n[swift.packages]\nfixture={path=\"fixture\",version=\"path\"}\n").unwrap();
    let mut client = Client::with_project_target(&[root]);
    let document = uri(&root.join("src/scratch.ct"));
    const EDIT: &str = "use fixture\nfn main() { fixture.add(3, 5).unwrap() }\n";
    client.notify(
        "textDocument/didOpen",
        Json::obj().with(
            "textDocument",
            Json::obj().with("uri", &document).with("languageId", "carrot").with("version", 1).with("text", EDIT),
        ),
    );
    let position = client.at(&document, EDIT, "fixture.add(", 0, "fixture.".len() + 1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        let hover = client.call("textDocument/hover", position.clone());
        if hover.at(&["contents", "value"]).as_str().is_some_and(|s| s.contains("Adds an offset")) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "SwiftPM bindings did not load: {hover:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let complete = client.call("textDocument/completion", position.clone());
    assert!(complete.get("items").as_array().iter().any(|i| i.get("label").as_str() == Some("add")), "{complete:?}");
    let signature = client.call("textDocument/signatureHelp", client.at(&document, EDIT, "add(3, ", 0, 7));
    assert_eq!(signature.get("activeParameter").as_u32(), Some(1));
    let label = signature.get("signatures").as_array()[0].get("label").as_str().unwrap();
    assert!(label.contains("value: i32") && label.contains("offset: i32"), "{label}");
    let mut params = position.clone();
    params.set("context", Json::obj().with("includeDeclaration", true));
    let references = client.call("textDocument/references", params);
    assert!(
        references.as_array().iter().any(|loc| loc.get("uri").as_str() == Some(document.as_str())),
        "{references:?}"
    );
    let locations = client.call("textDocument/definition", position);
    assert!(
        locations.as_array().iter().any(|loc| loc.get("uri").as_str().is_some_and(|s| s.ends_with("/Fixture.swift"))),
        "{locations:?}"
    );
    let index = carrot_query::package::foreign_cache::index_path(root, carrot_tir::target::Target::host().triple());
    let bytes = fs::read(&index).unwrap();
    assert!(!root.join("src/scratch.ct").exists());
    assert_eq!(fs::read(&index).unwrap(), bytes);
    let manifest = root.join("carrot.toml");
    let manifest_uri = uri(&manifest);
    let original = fs::read_to_string(&manifest).unwrap();
    let lock = root.join("carrot.foreign.lock");
    let pinned = fs::read(&lock).unwrap();
    let changed =
        || Json::obj().with("changes", Json::Arr(vec![Json::obj().with("uri", manifest_uri.as_str()).with("type", 2)]));
    fs::write(&manifest, original.replace("6.4.4", "6.4.3")).unwrap();
    client.notify("workspace/didChangeWatchedFiles", changed());
    let failures = client.diagnostics(&manifest_uri, |params| {
        params
            .get("diagnostics")
            .as_array()
            .iter()
            .any(|d| d.get("message").as_str().is_some_and(|s| s.contains("toolchain mismatch")))
    });
    assert!(!failures.is_empty());
    assert_eq!(fs::read(&lock).unwrap(), pinned);
    fs::write(&manifest, &original).unwrap();
    client.notify("workspace/didChangeWatchedFiles", changed());
    let position = client.at(&document, EDIT, "fixture.add(", 0, "fixture.".len() + 1);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let hover = client.call("textDocument/hover", position.clone());
        if hover.at(&["contents", "value"]).as_str().is_some_and(|s| s.contains("Adds an offset")) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "Swift binding did not reload: {hover:?}");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(fs::read(&lock).unwrap(), pinned);
    assert_eq!(client.shutdown(), 0);
}
