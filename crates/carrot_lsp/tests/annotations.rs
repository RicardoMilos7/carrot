//! Annotations in the editor (`spec/lsp.md`, LS12, LS13, LS18; `spec/reflection.md`, RFL16-RFL18): the names a
//! position can take under their `on`, `requires`, and `conflicts` rules, from the file, the package, and the official
//! packages with the `use` that brings one in; named arguments and their values; a declaration's head; signature help;
//! semantic tokens; and the quick fixes.

mod common;

use carrot_lsp::json::Json;
use common::*;
use std::path::PathBuf;

/// The default capabilities with `snippetSupport` on.
fn snippet_caps() -> Json {
    let mut caps = default_caps();
    let mut text_document = caps.get("textDocument").clone();
    let mut completion = text_document.get("completion").clone();
    let mut completion_item = completion.get("completionItem").clone();
    completion_item.set("snippetSupport", true);
    completion.set("completionItem", completion_item);
    text_document.set("completion", completion);
    caps.set("textDocument", text_document);
    caps
}

const MARKS: &str = "\
/// How a field is shown.
enum Style {
    Plain,
    Bold,
}

annotation Shown on field {
    label: str
    style: Style = Style.Plain
    wide: bool = false
}

annotation Boxed on struct
";

struct Session {
    client: Client,
    uri: String,
    text: String,
    version: i64,
    root: PathBuf,
}

/// A package whose `main.ct` is `main`, beside a `marks` module.
fn open(main: &str) -> Session {
    let root = fresh_dir("annotations");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("carrot.toml"), "[package]\nname = \"annotations\"\n").unwrap();
    std::fs::write(root.join("src/marks.ct"), MARKS).unwrap();
    std::fs::write(root.join("src/main.ct"), main).unwrap();
    let mut client = Client::with(&[&root], snippet_caps(), Json::Null);
    let (uri, text) = client.open(&root.join("src/main.ct"));
    Session { client, uri, text, version: 1, root }
}

impl Session {
    fn edit(&mut self, text: &str) {
        self.version += 1;
        self.client.change(&self.uri, self.version, text);
        self.text = text.to_string();
    }

    /// The completion items right after the first `needle`.
    fn complete(&mut self, needle: &str) -> Vec<Json> {
        let params = self.client.at(&self.uri, &self.text, needle, 0, needle.len());
        self.client.call("textDocument/completion", params).get("items").as_array().to_vec()
    }

    fn done(self) {
        assert_eq!(self.client.shutdown(), 0);
        let _ = std::fs::remove_dir_all(self.root);
    }
}

fn labels(items: &[Json]) -> Vec<&str> {
    items.iter().map(|i| i.get("label").as_str().unwrap()).collect()
}

fn item<'a>(items: &'a [Json], label: &str) -> &'a Json {
    items
        .iter()
        .find(|i| i.get("label").as_str() == Some(label))
        .unwrap_or_else(|| panic!("`{label}` missing: {:?}", labels(items)))
}

fn imports(item: &Json) -> String {
    item.get("additionalTextEdits").as_array().iter().map(|e| e.get("newText").as_str().unwrap()).collect()
}

const RULES: &str = "\
annotation Column on field
annotation Key on field requires Column
annotation Ignored on field conflicts Column
annotation Table on struct

struct Row {
    #[|]
    id: u32
}

fn main() {}
";

/// `RULES` with `list` in place of the `|`.
fn rules(list: &str) -> String {
    RULES.replace('|', list)
}

#[test]
fn names_follow_the_on_requires_and_conflicts_rules() {
    let mut s = open(&rules(""));
    let all = s.complete("    #[");
    let names = labels(&all);
    assert!(["Column", "Key", "Ignored", "Shown"].iter().all(|n| names.contains(n)), "{names:?}");
    assert!(!names.contains(&"Table") && !names.contains(&"Boxed"), "a struct's annotation on a field: {names:?}");
    // One that requires another comes with it, after those that need nothing.
    let key = item(&all, "Key");
    assert_eq!(key.get("insertText").as_str(), Some("Key, Column"), "{}", key.to_text());
    assert!(key.get("sortText").as_str() > item(&all, "Column").get("sortText").as_str());
    // Written already: it and what conflicts with it are gone, in this list and in the ones beside it.
    s.edit(&rules("Column, "));
    let after = s.complete("#[Column, ");
    assert!(!labels(&after).contains(&"Column") && !labels(&after).contains(&"Ignored"), "{:?}", labels(&after));
    assert_eq!(item(&after, "Key").get("insertText"), &Json::Null);
    s.edit(&rules("]\n    #[Ignored"));
    let other = s.complete("    #[");
    assert!(!labels(&other).contains(&"Column") && !labels(&other).contains(&"Key"), "{:?}", labels(&other));
    // What a written one requires comes first.
    s.edit(&rules("Key, "));
    let required = s.complete("#[Key, ");
    assert_eq!(labels(&required)[0], "Column", "{:?}", labels(&required));
    assert!(item(&required, "Column").get("detail").as_str().unwrap().contains("required by `Key`"));
    // Above the struct, its own annotations.
    s.edit(&rules("").replace("struct Row", "#[\nstruct Row"));
    let top = s.complete("\n#[");
    assert!(labels(&top).contains(&"Table") && !labels(&top).contains(&"Column"), "{:?}", labels(&top));
    s.done();
}

#[test]
fn annotations_of_other_modules_and_official_packages_bring_their_use() {
    let mut s = open("struct Row {\n    #[]\n    id: u32\n}\n\nfn main() {}\n");
    let items = s.complete("    #[");
    // A module of the package: the `use`, and an argument for each required field.
    let shown = item(&items, "Shown");
    assert_eq!(imports(shown), "use marks.Shown\n\n", "{}", shown.to_text());
    assert_eq!(shown.get("insertText").as_str(), Some("Shown(label: \"${1}\")"));
    // An official package nothing has loaded.
    let arg = item(&items, "Arg");
    assert_eq!(imports(arg), "use args.Arg\n\n", "{}", arg.to_text());
    assert!(!labels(&items).contains(&"Command"), "`Command` is not written on a field");
    // `Command` is a struct and an annotation of `args`: the annotation is offered above a struct.
    s.edit("#[]\nstruct Row {\n    id: u32\n}\n\nfn main() {}\n");
    let top = s.complete("#[");
    assert_eq!(imports(item(&top, "Command")), "use args.Command\n\n");
    assert_eq!(imports(item(&top, "Boxed")), "use marks.Boxed\n\n");
    // Imported: offered by its name alone, and not among the values.
    s.edit("use args.Arg\n\nstruct Row {\n    #[]\n    id: u32\n}\n\nfn main() {\n    A\n}\n");
    assert_eq!(imports(item(&s.complete("    #["), "Arg")), "");
    let values = s.complete("    A");
    assert!(!values.iter().any(|i| i.get("label").as_str() == Some("Arg")), "{:?}", labels(&values));
    s.done();
}

#[test]
fn arguments_and_their_values_complete() {
    let main = "use marks.Shown\n\nstruct Row {\n    #[Shown()]\n    id: u32\n}\n\nfn main() {}\n";
    let mut s = open(main);
    let fields = s.complete("#[Shown(");
    assert_eq!(labels(&fields), ["label", "style", "wide"]);
    assert_eq!(item(&fields, "label").get("insertText").as_str(), Some("label: \"${1}\""));
    s.edit(&main.replace("Shown()", "Shown(wide: )"));
    let flags = s.complete("wide: ");
    assert!(["true", "false"].iter().all(|n| labels(&flags).contains(n)), "{:?}", labels(&flags));
    s.edit(&main.replace("Shown()", "Shown(label: \"a\", style: )"));
    let styles = s.complete("style: ");
    assert!(["Style.Plain", "Style.Bold"].iter().all(|n| labels(&styles).contains(n)), "{:?}", labels(&styles));
    assert_eq!(imports(item(&styles, "Style.Bold")), "use marks.Style\n");
    // A leading dot expects the field's type.
    s.edit(&main.replace("Shown()", "Shown(label: \"a\", style: .)"));
    let leading = s.complete("style: .");
    assert!(labels(&leading).contains(&"Bold"), "{:?}", labels(&leading));
    // An official annotation's fields, before anything imports it.
    s.edit("struct Row {\n    #[Arg()]\n    id: u32\n}\n\nfn main() {}\n");
    let official = s.complete("#[Arg(");
    assert!(["short", "long", "help"].iter().all(|n| labels(&official).contains(n)), "{:?}", labels(&official));
    assert_eq!(imports(item(&official, "help")), "use args.Arg\n\n");
    // Signature help, at the argument named.
    s.edit(&main.replace("Shown()", "Shown(wide: true)"));
    let params = s.client.at(&s.uri, &s.text, "wide: true", 0, 7);
    let help = s.client.call("textDocument/signatureHelp", params);
    assert_eq!(
        help.get("signatures").as_array()[0].get("label").as_str(),
        Some("Shown(label: str, style: Style = Style.Plain, wide: bool = false)")
    );
    assert_eq!(help.get("activeParameter").as_i64(), Some(2));
    s.done();
}

#[test]
fn a_declaration_head_and_a_query_complete() {
    let mut s = open("annotation Column on field\nannotation Key \n\nfn main() {}\n");
    let clauses = s.complete("annotation Key ");
    assert_eq!(labels(&clauses), ["conflicts", "on", "requires"]);
    s.edit("annotation Column on field\nannotation Key on field, \n\nfn main() {}\n");
    let targets = s.complete("on field, ");
    assert!(labels(&targets).contains(&"variant") && !labels(&targets).contains(&"field"), "{:?}", labels(&targets));
    s.edit("annotation Column on field\nannotation Key requires \n\nfn main() {}\n");
    let rules = s.complete("requires ");
    assert!(labels(&rules).contains(&"Column") && !labels(&rules).contains(&"Key"), "{:?}", labels(&rules));
    assert_eq!(imports(item(&rules, "Shown")), "use marks.Shown\n\n");
    s.edit("annotation Column on field\n\nstruct Row {\n    id: u32\n}\n\nfn main() {\n    Row.has<\n}\n");
    let query = s.complete("Row.has<");
    assert!(labels(&query).contains(&"Column") && !labels(&query).contains(&"Row"), "{:?}", labels(&query));
    // `annotation` is offered where an item starts.
    s.edit("ann\n\nfn main() {}\n");
    assert!(labels(&s.complete("ann")).contains(&"annotation"));
    s.done();
}

#[test]
fn interop_markers_complete_with_an_import_from_each_official_package() {
    let mut s = open("#[]\nfn exported(): i32 { 42 }\nfn main() {}\n");
    let completions = s.complete("#[");
    for lang in ["python", "javascript", "csharp", "swift", "kotlin"] {
        assert_eq!(imports(item(&completions, lang)), format!("use {lang}.{{{lang}}}\n\n"));
    }
    s.edit("use python.{python}\n\n#[]\nfn exported(): i32 { 42 }\nfn main() {}\n");
    assert_eq!(imports(item(&s.complete("#["), "python")), "");
    s.done();
}

#[test]
fn quick_fixes_import_an_annotation_and_add_a_requirement() {
    let unimported = "struct Row {\n    #[Shown(label: \"a\")]\n    id: u32\n}\n\nfn main() {}\n";
    let unmet = "annotation Column on field\nannotation Key on field requires Column\n\nstruct Row {\n    #[Key]\n    id: u32\n}\n\nfn main() {}\n";
    let cases = [
        (unimported, "import `marks.Shown`", "use marks.Shown\n\nstruct Row"),
        (unmet, "add `Column`", "#[Column, Key]"),
    ];
    for (text, title, expected) in cases {
        let mut s = open(text);
        let uri = s.uri.clone();
        let diagnostics = s.client.diagnostics(&uri, |p| !p.get("diagnostics").as_array().is_empty());
        let range = diagnostics[0].get("range").clone();
        let params = doc(&uri)
            .with("range", range)
            .with("context", Json::obj().with("diagnostics", Json::Arr(diagnostics.clone())));
        let actions = s.client.call("textDocument/codeAction", params);
        let action = actions
            .as_array()
            .iter()
            .find(|a| a.get("title").as_str() == Some(title))
            .unwrap_or_else(|| panic!("no `{title}`: {}", actions.to_text()));
        let edits = action.at(&["edit", "changes", &uri]).as_array();
        let applied = apply(&s.text, edits, s.client.encoding);
        assert!(applied.contains(expected), "{applied}");
        s.edit(&applied);
        s.client.diagnostics(&uri, |p| p.get("diagnostics").as_array().is_empty());
        s.done();
    }
}

/// `Type.` offers the associated functions of the interfaces the type declares, defaults included, whatever annotations
/// stand above the declaration; a value offers only the methods that take `self`.
#[test]
fn a_type_completes_the_associated_functions_of_its_interfaces() {
    let main = "use args.{Args, Command, Positional}

#[Command(name: \"candelario\")]
struct Cli: Args, Deserialize {
    #[
        Positional(default: \"one\", required: true, help: \"Number of the program, e.g: one\"),
    ] day: String,
}

fn main() {
    let args = Cli.
}
";
    let mut s = open(main);
    let items = s.complete("= Cli.");
    let names = labels(&items);
    assert!(
        ["command", "parse_env", "parse_args", "try_parse", "deserialize"].iter().all(|n| names.contains(n)),
        "{names:?}"
    );
    s.edit(&main.replace("let args = Cli.", "let args = Cli.parse_env()\n    args."));
    let items = s.complete("    args.");
    let names = labels(&items);
    assert!(names.contains(&"day") && !names.contains(&"parse_env"), "{names:?}");
    s.done();
}

/// Declarations an annotation's fields can name, in the `marks` module of `open`.
const PAGES: &str = "\
/// What a page shows.
interface App {
    fn total(self): i32
}

annotation Page on struct {
    model: struct impl App
    init: Option<fn(): i32> = Option.None
    other: type = i32
}

/// Counts.
struct Counter {}

Counter: App {
    fn total(self): i32 { 0 }
}

struct Plain {}

enum Msg { Add }

/// Where counting starts.
fn initial(): i32 { 1 }

fn other(n: i32): i32 { n }
";

fn open_pages(main: &str) -> Session {
    let mut s = open(main);
    let marks = s.root.join("src/marks.ct");
    std::fs::write(&marks, PAGES).unwrap();
    let (uri, _) = s.client.open(&marks);
    s.client.change(&uri, 2, PAGES);
    s
}

#[test]
fn a_field_that_takes_a_declaration_completes_what_meets_it() {
    let main = "use marks.Page\n\n#[Page(model: )]\nstruct Home {}\n\nfn main() {}\n";
    let mut s = open_pages(main);
    let models = s.complete("model: ");
    let names = labels(&models);
    assert_eq!(names[0], "Counter", "{names:?}");
    assert!(names.contains(&"Plain") && !names.contains(&"Msg") && !names.contains(&"initial"), "{names:?}");
    assert_eq!(imports(item(&models, "Counter")), "use marks.Counter\n");
    s.edit(&main.replace("model: ", "model: Counter, init: "));
    let functions = s.complete("init: ");
    let names = labels(&functions);
    assert!(names.contains(&"initial") && names.contains(&"Option.None"), "{names:?}");
    assert!(!names.contains(&"other") && !names.contains(&"main"), "{names:?}");
    // The function is named, not called.
    assert_eq!(item(&functions, "initial").get("insertText").as_str(), Some("initial"));
    s.edit(&main.replace("model: ", "model: Counter, other: "));
    let others = s.complete("other: ");
    assert!(["Msg", "Counter", "i32"].iter().all(|n| labels(&others).contains(n)), "{:?}", labels(&others));
    // By position.
    s.edit(&main.replace("model: ", ""));
    let positional = s.complete("#[Page(");
    assert!(["Counter", "model", "init"].iter().all(|n| labels(&positional).contains(n)), "{:?}", labels(&positional));
    // The field types that take a declaration, only inside an `annotation`.
    s.edit("annotation Page {\n    model: \n}\n\nfn main() {}\n");
    let types = s.complete("model: ");
    assert!(["type", "struct", "enum", "fn"].iter().all(|n| labels(&types).contains(n)), "{:?}", labels(&types));
    s.edit("struct Page {\n    model: \n}\n\nfn main() {}\n");
    let types = s.complete("model: ");
    assert!(!labels(&types).contains(&"struct"), "{:?}", labels(&types));
    s.done();
}

#[test]
fn a_reference_in_an_annotation_hovers_and_goes_to_its_declaration() {
    let main = "use marks\nuse marks.{Counter, Page, initial}\n\n#[Page(Counter, init: initial, other: marks.Msg)]\nstruct Home {}\n\nfn main() {}\n";
    let mut s = open_pages(main);
    for (needle, at, declared, shown) in [
        ("(Counter,", 1, "struct Counter", "Counts."),
        ("init: initial", 6, "fn initial", "Where counting starts."),
        ("marks.Msg)", 6, "enum Msg", "enum Msg"),
    ] {
        let params = s.client.at(&s.uri, &s.text, needle, 0, at + 1);
        let hover = s.client.call("textDocument/hover", params.clone());
        assert!(format!("{hover:?}").contains(shown), "{needle}: {hover:?}");
        let found = s.client.call("textDocument/definition", params);
        let found = found.as_array().first().cloned().unwrap_or(found);
        let uri = found.get("uri").as_str().or_else(|| found.get("targetUri").as_str()).unwrap_or("").to_string();
        assert!(uri.ends_with("/src/marks.ct"), "{needle}: {found:?}");
        let line = ["range", "targetSelectionRange"]
            .iter()
            .find_map(|r| found.get(r).get("start").get("line").as_i64())
            .unwrap() as usize;
        assert!(PAGES.lines().nth(line).unwrap().starts_with(declared), "{needle}: line {line}");
    }
    s.done();
}

/// An annotation whose constraints have arguments, alternatives, and another field in them.
const MODELS: &str = "\
interface App<M> {
    fn update(self, message: M): i32
    fn start(): Self
}

interface Named {
    fn title(): String
}

annotation Component on struct {
    message: type
    model: struct impl App<message>
    init: fn(i32): i32
    owner: Option<type impl Named> = Option.None
    size: type = i32
}

enum Msg { Add }

enum Other { Stop }

/// Counts.
struct Counter { count: i32 }

Counter: App<Msg> {
    fn update(self, message: Msg): i32 { self.count }
    fn start(): Counter { Counter { count: 0 } }
}

Counter: Named {
    fn title(): String { \"counter\".to_string() }
}

struct Clock {}

Clock: App<Other> {
    fn update(self, message: Other): i32 { 1 }
    fn start(): Clock { Clock {} }
}

struct Bare {}

fn same<T>(value: T): T { value }

fn made<T>(n: i32): i32 { n }

fn pair<T>(a: T, b: T): T { a }

#[Component(message: Msg, model: Counter, init: same<i32>)]
struct Home {}

";

fn models(rest: &str) -> String {
    format!("{MODELS}{rest}")
}

#[test]
fn the_type_a_field_holds_completes() {
    let body =
        |line: &str| models(&format!("fn main() {{\n    let c = Home.get<Component>().unwrap()\n    {line}\n}}\n"));
    let mut s = open(&body("let m = c.model."));
    let reference = s.complete("let m = c.model.");
    assert_eq!(labels(&reference)[0], "Type", "{:?}", labels(&reference));
    assert!(["name", "kind"].iter().all(|n| labels(&reference).contains(n)), "{:?}", labels(&reference));
    // The members of the type the annotation names, where a value is written and where a type is.
    s.edit(&body("let m = c.model.Type."));
    let members = s.complete("c.model.Type.");
    let names = labels(&members);
    assert!(["start", "title", "fields"].iter().all(|n| names.contains(n)), "{names:?}");
    assert!(!names.contains(&"update"), "{names:?}");
    s.edit(&body("let m = c.message.Type."));
    let variants = s.complete("c.message.Type.");
    assert!(labels(&variants).contains(&"Add") && !labels(&variants).contains(&"Stop"), "{:?}", labels(&variants));
    s.edit(&body("let m: c.model."));
    assert!(labels(&s.complete("let m: c.model.")).contains(&"Type"));
    // An optional field has `Option`'s members too, and a function field has no type.
    s.edit(&body("c.owner."));
    let owner = s.complete("    c.owner.");
    assert!(["Type", "is_some"].iter().all(|n| labels(&owner).contains(n)), "{:?}", labels(&owner));
    s.edit(&body("c.init."));
    assert!(!labels(&s.complete("    c.init.")).contains(&"Type"));
    // A default.
    s.edit(&body("c.size.Type."));
    assert!(labels(&s.complete("c.size.Type.")).contains(&"size"));
    // Of a type parameter only the constraint is known.
    s.edit(&models("fn run<C>() {\n    let c = C.get<Component>().unwrap()\n    c.model.Type.\n}\n\nfn main() {}\n"));
    let bound = s.complete("c.model.Type.");
    assert!(labels(&bound).contains(&"start") && !labels(&bound).contains(&"title"), "{:?}", labels(&bound));
    s.done();
}

#[test]
fn the_type_a_field_holds_hovers_and_goes_to_its_declaration() {
    let main = models(
        "fn run<C>() {\n    let g = C.get<Component>().unwrap()\n    println(g.model.Type.name)\n}\n\nfn main() {\n    let c = Home.get<Component>().unwrap()\n    let m = c.model.Type.start()\n    println(c.size.Type.name)\n    run<Home>()\n}\n",
    );
    let mut s = open(&main);
    let hover = |s: &mut Session, needle: &str, delta: usize| {
        let params = s.client.at(&s.uri, &s.text, needle, 0, delta);
        s.client.call("textDocument/hover", params).to_text()
    };
    let model = hover(&mut s, "c.model.Type.start", 9);
    assert!(model.contains("struct Counter") && model.contains("Counts."), "{model}");
    let start = hover(&mut s, "c.model.Type.start", 14);
    assert!(start.contains("fn start(): Counter"), "{start}");
    let size = hover(&mut s, "c.size.Type.name", 8);
    assert!(size.contains("i32"), "{size}");
    let generic = hover(&mut s, "g.model.Type.name", 9);
    assert!(generic.contains("struct impl App<message>"), "{generic}");
    let params = s.client.at(&s.uri, &s.text, "c.model.Type.start", 0, 9);
    let found = s.client.call("textDocument/definition", params.clone());
    let line = found.get("range").get("start").get("line").as_i64().unwrap() as usize;
    assert!(s.text.lines().nth(line).unwrap().starts_with("struct Counter"), "{found:?}");
    // `Type` does not spell the name, so it cannot be renamed there.
    let refused = s.client.request("textDocument/prepareRename", params);
    assert!(refused.to_text().contains("`Type` stands for `Counter`"), "{}", refused.to_text());
    s.done();
}

#[test]
fn a_constraint_completes_interfaces_and_other_fields() {
    let field =
        |ty: &str| models(&format!("annotation Extra {{\n    first: type\n    second: {ty}\n}}\n\nfn main() {{}}\n"));
    let mut s = open(&field("struct "));
    assert_eq!(labels(&s.complete("second: struct ")), ["impl"]);
    for ty in
        ["struct impl ", "struct impl Named + ", "type impl Named | ", "type impl App<first> + ", "Option<type impl "]
    {
        s.edit(&field(ty));
        let found = s.complete(&format!("second: {ty}"));
        let names = labels(&found);
        assert!(names.contains(&"App") && names.contains(&"Named"), "{ty}: {names:?}");
        assert!(!names.contains(&"Counter"), "{ty}: {names:?}");
    }
    s.edit(&field("struct impl App<"));
    let args = s.complete("second: struct impl App<");
    let names = labels(&args);
    assert!(["first", "Msg"].iter().all(|n| names.contains(n)) && !names.contains(&"second"), "{names:?}");
    s.done();
}

#[test]
fn interface_arguments_and_generic_functions_are_matched() {
    let used = |args: &str| models(&format!("#[Component({args})]\nstruct Page {{}}\n\nfn main() {{}}\n"));
    let sort = |items: &[Json], label: &str| item(items, label).get("sortText").as_str().unwrap()[..1].to_string();
    let mut s = open(&used("message: Other, model: "));
    let found = s.complete("message: Other, model: ");
    assert_eq!(labels(&found)[0], "Clock", "{:?}", labels(&found));
    assert!(sort(&found, "Clock") < sort(&found, "Counter"), "{:?}", labels(&found));
    s.edit(&used("message: Msg, model: "));
    let found = s.complete("message: Msg, model: ");
    assert!(sort(&found, "Counter") < sort(&found, "Clock"), "{:?}", labels(&found));
    // The message is not written yet: both are an `App`, and `Bare` is not.
    s.edit(&used("model: "));
    let found = s.complete("#[Component(model: ");
    assert_eq!(sort(&found, "Counter"), sort(&found, "Clock"));
    assert!(sort(&found, "Clock") < sort(&found, "Bare"));
    // A generic function comes with the type arguments that give it the signature.
    s.edit(&used("message: Msg, model: Counter, init: "));
    let functions = s.complete("message: Msg, model: Counter, init: ");
    assert_eq!(item(&functions, "same").get("insertText").as_str(), Some("same<i32>"));
    assert_eq!(item(&functions, "made").get("insertText").as_str(), Some("made<${1:T}>"));
    assert!(!labels(&functions).contains(&"pair"), "{:?}", labels(&functions));
    s.done();
}

#[test]
fn references_and_rename_reach_annotation_arguments() {
    let main = models("fn main() {\n    let c = Home.get<Component>().unwrap()\n    println(c.message.name)\n}\n");
    let mut s = open(&main);
    let uri = s.uri.clone();
    let clean = |p: &Json| p.get("diagnostics").as_array().iter().all(|d| d.get("severity").as_i64() != Some(1));
    s.client.diagnostics(&uri, clean);
    for (needle, delta, new, expected) in [
        ("struct Counter", 8, "Tally", ["model: Tally", "Tally: App<Msg>"]),
        ("fn same", 4, "keep", ["fn keep<T>", "init: keep<i32>"]),
        ("model: Counter", 8, "Tally", ["struct Tally", "model: Tally"]),
        // A field's name also stands in another field's constraint.
        ("    message: type", 5, "event", ["impl App<event>", "Component(event: Msg"]),
    ] {
        let params = s.client.at(&uri, &main, needle, 0, delta);
        let references = s.client.call(
            "textDocument/references",
            params.clone().with("context", Json::obj().with("includeDeclaration", true)),
        );
        let edit = s.client.call("textDocument/rename", params.with("newName", new));
        let edits = edit.at(&["changes", &uri]).as_array();
        assert_eq!(edits.len(), references.as_array().len(), "{needle}");
        let renamed = apply(&main, edits, s.client.encoding);
        assert!(expected.iter().all(|e| renamed.contains(e)), "{needle}: {renamed}");
        // The renamed program still checks.
        s.edit(&renamed);
        s.client.diagnostics(&uri, clean);
        s.edit(&main);
    }
    s.done();
}

#[test]
fn an_unmet_constraint_is_a_diagnostic_at_the_argument() {
    let bad = "#[Component(message: Msg, model: Clock, init: same<i32>)]\nstruct Page {}\n\nfn main() {}\n";
    let mut s = open(&models(bad));
    let uri = s.uri.clone();
    let found = s.client.diagnostics(&uri, |p| !p.get("diagnostics").as_array().is_empty());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].get("code").as_str(), Some("E0141"), "{found:?}");
    assert_eq!(slice(&s.text, found[0].get("range"), s.client.encoding), "Clock");
    s.done();
}
