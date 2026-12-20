//! Exercise the real language server using local snapshots, without preparing or running a foreign dependency.

mod common;

use carrot_lsp::json::Json;
use carrot_query::package::foreign_cache::{self, LOCK};
use carrot_sha256::hex;
use carrot_tir::target::Target;
use common::*;
use std::fs;
use std::path::{Path, PathBuf};

const BINDING: &str = "/// Adds two numbers, as declared by the upstream library.\npub fn add(value: i32, offset: i32): i32 {\n    value + offset\n}\n";
const MAIN: &str = "fn main() {}\n";
const EDIT: &str = "use foreign_math\n\nfn main() {\n    assert(foreign_math.add(2, 3) == 5)\n}\n";
const ORIGIN: &str =
    "// Upstream package types.\n/* 🥕 */ export function add(value: number, offset: number): number;\n";

struct Project(PathBuf);

impl Project {
    fn new(kind: &str) -> Self {
        let root = fresh_dir("foreign");
        fs::create_dir(root.join("src")).unwrap();
        fs::write(root.join("src/main.ct"), MAIN).unwrap();
        let package = if kind == "npm" { "foreign-math" } else { "foreign_math" };
        fs::write(
            root.join("carrot.toml"),
            format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[foreign.{kind}]\nforeign_math = {{ package = \"{package}\", version = \"1.0.0\" }}\n"),
        )
        .unwrap();
        Self(root)
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn publish(&self, target: &str, binding: &str) -> PathBuf {
        let index = foreign_cache::index_path(self.root(), target);
        let dir = index.parent().unwrap();
        let file = "foreign_math/verified/binding.ct";
        let origin = "foreign_math/verified/source.d.ts";
        fs::create_dir_all(dir.join("foreign_math/verified")).unwrap();
        fs::write(dir.join(file), binding).unwrap();
        fs::write(dir.join(origin), ORIGIN).unwrap();
        let lock = self.0.join(LOCK);
        if !lock.exists() {
            fs::write(&lock, "test lock for version one\n").unwrap();
        }
        let start = ORIGIN.lines().nth(1).unwrap().split_once("add").unwrap().0;
        let origins = Json::Arr(vec![
            Json::obj()
                .with("item", "add")
                .with("file", origin)
                .with("sha256", hex(ORIGIN.as_bytes()))
                .with("line", 2)
                .with("column", start.encode_utf16().count() + 1),
        ]);
        let module = Json::obj()
            .with("alias", "foreign_math")
            .with("file", file)
            .with("sha256", hex(binding.as_bytes()))
            .with("origins", origins);
        let body = Json::obj()
            .with("schema", foreign_cache::SCHEMA)
            .with("manifest_sha256", hex(&fs::read(self.0.join("carrot.toml")).unwrap()))
            .with("lock_sha256", hex(&fs::read(lock).unwrap()))
            .with("modules", Json::Arr(vec![module]));
        fs::write(&index, body.to_text()).unwrap();
        index
    }

    fn open(&self, client: &mut Client) -> String {
        let path = self.0.join("src/main.ct");
        client.open(&path).0
    }

    fn manifest(&self) -> String {
        uri(&self.0.join("carrot.toml"))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn watched(client: &mut Client, path: &Path) {
    let change = Json::obj().with("uri", uri(path)).with("type", 2);
    client.notify("workspace/didChangeWatchedFiles", Json::obj().with("changes", Json::Arr(vec![change])));
}

fn labels(reply: &Json) -> Vec<&str> {
    reply.get("items").as_array().iter().filter_map(|item| item.get("label").as_str()).collect()
}

fn doc(reply: &Json) -> &str {
    reply.at(&["contents", "value"]).as_str().unwrap_or_default()
}

#[test]
fn unsaved_imports_have_typed_completion_signature_docs_and_verified_definitions() {
    let project = Project::new("crates");
    let index = project.publish(Target::host().triple(), BINDING);
    let binding = index.with_file_name("foreign_math").join("verified/binding.ct");
    let source = binding.with_file_name("source.d.ts");
    let mut caps = default_caps();
    caps.set("general", Json::obj().with("positionEncodings", Json::Arr(vec![Json::from("utf-8")])));
    let mut client = Client::with(&[project.root()], caps, Json::Null);
    let uri = project.open(&mut client);
    client.diagnostics(&uri, |_| true);
    client.change(&uri, 2, EDIT);
    let diagnostics = client.diagnostics(&uri, |p| p.get("version").as_i64() == Some(2));
    assert!(
        diagnostics.iter().all(|d| d.get("severity").as_u32() != Some(1)),
        "verified bindings must also type-check: {diagnostics:?}"
    );

    let completion = client.call("textDocument/completion", client.at(&uri, EDIT, "foreign_math.add", 0, 13));
    assert!(labels(&completion).contains(&"add"), "{}", completion.to_text());
    let item = completion.get("items").as_array().iter().find(|i| i.get("label").as_str() == Some("add")).unwrap();
    let item_docs = item.at(&["documentation", "value"]).as_str().unwrap_or_default();
    assert!(item_docs.contains("upstream library"), "{}", item.to_text());

    let position = client.at(&uri, EDIT, "add(2", 0, 1);
    let hover = client.call("textDocument/hover", position.clone());
    assert!(doc(&hover).contains("value: i32") && doc(&hover).contains("upstream library"), "{}", hover.to_text());
    let help = client.call("textDocument/signatureHelp", client.at(&uri, EDIT, "add(2, 3", 0, 7));
    assert_eq!(help.get("activeParameter").as_u32(), Some(1), "{}", help.to_text());
    let signature = &help.get("signatures").as_array()[0];
    let label = signature.get("label").as_str().unwrap();
    assert!(label.contains("fn add(value: i32, offset: i32): i32"), "{label}");
    assert!(signature.at(&["documentation", "value"]).as_str().unwrap().contains("upstream library"));

    let result = client.call("textDocument/definition", position.clone());
    let locations = result.as_array();
    assert_eq!(locations.len(), 2, "{}", result.to_text());
    assert_eq!(locations[0].get("uri").as_str(), Some(common::uri(&binding).as_str()));
    assert_eq!(locations[1].get("uri").as_str(), Some(common::uri(&source).as_str()));
    assert_eq!(
        line_char(locations[1].at(&["range", "start"])),
        line_char(&client.pos(ORIGIN, "add(", 0, 0)),
        "upstream metadata is UTF-16, even when the editor uses UTF-8"
    );

    let mut rename = position.clone();
    rename.set("newName", "adjust");
    let rejected = client.request("textDocument/rename", rename);
    assert!(rejected.at(&["error", "message"]).as_str().unwrap().contains("generated"));

    // An open, unsaved generated file cannot replace the verified snapshot even after a package graph reload.
    let generated = client.open(&binding).0;
    client.change(&generated, 2, &BINDING.replace("i32", "bool"));
    watched(&mut client, &index);
    assert!(doc(&client.call("textDocument/hover", position.clone())).contains("value: i32"));

    // Navigation falls back to the generated declaration if the upstream source no longer matches the digest.
    fs::write(&source, ORIGIN.replace("add", "different")).unwrap();
    let result = client.call("textDocument/definition", position);
    assert_eq!(result.get("uri").as_str(), Some(common::uri(&binding).as_str()));
    let incomplete = EDIT.replace("add(2, 3)", "add(2, ");
    client.change(&uri, 3, &incomplete);
    let help = client.call("textDocument/signatureHelp", client.at(&uri, &incomplete, "add(2, ", 0, 7));
    assert_eq!(help.get("activeParameter").as_u32(), Some(1), "{}", help.to_text());
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn an_offline_cache_can_be_published_invalidated_and_restored_while_editing() {
    let project = Project::new("crates");
    let mut client = Client::new(&[project.root()]);
    let uri = project.open(&mut client);
    assert!(client.diagnostics(&uri, |_| true).is_empty());
    let manifest = project.manifest();
    let diagnostics = client.diagnostics(&manifest, |_| true);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].get("code").as_str(), Some("foreign-cache"));
    assert_eq!(line_char(diagnostics[0].at(&["range", "start"])).0, 5);
    assert!(diagnostics[0].get("message").as_str().unwrap().contains("carrot fetch"));
    client.change(&uri, 2, EDIT);
    let position = client.at(&uri, EDIT, "add(2", 0, 1);
    assert!(client.call("textDocument/definition", position.clone()).is_null());

    let index = project.publish(Target::host().triple(), BINDING);
    watched(&mut client, &index);
    assert!(!client.call("textDocument/definition", position.clone()).is_null());
    assert!(client.diagnostics(&manifest, |p| p.get("diagnostics").as_array().is_empty()).is_empty());

    let lock = project.root().join(LOCK);
    fs::write(&lock, "version two\n").unwrap();
    watched(&mut client, &lock);
    assert!(client.call("textDocument/definition", position.clone()).is_null());
    // An earlier "not prepared" publication can still be queued while the editor is refreshing.
    let diagnostics = client.diagnostics(&manifest, |p| {
        p.get("diagnostics").as_array().iter().any(|d| {
            d.get("code").as_str() == Some("foreign-cache")
                && d.get("message").as_str().is_some_and(|message| message.contains("stale"))
        })
    });
    assert_eq!(diagnostics.len(), 1);

    project.publish(Target::host().triple(), BINDING);
    watched(&mut client, &index);
    assert!(!client.call("textDocument/definition", position.clone()).is_null());
    let binding = index.with_file_name("foreign_math").join("verified/binding.ct");
    fs::write(&binding, BINDING.replace("add", "evil")).unwrap();
    watched(&mut client, &binding);
    assert!(client.call("textDocument/definition", position).is_null());
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn changing_target_uses_only_that_targets_modules() {
    let project = Project::new("npm");
    let host = Target::host();
    let browser = Target::parse("wasm32-browser").unwrap();
    project.publish(host.triple(), &BINDING.replace("upstream library", "native target"));
    project.publish(browser.triple(), &BINDING.replace("upstream library", "browser target"));
    fs::write(project.root().join("src/main.ct"), EDIT).unwrap();
    let mut client = Client::with(&[project.root()], default_caps(), Json::obj().with("target", "wasm32-browser"));
    let uri = project.open(&mut client);
    let position = client.at(&uri, EDIT, "add(2", 0, 1);
    assert!(doc(&client.call("textDocument/hover", position.clone())).contains("browser target"));
    client.notify(
        "workspace/didChangeConfiguration",
        Json::obj().with("settings", Json::obj().with("carrot", Json::obj().with("target", ""))),
    );
    assert!(doc(&client.call("textDocument/hover", position)).contains("native target"));
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn rust_placeholder_explains_a_trusted_build_instead_of_repeating_fetch() {
    let project = Project::new("crates");
    let host = Target::host();
    let index = project.publish(host.triple(), "// Generated declarations require a trusted native build.\n");
    let mut snapshot = Json::parse(&fs::read_to_string(&index).unwrap()).unwrap();
    let mut modules = snapshot.get("modules").as_array().to_vec();
    modules[0].set("note", "This Rust crate is pinned. Run a trusted native `carrot build` to generate bindings.");
    snapshot.set("modules", Json::Arr(modules));
    fs::write(&index, snapshot.to_text()).unwrap();

    let mut client = Client::new(&[project.root()]);
    project.open(&mut client);
    let diagnostics = client.diagnostics(&project.manifest(), |_| true);
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].get("code").as_str(), Some("foreign-deferred"));
    assert_eq!(line_char(diagnostics[0].at(&["range", "start"])).0, 5);
    let message = diagnostics[0].get("message").as_str().unwrap();
    assert!(message.contains("carrot build") && !message.contains("carrot fetch"), "{message}");

    project.publish(host.triple(), BINDING);
    watched(&mut client, &index);
    assert!(client.diagnostics(&project.manifest(), |p| p.get("diagnostics").as_array().is_empty()).is_empty());
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn an_unprepared_alias_does_not_suggest_unrelated_official_members() {
    // `json` is official and `fs` is prelude. Neither is the declared external module.
    for (alias, unrelated) in [("json", "from_str"), ("fs", "read")] {
        let project = Project::new("crates");
        let manifest = project.root().join("carrot.toml");
        let text = fs::read_to_string(&manifest).unwrap().replace("foreign_math", alias);
        fs::write(manifest, text).unwrap();
        let mut client = Client::new(&[project.root()]);
        let uri = project.open(&mut client);
        let source = format!("use {alias}\n\nfn main() {{\n    {alias}.\n}}\n");
        client.change(&uri, 2, &source);

        let import = client.call("textDocument/completion", client.at(&uri, &source, "use ", 0, 4));
        let choice = import.get("items").as_array().iter().find(|i| i.get("label").as_str() == Some(alias)).unwrap();
        assert_eq!(choice.get("detail").as_str(), Some("foreign dependency (bindings unavailable)"));
        let qualifier = format!("{alias}.");
        let members = client.call("textDocument/completion", client.at(&uri, &source, &qualifier, 0, qualifier.len()));
        assert!(!labels(&members).contains(&unrelated), "{}", members.to_text());
        assert_eq!(client.shutdown(), 0);
    }
}

#[test]
fn editor_formatting_and_refactoring_cannot_rewrite_verified_binding_files() {
    let project = Project::new("crates");
    let source = "pub fn add(value:i32,offset:i32):i32 { value+offset }\n";
    let index = project.publish(Target::host().triple(), source);
    let binding = index.with_file_name("foreign_math").join("verified/binding.ct");
    let mut client = Client::new(&[project.root()]);
    project.open(&mut client);
    let doc = client.open(&binding).0;
    let position = client.at(&doc, source, "fn add", 0, 3);
    let mut editing = position.clone();
    editing.set("range", carrot_lsp::text::range_json(0, 0, 0, 54));
    editing.set("ch", "}");
    for method in [
        "textDocument/formatting",
        "textDocument/rangeFormatting",
        "textDocument/onTypeFormatting",
        "textDocument/codeAction",
    ] {
        let reply = client.call(method, editing.clone());
        assert_eq!(reply, Json::Arr(Vec::new()), "{method}: {}", reply.to_text());
    }
    let completion = client.call("textDocument/completion", position.clone());
    assert!(labels(&completion).is_empty());
    let command = Json::obj().with("command", "carrot.changeSignature").with(
        "arguments",
        Json::Arr(vec![
            Json::obj()
                .with("uri", doc.as_str())
                .with("position", position.get("position").clone())
                .with("remove", Json::Arr(vec![Json::from("offset")])),
        ]),
    );
    let refused = client.request("workspace/executeCommand", command);
    assert!(refused.at(&["error", "message"]).as_str().unwrap_or("").contains("generated"), "{}", refused.to_text());
    let hover = client.call("textDocument/hover", position);
    assert!(hover.at(&["contents", "value"]).as_str().unwrap_or("").contains("fn add"));
    assert_eq!(fs::read_to_string(binding).unwrap(), source);
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn editor_requests_refresh_without_a_watched_files_notification() {
    let project = Project::new("crates");
    let manifest = project.root().join("carrot.toml");
    let requested = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, "[package]\nname = \"app\"\nversion = \"0.1.0\"\n").unwrap();
    let mut client = Client::with(&[project.root()], Json::obj(), Json::Null);
    let uri = project.open(&mut client);
    client.change(&uri, 2, EDIT);
    let position = client.at(&uri, EDIT, "add(2", 0, 1);
    assert!(client.call("textDocument/definition", position.clone()).is_null());

    // Terminal installs don't necessarily reach a client's watcher (target is commonly excluded).
    fs::write(&manifest, requested).unwrap();
    project.publish(Target::host().triple(), BINDING);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while client.call("textDocument/definition", position.clone()).is_null() {
        assert!(std::time::Instant::now() < until, "the new binding was never visible");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(doc(&client.call("textDocument/hover", position.clone())).contains("upstream library"));

    fs::write(project.root().join(LOCK), "invalidated outside editor").unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !client.call("textDocument/definition", position.clone()).is_null() {
        assert!(std::time::Instant::now() < until, "the stale binding was never removed");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn lazy_completion_docs_belong_to_the_original_package_response() {
    let a = Project::new("crates");
    let b = Project::new("crates");
    let host = Target::host();
    let first = a.publish(host.triple(), &BINDING.replace("upstream library", "first registry source"));
    b.publish(host.triple(), &BINDING.replace("upstream library", "second registry source"));
    let mut caps = default_caps();
    caps.set(
        "textDocument",
        Json::parse(r#"{"completion":{"completionItem":{"resolveSupport":{"properties":["documentation"]}}}}"#)
            .unwrap(),
    );
    let mut client = Client::with(&[a.root(), b.root()], caps, Json::Null);
    let first_uri = a.open(&mut client);
    let second_uri = b.open(&mut client);
    let item = |client: &mut Client, uri: &str| {
        client.change(uri, 2, EDIT);
        let completion = client.call("textDocument/completion", client.at(uri, EDIT, "foreign_math.add", 0, 13));
        completion.get("items").as_array().iter().find(|i| i.get("label").as_str() == Some("add")).unwrap().clone()
    };
    let first_choice = item(&mut client, &first_uri);
    let second_choice = item(&mut client, &second_uri);
    let resolve = |client: &mut Client, item: &Json| client.call("completionItem/resolve", item.clone());
    let resolved = resolve(&mut client, &first_choice);
    assert!(resolved.at(&["documentation", "value"]).as_str().unwrap_or("").contains("first registry source"));
    let resolved = resolve(&mut client, &second_choice);
    assert!(resolved.at(&["documentation", "value"]).as_str().unwrap_or("").contains("second registry source"));

    a.publish(host.triple(), &BINDING.replace("upstream library", "updated registry source"));
    watched(&mut client, &first);
    assert!(resolve(&mut client, &first_choice).get("documentation").is_null());
    assert!(
        resolve(&mut client, &second_choice)
            .at(&["documentation", "value"])
            .as_str()
            .unwrap_or("")
            .contains("second registry source")
    );
    assert_eq!(client.shutdown(), 0);
}

#[test]
fn generated_handle_methods_have_signatures_and_upstream_type_and_member_locations() {
    let project = Project::new("crates");
    let binding = concat!(
        "struct Counter { priv value: i32 }\n",
        "Counter {\n",
        "    fn new(value: i32): Counter { Counter { value } }\n",
        "    /// Advance the upstream counter by step.\n",
        "    fn increment(&mut self, step: i32): i32 {\n",
        "        self.value += step\n",
        "        self.value\n",
        "    }\n",
        "}\n",
    );
    let index = project.publish(Target::host().triple(), binding);
    let upstream = index.with_file_name("foreign_math").join("verified/counter.pyi");
    let declarations =
        "class Counter:\n    def __init__(self, value: int): ...\n    def increment(self, step: int) -> int: ...\n";
    fs::write(&upstream, declarations).unwrap();
    let mut snapshot = Json::parse(&fs::read_to_string(&index).unwrap()).unwrap();
    let mut modules = snapshot.get("modules").as_array().to_vec();
    let location = |name: &str, line: u32, column: u32| {
        Json::obj()
            .with("item", name)
            .with("line", line)
            .with("column", column)
            .with("file", "foreign_math/verified/counter.pyi")
            .with("sha256", hex(declarations.as_bytes()))
    };
    modules[0].set("origins", Json::Arr(vec![location("Counter", 1, 7), location("Counter.increment", 3, 9)]));
    snapshot.set("modules", Json::Arr(modules));
    fs::write(index, snapshot.to_text()).unwrap();

    let mut client = Client::new(&[project.root()]);
    let uri = project.open(&mut client);
    let text = concat!(
        "use foreign_math\n",
        "fn main() {\n",
        "    let mut counter = foreign_math.Counter.new(10)\n",
        "    assert_eq(counter.increment(2), 12)\n",
        "}\n",
    );
    client.change(&uri, 2, text);
    let diagnostics = client.diagnostics(&uri, |p| p.get("version").as_i64() == Some(2));
    assert!(diagnostics.iter().all(|d| d.get("severity").as_u32() != Some(1)), "{diagnostics:?}");
    let completion = client.call("textDocument/completion", client.at(&uri, text, "counter.increment", 0, 8));
    assert!(labels(&completion).contains(&"increment"), "{}", completion.to_text());
    let signature = client.call("textDocument/signatureHelp", client.at(&uri, text, "increment(", 0, 10));
    assert_eq!(signature.get("activeParameter").as_u32(), Some(1), "{}", signature.to_text());
    let sig = &signature.get("signatures").as_array()[0];
    assert!(sig.at(&["documentation", "value"]).as_str().unwrap_or("").contains("upstream counter"));
    let member = client.call("textDocument/definition", client.at(&uri, text, "increment(", 0, 1));
    let ty = client.call("textDocument/typeDefinition", client.at(&uri, text, "Counter.new", 0, 1));
    for (reply, expected) in [(member, (2, 8)), (ty, (0, 6))] {
        let definitions = reply.as_array();
        let loc = definitions
            .iter()
            .find(|loc| loc.get("uri").as_str() == Some(common::uri(&upstream).as_str()))
            .unwrap_or_else(|| panic!("no upstream location in {}", reply.to_text()));
        assert_eq!(line_char(loc.at(&["range", "start"])), expected);
    }
    assert_eq!(client.shutdown(), 0);
}
