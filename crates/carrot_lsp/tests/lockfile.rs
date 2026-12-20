//! `carrot.lock` changes on disk (issue #1818; `spec/lsp.md` LS4): a package graph follows its pins. The git
//! dependency's two versions are checkouts written straight into a private Carrot home, so no test runs git.

mod common;

use carrot_lsp::json::Json;
use carrot_query::lockfile::git_cache_key;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};

const URL: &str = "https://example.invalid/shapes.git";
const V1: &str = "1111111111111111111111111111111111111111";
const V2: &str = "2222222222222222222222222222222222222222";
const OLD: &str = "use shapes.old_area\n\nfn main() {\n    println(\"{old_area()}\")\n}\n";
const NEW: &str = "use shapes.new_area\n\nfn main() {\n    println(\"{new_area()}\")\n}\n";
const PLAIN: &str = "fn main() {\n    println(\"plain\")\n}\n";

/// A workspace whose members `app` and `tool` use `shapes`, and whose member `plain` does not. Version 1 of `shapes`
/// exports `old_area`, and version 2 exports `new_area`.
struct Project(PathBuf);

impl Project {
    fn new() -> Project {
        let project = Project(fresh_dir("lockfile"));
        for (commit, item) in [(V1, "old_area"), (V2, "new_area")] {
            let checkout = project.home().join("git/checkouts").join(git_cache_key(URL)).join(commit);
            package(&checkout, "shapes", "", "lib.ct", &format!("pub fn {item}(): i32 {{\n    1\n}}\n"));
        }
        fs::create_dir(project.root()).unwrap();
        fs::write(project.root().join("carrot.toml"), "[workspace]\nmembers = [\"app\", \"tool\", \"plain\"]\n")
            .unwrap();
        let shapes = format!("\n[dependencies]\nshapes = {{ git = \"{URL}\" }}\n");
        package(&project.root().join("app"), "app", &shapes, "main.ct", OLD);
        package(&project.root().join("tool"), "tool", &shapes, "main.ct", OLD);
        package(&project.root().join("plain"), "plain", "", "main.ct", PLAIN);
        project.lock(V1, "");
        project
    }

    fn home(&self) -> PathBuf {
        self.0.join("home")
    }

    fn root(&self) -> PathBuf {
        self.0.join("workspace")
    }

    fn lock(&self, commit: &str, extra: &str) {
        fs::write(self.root().join("carrot.lock"), lock_text(commit, extra)).unwrap();
    }

    fn client(&self) -> Client {
        Client::with_home(&[&self.root()], &self.home())
    }

    fn main(&self, member: &str) -> PathBuf {
        self.root().join(member).join("src/main.ct")
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn package(dir: &Path, name: &str, manifest: &str, file: &str, text: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("carrot.toml"), format!("[package]\nname = \"{name}\"\n{manifest}")).unwrap();
    fs::write(dir.join("src").join(file), text).unwrap();
}

fn lock_text(commit: &str, extra: &str) -> String {
    format!(
        "version = 1\n\n[[package]]\nname = \"shapes\"\ngit = \"{URL}\"\ncommit = \"{commit}\"\ndependencies = []\n{extra}"
    )
}

/// Reports changes of the lockfile in `dir`: 1 created, 2 changed, 3 deleted.
fn lock_changed(client: &mut Client, dir: &Path, kinds: &[u32]) {
    let uri = format!("{}/carrot.lock", uri(dir));
    let changes = kinds.iter().map(|kind| Json::obj().with("uri", uri.as_str()).with("type", *kind)).collect();
    client.notify("workspace/didChangeWatchedFiles", Json::obj().with("changes", Json::Arr(changes)));
}

fn errors(diagnostics: &[Json]) -> usize {
    diagnostics.iter().filter(|d| d.get("severity").as_u32() == Some(1)).count()
}

/// Opens `path` and edits it to `text`, so its database has run two analyses: one that was reloaded starts again at
/// zero, which is how the tests tell a reload.
fn open_twice_analyzed(client: &mut Client, path: &Path, text: &str) -> String {
    let (uri, _) = client.open(path);
    assert_eq!(errors(&client.diagnostics(&uri, |_| true)), 0);
    client.change(&uri, 2, text);
    client.diagnostics(&uri, |p| p.get("version").as_i64() == Some(2));
    uri
}

/// The analyses the database of `name` has run, after a request has analyzed `uri`.
fn analyses(client: &mut Client, name: &str, uri: &str) -> i64 {
    client.call("textDocument/hover", doc_position(uri));
    let status = client.call("carrot/status", Json::Null);
    let package = status.get("packages").as_array().iter().find(|p| p.get("name").as_str() == Some(name));
    package.unwrap_or_else(|| panic!("`{name}` is not loaded: {}", status.to_text())).get("analyses").as_i64().unwrap()
}

fn doc_position(uri: &str) -> Json {
    doc(uri).with("position", Json::obj().with("line", 0).with("character", 4))
}

#[test]
fn a_new_pin_reloads_only_the_members_that_use_it() {
    let project = Project::new();
    let mut client = project.client();
    let plain = open_twice_analyzed(&mut client, &project.main("plain"), &format!("{PLAIN}// edited\n"));
    let tool = open_twice_analyzed(&mut client, &project.main("tool"), &format!("{OLD}// edited\n"));
    // The buffer of `app` already uses version 2; the file on disk still uses version 1.
    let (app, _) = client.open(&project.main("app"));
    assert_eq!(errors(&client.diagnostics(&app, |_| true)), 0);
    client.change(&app, 2, NEW);
    assert!(errors(&client.diagnostics(&app, |p| p.get("version").as_i64() == Some(2))) > 0);

    // The same pins in another text, with a record no graph has: nothing is loaded again.
    project.lock(V1, "\n[[package]]\nname = \"unused\"\ndependencies = []\n");
    lock_changed(&mut client, &project.root(), &[2]);
    assert_eq!(analyses(&mut client, "plain", &plain), 2);
    assert_eq!(analyses(&mut client, "tool", &tool), 2);
    assert_eq!(analyses(&mut client, "app", &app), 2);

    // The new pin reaches both members that share the lockfile, with their unsaved texts, and not the third. The
    // replacement is reported as a deletion and a creation.
    client.inbox.clear();
    project.lock(V2, "");
    lock_changed(&mut client, &project.root(), &[3, 1]);
    let fixed = client.diagnostics(&app, |_| true);
    assert_eq!(errors(&fixed), 0, "{fixed:?}");
    assert!(errors(&client.diagnostics(&tool, |_| true)) > 0, "`tool` uses an item version 2 does not have");
    assert_eq!(analyses(&mut client, "app", &app), 1);
    assert_eq!(analyses(&mut client, "tool", &tool), 1);
    assert_eq!(analyses(&mut client, "plain", &plain), 2);

    // Navigation and completion read version 2.
    let definition = client.call("textDocument/definition", client.at(&app, NEW, "new_area()", 0, 1));
    assert!(definition.get("uri").as_str().unwrap_or_default().contains(V2), "{}", definition.to_text());
    let typing = NEW.replace("use shapes.new_area", "use shapes.");
    client.change(&app, 3, &typing);
    let completion = client.call("textDocument/completion", client.at(&app, &typing, "use shapes.", 0, 11));
    let labels: Vec<_> = completion.get("items").as_array().iter().map(|i| i.get("label").as_str().unwrap()).collect();
    assert_eq!(labels, ["new_area"]);

    let registration =
        client.server_requests.iter().find(|r| r.get("method").as_str() == Some("client/registerCapability"));
    assert!(registration.expect("a watcher registration").to_text().contains("**/carrot.lock"));
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn a_lockfile_can_be_deleted_broken_and_created_again() {
    let project = Project::new();
    let mut client = project.client();
    let plain = open_twice_analyzed(&mut client, &project.main("plain"), &format!("{PLAIN}// edited\n"));
    let (app, _) = client.open(&project.main("app"));
    assert_eq!(errors(&client.diagnostics(&app, |_| true)), 0);
    client.change(&app, 2, NEW);
    client.diagnostics(&app, |p| p.get("version").as_i64() == Some(2));
    // A package that stops loading clears its old diagnostics before it reports why.
    let reported = |p: &Json| !p.get("diagnostics").as_array().is_empty();
    let says = |diagnostics: &[Json], text: &str| {
        assert!(
            diagnostics.iter().any(|d| d.get("message").as_str().unwrap_or_default().contains(text)),
            "no `{text}` in {diagnostics:?}"
        );
    };

    // Without a lockfile the git dependency has no pin; a member with no pins is not touched.
    client.inbox.clear();
    fs::remove_file(project.root().join("carrot.lock")).unwrap();
    lock_changed(&mut client, &project.root(), &[3]);
    says(&client.diagnostics(&app, reported), "is not in carrot.lock");
    assert_eq!(analyses(&mut client, "plain", &plain), 2);

    // The package that did not load is tried again with the new file, and keeps the unsaved text.
    client.inbox.clear();
    project.lock(V2, "");
    lock_changed(&mut client, &project.root(), &[1]);
    let diags = client.diagnostics(&app, |_| true);
    assert_eq!(errors(&diags), 0, "{diags:?}");
    assert_eq!(analyses(&mut client, "plain", &plain), 2);

    // A merge left its markers, and then the conflict is resolved.
    client.inbox.clear();
    fs::write(project.root().join("carrot.lock"), format!("<<<<<<< ours\n{}", lock_text(V2, ""))).unwrap();
    lock_changed(&mut client, &project.root(), &[2]);
    says(&client.diagnostics(&app, reported), "merge conflict marker");
    // Flush anything else emitted while reloading the broken workspace and make sure `app` was not published twice.
    client.call("carrot/status", Json::Null);
    assert!(
        !client.inbox.iter().any(|m| {
            m.get("method").as_str() == Some("textDocument/publishDiagnostics")
                && m.at(&["params", "uri"]).as_str() == Some(app.as_str())
                && !m.at(&["params", "diagnostics"]).as_array().is_empty()
        }),
        "duplicate broken diagnostic for `app`: {:?}",
        client.inbox.iter().map(Json::to_text).collect::<Vec<_>>()
    );
    client.inbox.clear();
    project.lock(V2, "");
    lock_changed(&mut client, &project.root(), &[2]);
    let diags = client.diagnostics(&app, |_| true);
    assert_eq!(errors(&diags), 0, "{diags:?}");
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn a_dependencys_own_lockfile_does_not_count() {
    let project = Project::new();
    let outside = project.0.join("outside");
    package(&outside, "outside", "\n[dependencies]\napp = { path = \"../workspace/app\" }\n", "main.ct", PLAIN);
    fs::write(outside.join("carrot.lock"), lock_text(V1, "")).unwrap();
    let mut client = Client::with_home(&[&outside], &project.home());
    let uri = open_twice_analyzed(&mut client, &outside.join("src/main.ct"), &format!("{PLAIN}// edited\n"));

    project.lock(V2, "");
    lock_changed(&mut client, &project.root(), &[2]);
    assert_eq!(analyses(&mut client, "outside", &uri), 2);

    // Its own lockfile does, for a dependency of its dependency too.
    fs::write(outside.join("carrot.lock"), lock_text(V2, "")).unwrap();
    lock_changed(&mut client, &outside, &[2]);
    assert_eq!(analyses(&mut client, "outside", &uri), 1);
    assert_eq!(client.shutdown(), 0);
}
