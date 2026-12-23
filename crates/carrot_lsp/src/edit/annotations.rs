//! Annotations in the editor (`spec/lsp.md`, LS12; `spec/reflection.md`, RFL16-RFL18): the annotations a position
//! can take, from the file, its imports, the package, the standard library, the dependencies, and the official
//! packages, with the `use` that brings one in; their named arguments and values; the lists of an `annotation`
//! declaration's head; signature help; and the quick fixes for a missing import or requirement. Read from the tokens
//! and the declarations, so everything holds while the file does not parse.

use super::carried::short_name;
use super::{
    Block, Completions, Imports, open_blocks, parameter_list, shadows, type_interfaces, use_at, with_required,
};
use crate::index::{AnnotationMeta, AnnotationPos, FileIndex, Item, Kind, Tk, annotation_pos};
use crate::json::Json;
use crate::nav::{Resolver, base_type};
use crate::official::OfficialIndex;
use std::collections::HashMap;

/// The positions an `on` list names (RFL16).
const TARGETS: [&str; 6] = ["struct", "enum", "field", "variant", "fn", "interface"];

/// The field types that take a declaration (RFL20).
pub(super) const DECLARATION_TYPES: [(&str, &str); 4] = [
    ("type", "the field takes a type"),
    ("struct", "the field takes a struct"),
    ("enum", "the field takes an enum"),
    ("fn", "the field takes a function of this signature"),
];

/// Whether token `end` is inside the body of an `annotation` declaration.
pub(super) fn in_declaration(text: &str, ix: &FileIndex, end: usize) -> bool {
    let Some(&(brace, _)) = open_blocks(text, ix, end).first() else { return false };
    let head = ix.tokens[..brace].iter().rev().take_while(|t| !matches!(t.kind, Tk::RBrace | Tk::LBrace));
    let line = |lo: u32| text[..lo as usize].rsplit('\n').next().unwrap_or("").trim();
    head.into_iter().any(|t| matches!(&t.kind, Tk::Ident(w) if w == "annotation") && matches!(line(t.lo), "" | "priv"))
}

/// A position after the first word of a field type that takes a type (RFL21).
#[derive(Clone, Copy)]
pub(super) enum Constraint {
    /// After `type`, `struct`, or `enum`: `impl` may follow.
    Start,
    /// After `impl`, `+`, or `|`: an interface.
    Interface,
    /// In an interface's `<...>`: a type, or another type field.
    Argument,
}

/// The [`Constraint`] position of the word at byte `start`, after the tokens before `end`.
pub(super) fn constraint_position(text: &str, ix: &FileIndex, end: usize, start: usize) -> Option<Constraint> {
    let last = ix.tokens.get(end.checked_sub(1)?)?;
    if !in_declaration(text, ix, end) {
        return None;
    }
    if matches!(last.kind, Tk::Keyword("type" | "struct" | "enum")) {
        let begins = end >= 2 && matches!(ix.tokens[end - 2].kind, Tk::Colon | Tk::Lt);
        let same_line = !text.get(last.hi as usize..start)?.contains('\n');
        return (begins && same_line).then_some(Constraint::Start);
    }
    let mut closed = 0i32;
    let mut open = 0;
    for t in ix.tokens[..end].iter().rev() {
        match t.kind {
            Tk::Gt => closed += 1,
            Tk::Lt if closed > 0 => closed -= 1,
            Tk::Lt => open += 1,
            Tk::Keyword("impl") => break,
            Tk::Ident(_) | Tk::Dot | Tk::Comma | Tk::Other => {}
            _ => return None,
        }
    }
    let written = text.get(last.lo as usize..last.hi as usize)?;
    match written {
        "impl" | "+" | "|" if open == 0 => Some(Constraint::Interface),
        "<" | "," if open > 0 => Some(Constraint::Argument),
        _ => None,
    }
}

/// The type fields of the `annotation` declaration around token `end`, but not the one being written.
pub(super) fn sibling_fields(text: &str, ix: &FileIndex, end: usize) -> Vec<String> {
    let Some(&(brace, _)) = open_blocks(text, ix, end).first() else { return Vec::new() };
    let close = ix.tokens[end..].iter().position(|t| t.kind == Tk::RBrace).map_or(ix.tokens.len(), |n| end + n);
    let mut fields: Vec<(usize, String)> = Vec::new();
    for i in brace + 1..close.saturating_sub(2) {
        if let Some(name) = ix.tokens[i].ident()
            && ix.tokens[i + 1].kind == Tk::Colon
            && matches!(ix.tokens[i + 2].kind, Tk::Keyword("type" | "struct" | "enum"))
        {
            fields.push((i, name.to_string()));
        }
    }
    let own = fields.iter().rposition(|(i, _)| *i < end);
    fields.into_iter().enumerate().filter(|(n, _)| Some(*n) != own).map(|(_, (_, name))| name).collect()
}

/// The words of an `annotation` declaration's head.
const CLAUSES: [(&str, &str); 3] = [
    ("on", "the declarations it may be written on"),
    ("requires", "annotations every declaration carrying it must carry too"),
    ("conflicts", "annotations it cannot appear with"),
];

/// An annotation a file can write: by its name already, or after the `use` in `import`.
#[derive(Clone)]
pub(crate) struct Candidate {
    pub item: Item,
    pub import: Option<String>,
    /// The package that declares it (`std` for the standard library), where its `requires` names are looked up.
    origin: String,
    /// How near it is: this file, an import, this package, the standard library or a dependency, an official package
    /// that is not loaded.
    rank: u8,
}

impl Candidate {
    fn meta(&self) -> AnnotationMeta {
        self.item.annotation.as_deref().cloned().unwrap_or_default()
    }
}

fn is_annotation(item: &Item) -> bool {
    item.kind == Kind::Annotation && item.parent.is_none()
}

fn origin_of(r: &Resolver, file: &str) -> String {
    if file.starts_with("<std>/") {
        return "std".to_string();
    }
    r.p.package_of(file).map(|k| r.p.packages[k].name.clone()).unwrap_or_default()
}

/// The annotation `name` that module `module`, reached from package `from`, declares or re-exports.
fn exported(
    r: &mut Resolver,
    official: &OfficialIndex,
    from: usize,
    module: &[String],
    name: &str,
    depth: u8,
) -> Option<(Item, String)> {
    if let [package] = module
        && let Some(api) = official.get(package)
        && !shadows(r.p, official, from, package)
    {
        let item = api.items.iter().find(|i| is_annotation(i) && i.name == name)?;
        return Some((item.clone(), package.clone()));
    }
    let file = r.p.module_file(from, module)?;
    let ix = r.index(&file)?;
    if let Some(item) = ix.items.iter().find(|i| is_annotation(i) && i.name == name) {
        return Some((item.clone(), origin_of(r, &file)));
    }
    let package = r.p.package_of(&file)?;
    if depth == 0 {
        return None;
    }
    for u in ix.uses.iter().filter(|u| !u.is_priv) {
        let path: Vec<String> = u.path.iter().map(|(s, _)| s.clone()).collect();
        let target = if u.items.iter().any(|(n, _)| n == name) {
            path
        } else if u.items.is_empty() && u.alias.is_none() && path.last().is_some_and(|s| s == name) {
            path[..path.len() - 1].to_vec()
        } else {
            continue;
        };
        if let Some(found) = exported(r, official, package, &target, name, depth - 1) {
            return Some(found);
        }
    }
    None
}

/// A dotted import would select the module when an annotation shares its name.
fn annotation_import(module: &str, name: &str) -> String {
    if module.rsplit('.').next() == Some(name) { format!("{module}.{{{name}}}") } else { format!("{module}.{name}") }
}

/// The `use` path that names the public item `item` of `file` from package `from`.
fn import_path(r: &mut Resolver, official: &OfficialIndex, from: usize, file: &str, item: &Item) -> Option<String> {
    let (module, package) = r.p.modules.iter().find(|m| m.path == file).map(|m| (m.module.clone(), m.package))?;
    let mut segments = Vec::new();
    if file.starts_with("<std>/") {
        segments.push("std".to_string());
    } else if package != from {
        if item.is_priv {
            return None;
        }
        let dependency = r.p.packages[package].name.clone();
        // The dependency's root, when it re-exports the name.
        let root = [dependency.clone()];
        if let Some(root_file) = r.p.module_file(from, &root)
            && (root_file == file
                || r.index(&root_file)
                    .is_some_and(|ix| ix.uses.iter().any(|u| u.items.iter().any(|(n, _)| *n == item.name))))
        {
            return Some(annotation_import(&dependency, &item.name));
        }
        if official.get(&dependency).is_some() {
            return None;
        }
        segments.push(dependency);
    }
    segments.extend(module);
    (r.p.module_file(from, &segments).as_deref() == Some(file))
        .then(|| annotation_import(&segments.join("."), &item.name))
}

/// Every annotation the file at `path` can name, nearest first. A name the file already has is not offered from
/// elsewhere.
pub(crate) fn candidates(r: &mut Resolver, official: &OfficialIndex, path: &str, ix: &FileIndex) -> Vec<Candidate> {
    let Some(current) = r.p.package_of(path) else { return Vec::new() };
    let mut out: Vec<Candidate> = Vec::new();
    let own = origin_of(r, path);
    for item in ix.items.iter().filter(|i| is_annotation(i)) {
        out.push(Candidate { item: item.clone(), import: None, origin: own.clone(), rank: 0 });
    }
    for u in &ix.uses {
        let segments: Vec<String> = u.path.iter().map(|(s, _)| s.clone()).collect();
        let imported: Vec<(Vec<String>, String, String)> = if u.items.is_empty() {
            let Some((last, module)) = segments.split_last() else { continue };
            let local = u.alias.as_ref().map_or_else(|| last.clone(), |(a, _)| a.clone());
            vec![(module.to_vec(), last.clone(), local)]
        } else {
            u.items.iter().map(|(n, _)| (segments.clone(), n.clone(), n.clone())).collect()
        };
        for (module, name, local) in imported {
            if let Some((mut item, origin)) = exported(r, official, current, &module, &name, 4) {
                item.name = local;
                out.push(Candidate { item, import: None, origin, rank: 1 });
            }
        }
    }
    let visible: Vec<String> = out.iter().map(|c| c.item.name.clone()).collect();
    let mut seen: Vec<String> = Vec::new();
    let mut add = |out: &mut Vec<Candidate>, c: Candidate| {
        let Some(import) = &c.import else { return };
        if !visible.contains(&c.item.name) && !seen.contains(import) {
            seen.push(import.clone());
            out.push(c);
        }
    };
    let all = r.all_items();
    for (file, item) in all.iter().filter(|(file, i)| file != path && is_annotation(i)) {
        let Some(package) = r.p.package_of(file) else { continue };
        if package != current && item.is_priv {
            continue;
        }
        let Some(import) = import_path(r, official, current, file, item) else { continue };
        let origin = origin_of(r, file);
        // A loaded official package is offered below, as an unloaded one is.
        if package != current && official.get(&origin).is_some() && !shadows(r.p, official, current, &origin) {
            continue;
        }
        let rank = if package == current && !file.starts_with("<std>/") { 2 } else { 3 };
        add(&mut out, Candidate { item: item.clone(), import: Some(import), origin, rank });
    }
    for (package, api) in official.packages() {
        if shadows(r.p, official, current, package) {
            continue;
        }
        for item in api.items.iter().filter(|i| is_annotation(i)) {
            let import = Some(annotation_import(package, &item.name));
            add(&mut out, Candidate { item: item.clone(), import, origin: package.to_string(), rank: 4 });
        }
    }
    out.sort_by(|a, b| (a.rank, &a.item.name).cmp(&(b.rank, &b.item.name)));
    out
}

/// The annotation `name` as `from`'s package means it, or else the nearest of that name.
fn named<'a>(all: &'a [Candidate], from: &str, name: &str) -> Option<&'a Candidate> {
    all.iter().filter(|c| c.item.name == name).min_by_key(|c| (c.origin != from, c.rank))
}

// ---- the position -----------------------------------------------------------------------------------------------

/// What the `#[...]` list at a position is written on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    On(&'static str),
    /// A top-level declaration not written yet.
    Item,
    /// A position that takes no annotation.
    Nowhere,
}

impl Target {
    fn allows(self, meta: &AnnotationMeta) -> bool {
        let on = |t: &str| meta.targets.is_empty() || meta.targets.iter().any(|m| m == t);
        match self {
            Target::On(t) => on(t),
            Target::Item => ["struct", "enum", "fn", "interface"].into_iter().any(on),
            Target::Nowhere => false,
        }
    }
}

/// What the list whose `#` is token `hash` annotates: the member of the struct or enum around it, or the declaration
/// after it.
fn target(text: &str, ix: &FileIndex, hash: usize) -> Target {
    let blocks = open_blocks(text, ix, hash);
    match blocks.last() {
        None => {
            for t in &ix.tokens[hash..] {
                match &t.kind {
                    Tk::Keyword("struct") => return Target::On("struct"),
                    Tk::Keyword("enum" | "error") => return Target::On("enum"),
                    Tk::Keyword("fn") => return Target::On("fn"),
                    Tk::Keyword("interface") => return Target::On("interface"),
                    Tk::Keyword("const" | "type" | "use" | "impl" | "extern") => return Target::Nowhere,
                    _ => {}
                }
            }
            Target::Item
        }
        Some((_, Block::Declaration)) => {
            let top = blocks[0].0;
            let head = ix.tokens[..top].iter().rev().find_map(|t| match &t.kind {
                Tk::Keyword(word @ ("struct" | "enum")) => Some(*word),
                Tk::Ident(word) if word == "annotation" => Some("annotation"),
                _ => None,
            });
            match head {
                Some("struct") => Target::On("field"),
                Some("enum") if blocks.len() == 1 => Target::On("variant"),
                Some("enum") => Target::On("field"),
                _ => Target::Nowhere,
            }
        }
        Some(_) => Target::Nowhere,
    }
}

/// The `#` of the annotation list that is open at token `end`.
pub(super) fn list_start(ix: &FileIndex, end: usize) -> Option<usize> {
    let mut depth = 0i32;
    for i in (1..end).rev() {
        match ix.tokens[i].kind {
            Tk::RBracket => depth += 1,
            Tk::LBracket if depth > 0 => depth -= 1,
            Tk::LBracket => return (ix.tokens[i - 1].kind == Tk::Hash).then_some(i - 1),
            _ => {}
        }
    }
    None
}

/// The names written in the list whose `#` is token `hash` (but not the word at byte `start`, being completed), and
/// its `]`, if it is closed.
fn entries(ix: &FileIndex, hash: usize, start: usize) -> (Vec<String>, Option<usize>) {
    let mut names = Vec::new();
    let mut depth = 0i32;
    for i in hash + 2..ix.tokens.len() {
        let t = &ix.tokens[i];
        match &t.kind {
            Tk::LParen | Tk::LBracket | Tk::LBrace => depth += 1,
            Tk::RBracket if depth == 0 => return (names, Some(i)),
            Tk::RParen | Tk::RBracket | Tk::RBrace => depth -= 1,
            Tk::Hash | Tk::Keyword(_) if depth <= 0 => break,
            Tk::Ident(name) if depth == 0 && t.lo as usize != start => {
                let begins = i == hash + 2 || ix.tokens[i - 1].kind == Tk::Comma;
                let ends = ix.tokens.get(i + 1).is_none_or(|n| matches!(n.kind, Tk::Comma | Tk::RBracket | Tk::LParen));
                if begins && ends {
                    names.push(name.clone());
                }
            }
            _ => {}
        }
    }
    (names, None)
}

/// The annotations already on the declaration the list at `hash` annotates: its own entries and those of the lists
/// right before and after it.
fn present(ix: &FileIndex, hash: usize, start: usize) -> Vec<String> {
    let (mut names, mut close) = entries(ix, hash, start);
    while let Some(c) = close
        && ix.tokens.get(c + 1).is_some_and(|t| t.kind == Tk::Hash)
        && ix.tokens.get(c + 2).is_some_and(|t| t.kind == Tk::LBracket)
    {
        let (more, next) = entries(ix, c + 1, start);
        names.extend(more);
        close = next;
    }
    let mut at = hash;
    while at > 0 && ix.tokens[at - 1].kind == Tk::RBracket {
        let Some(previous) = list_start(ix, at - 1) else { break };
        names.extend(entries(ix, previous, start).0);
        at = previous;
    }
    names
}

/// `#[Name(field: ` before token `end`: the annotation and the field whose value is written there.
pub(super) fn value_position(ix: &FileIndex, end: usize) -> Option<(String, String)> {
    if end < 2 || ix.tokens[end - 1].kind != Tk::Colon {
        return None;
    }
    let field = ix.tokens[end - 2].ident()?.to_string();
    match annotation_pos(&ix.tokens, end - 2)? {
        AnnotationPos::Arg { owner, .. } => Some((owner, field)),
        AnnotationPos::Name => None,
    }
}

/// Whether the tokens before `end` are `x.has<`, `x.get<`, or `x.get_all<`, and whether it reads values (RFL18).
pub(super) fn query_position(ix: &FileIndex, end: usize) -> Option<bool> {
    if end < 3 || ix.tokens[end - 1].kind != Tk::Lt || ix.tokens[end - 3].kind != Tk::Dot {
        return None;
    }
    match ix.tokens[end - 2].ident()? {
        "has" => Some(false),
        "get" | "get_all" => Some(true),
        _ => None,
    }
}

/// A position in an `annotation` declaration's head.
pub(super) enum Head {
    /// After `annotation`: the new name.
    Name,
    /// In the `on` list, with the positions it names already.
    Targets(Vec<String>),
    /// In a `requires` or `conflicts` list, with the declaration's name and the names its rules list already.
    Rules { own: String, listed: Vec<String> },
    /// Where the next clause may start, with those written.
    Clause(Vec<String>),
}

pub(super) fn head_position(text: &str, ix: &FileIndex, end: usize, start: usize) -> Option<Head> {
    let mut at = end;
    // A head is one line; only a list's comma carries it to the next.
    let mut next = start;
    loop {
        at = at.checked_sub(1)?;
        let t = &ix.tokens[at];
        if t.kind != Tk::Comma && text.get(t.hi as usize..next).is_none_or(|gap| gap.contains('\n')) {
            return None;
        }
        next = t.lo as usize;
        match &t.kind {
            Tk::Ident(word) if word == "annotation" => break,
            Tk::Ident(_) | Tk::Comma | Tk::Keyword("struct" | "enum" | "fn" | "interface") => {}
            _ => return None,
        }
    }
    let line = text[..ix.tokens[at].lo as usize].rsplit('\n').next().unwrap_or("").trim();
    if !(line.is_empty() || line == "priv") {
        return None;
    }
    if at + 1 == end {
        return Some(Head::Name);
    }
    let own = ix.tokens[at + 1].ident()?.to_string();
    let mut clauses: Vec<String> = Vec::new();
    let mut targets = Vec::new();
    let mut listed = Vec::new();
    for t in &ix.tokens[at + 2..end] {
        let word = match &t.kind {
            Tk::Ident(word) => word.as_str(),
            Tk::Keyword(word) => word,
            _ => continue,
        };
        if CLAUSES.iter().any(|(c, _)| *c == word) {
            clauses.push(word.to_string());
        } else if clauses.last().is_some_and(|c| c == "on") {
            targets.push(word.to_string());
        } else {
            listed.push(word.to_string());
        }
    }
    let last = &ix.tokens[end - 1];
    let in_list = last.kind == Tk::Comma || last.ident().is_some_and(|w| CLAUSES.iter().any(|(c, _)| *c == w));
    Some(match clauses.last().map(String::as_str) {
        Some("on") if in_list => Head::Targets(targets),
        Some(_) if in_list => Head::Rules { own, listed },
        _ => Head::Clause(clauses),
    })
}

// ---- completion -------------------------------------------------------------------------------------------------

/// One completion request's place among annotations.
pub(super) struct Place<'a> {
    pub path: &'a str,
    pub text: &'a str,
    pub ix: &'a FileIndex,
    /// The byte the completed word starts at, and the tokens before it.
    pub start: usize,
    pub end: usize,
    /// A `(` follows the word already.
    pub paren_follows: bool,
    pub colon_follows: bool,
    pub imports: &'a Imports,
}

/// The `additionalTextEdits` that add a `use` for each of `paths`, as one insertion.
fn import_edits(imports: &Imports, paths: &[String]) -> Option<Json> {
    let (first, rest) = paths.split_first()?;
    let mut edit = imports.edit(first);
    if !rest.is_empty() {
        let mut lines: String = paths.iter().map(|p| format!("use {p}\n")).collect();
        if imports.place.blank_after {
            lines.push('\n');
        }
        edit.set("newText", lines);
    }
    Some(Json::Arr(vec![edit]))
}

fn entry(out: &mut Completions, c: &Candidate, detail: String, sort: String) -> Json {
    let label = c.item.name.as_str();
    let mut json = Json::obj().with("label", label).with("kind", 8).with("detail", detail).with("sortText", sort);
    if let Some(docs) = &c.item.docs {
        out.document(&mut json, label, docs);
    }
    json
}

fn detail_of(c: &Candidate) -> String {
    match &c.import {
        Some(import) => format!("{} (use {import})", c.item.detail),
        None => c.item.detail.clone(),
    }
}

/// A field's type and default as its detail spells them (`help: str = ""`, `name: str (required)`).
pub(super) fn field_parts(detail: &str) -> (&str, Option<&str>) {
    let detail = detail.strip_suffix(" (required)").unwrap_or(detail);
    let rest = detail.split_once(':').map_or("", |(_, rest)| rest);
    match rest.split_once(" = ") {
        Some((ty, default)) => (ty.trim(), Some(default.trim())),
        None => (rest.trim(), None),
    }
}

/// The snippet's tab stop for a value of type `ty`.
fn stop(ty: &str, next: &mut u32) -> String {
    *next += 1;
    if ty == "str" { format!("\"${{{next}}}\"") } else { format!("${{{next}}}") }
}

/// An annotation as inserted: with a tab stop for each argument it requires.
fn written(c: &Candidate, next: &mut u32) -> String {
    let meta = c.meta();
    let required: Vec<&Item> = meta.fields.iter().filter(|f| f.detail.ends_with(" (required)")).collect();
    if required.is_empty() {
        return c.item.name.clone();
    }
    let args: Vec<String> = required
        .iter()
        .map(|f| {
            let value = stop(field_parts(&f.detail).0, next);
            // A single-field annotation takes its argument by position (RFL17).
            if meta.fields.len() == 1 { value } else { format!("{}: {value}", f.name) }
        })
        .collect();
    format!("{}({})", c.item.name, args.join(", "))
}

fn clash(a: &Candidate, b: &Candidate) -> bool {
    a.meta().conflicts.contains(&b.item.name) || b.meta().conflicts.contains(&a.item.name)
}

/// The annotations `c` requires, transitively, that `have` lacks. `None` when one of them cannot be added.
fn missing<'a>(all: &'a [Candidate], c: &Candidate, have: &[&Candidate], target: Target) -> Option<Vec<&'a Candidate>> {
    let mut out: Vec<&Candidate> = Vec::new();
    let mut queue: Vec<(String, String)> = c.meta().requires.into_iter().map(|n| (c.origin.clone(), n)).collect();
    while let Some((origin, name)) = queue.pop() {
        if name == c.item.name || have.iter().chain(out.iter()).any(|h| h.item.name == name) {
            continue;
        }
        let required = named(all, &origin, &name)?;
        if !target.allows(&required.meta())
            || clash(c, required)
            || have.iter().chain(out.iter()).any(|h| clash(h, required))
        {
            return None;
        }
        queue.extend(required.meta().requires.into_iter().map(|n| (required.origin.clone(), n)));
        out.push(required);
    }
    Some(out)
}

/// Inside `#[`: the annotations the declaration can still take. One its `on` list excludes, one written already, and
/// one that conflicts with those are left out. One that a written annotation requires comes first; one that requires
/// others is inserted with them, after those that need nothing.
pub(super) fn names(r: &mut Resolver, official: &OfficialIndex, place: &Place<'_>, out: &mut Completions) {
    let Some(hash) = list_start(place.ix, place.end) else { return };
    let target = target(place.text, place.ix, hash);
    let all = candidates(r, official, place.path, place.ix);
    let written_names = present(place.ix, hash, place.start);
    let own = origin_of(r, place.path);
    let have: Vec<&Candidate> = written_names.iter().filter_map(|n| named(&all, &own, n)).collect();
    for c in &all {
        if written_names.contains(&c.item.name) || !target.allows(&c.meta()) || have.iter().any(|h| clash(h, c)) {
            continue;
        }
        let Some(needs) = missing(&all, c, &have, target) else { continue };
        let required_by: Vec<String> = have
            .iter()
            .filter(|h| h.meta().requires.contains(&c.item.name))
            .map(|h| format!("`{}`", h.item.name))
            .collect();
        let mut detail = detail_of(c);
        let group = if !required_by.is_empty() {
            detail.push_str(&format!(" (required by {})", required_by.join(", ")));
            0
        } else if needs.is_empty() {
            1
        } else {
            let list: Vec<String> = needs.iter().map(|n| format!("`{}`", n.item.name)).collect();
            detail.push_str(&format!(" (adds {})", list.join(", ")));
            2
        };
        let mut json = entry(out, c, detail, format!("{group}{}{}", c.rank, c.item.name));
        let mut paths: Vec<String> = c.import.iter().cloned().collect();
        if !place.paren_follows {
            let mut next = 0;
            let parts: Vec<String> = std::iter::once(c)
                .chain(needs.iter().copied())
                .map(|a| if out.snippets { written(a, &mut next) } else { a.item.name.clone() })
                .collect();
            paths.extend(needs.iter().filter_map(|n| n.import.clone()));
            let insert = parts.join(", ");
            if insert != c.item.name {
                json.set("insertText", insert);
                if next > 0 {
                    json.set("insertTextFormat", 2);
                }
            }
        }
        if let Some(edits) = import_edits(place.imports, &paths) {
            json.set("additionalTextEdits", edits);
        }
        out.items.push(json);
    }
}

/// `x.has<`, `x.get<`, and a `requires` or `conflicts` list: any annotation but those in `skip`.
pub(super) fn references(
    r: &mut Resolver,
    official: &OfficialIndex,
    place: &Place<'_>,
    skip: &[String],
    out: &mut Completions,
) {
    for c in candidates(r, official, place.path, place.ix) {
        if skip.contains(&c.item.name) {
            continue;
        }
        let mut json = entry(out, &c, detail_of(&c), format!("0{}{}", c.rank, c.item.name));
        if let Some(edits) = import_edits(place.imports, c.import.as_slice()) {
            json.set("additionalTextEdits", edits);
        }
        out.items.push(json);
    }
}

/// The positions of an annotation's head: the `on` list's, the rules' annotations, or the next clause.
pub(super) fn head(r: &mut Resolver, official: &OfficialIndex, place: &Place<'_>, head: &Head, out: &mut Completions) {
    match head {
        Head::Name => {}
        Head::Targets(listed) => {
            for target in TARGETS.iter().filter(|t| !listed.iter().any(|l| l == *t)) {
                out.add(target, 14, "a position the annotation may be written on", None, 0);
            }
        }
        Head::Rules { own, listed } => {
            let mut skip = listed.clone();
            skip.push(own.clone());
            references(r, official, place, &skip, out);
        }
        Head::Clause(written) => {
            for (word, what) in CLAUSES.iter().filter(|(w, _)| !written.iter().any(|c| c == w)) {
                out.add(word, 14, what, None, 0);
            }
        }
    }
}

/// Inside `#[Name(`: the fields not written yet, the required ones first, each inserted as `field: `.
pub(super) fn arguments(
    r: &mut Resolver,
    official: &OfficialIndex,
    place: &Place<'_>,
    owner: &str,
    paren: usize,
    out: &mut Completions,
) {
    let all = candidates(r, official, place.path, place.ix);
    let own = origin_of(r, place.path);
    let Some(c) = named(&all, &own, owner) else { return };
    let mut written: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    for (i, t) in place.ix.tokens.iter().enumerate().skip(paren + 1) {
        match t.kind {
            Tk::LParen | Tk::LBracket | Tk::LBrace => depth += 1,
            Tk::RParen if depth == 0 => break,
            Tk::RParen | Tk::RBracket | Tk::RBrace => depth -= 1,
            _ => {
                let begins = matches!(place.ix.tokens[i - 1].kind, Tk::LParen | Tk::Comma);
                if let Some(name) = t.ident()
                    && depth == 0
                    && begins
                    && t.lo as usize != place.start
                    && place.ix.tokens.get(i + 1).is_some_and(|next| next.kind == Tk::Colon)
                {
                    written.push(name);
                }
            }
        }
    }
    let edits = import_edits(place.imports, c.import.as_slice());
    // The argument may also be the next field's by its position. A declaration's name is easy to offer there.
    if written.is_empty() && c.import.is_none() {
        let mut depth = 0i32;
        let mut position = 0;
        for t in place.ix.tokens[..place.end].iter().skip(paren + 1) {
            match t.kind {
                Tk::LParen | Tk::LBracket | Tk::LBrace | Tk::Lt => depth += 1,
                Tk::RParen | Tk::RBracket | Tk::RBrace | Tk::Gt => depth -= 1,
                Tk::Comma if depth == 0 => position += 1,
                _ => {}
            }
        }
        let ty = c.meta().fields.get(position).map(|f| field_parts(&f.detail).0.to_string());
        if let Some(ty) = ty.filter(|ty| takes_declaration(ty)) {
            let fields = type_fields(&c.meta(), place.text, place.ix, paren);
            typed_values(r, official, place, &ty, &fields, out);
        }
    }
    for (order, field) in c.meta().fields.iter().enumerate() {
        if written.contains(&field.name.as_str()) {
            continue;
        }
        let group = if field.detail.ends_with(" (required)") { 0 } else { 1 };
        let mut json = Json::obj()
            .with("label", field.name.as_str())
            .with("kind", 5)
            .with("detail", field.detail.as_str())
            .with("sortText", format!("{group}{order:03}"));
        if let Some(docs) = &field.docs {
            out.document(&mut json, &field.name, docs);
        }
        if !place.colon_follows {
            if out.snippets {
                let value = stop(field_parts(&field.detail).0, &mut 0);
                json.set("insertText", format!("{}: {value}", field.name));
                json.set("insertTextFormat", 2);
            } else {
                json.set("insertText", format!("{}: ", field.name));
            }
        }
        if let Some(edits) = &edits {
            json.set("additionalTextEdits", edits.clone());
        }
        out.items.push(json);
    }
}

/// The annotation `owner` and the type of its field `field`, as the file sees them.
pub(super) fn field_type(
    r: &mut Resolver,
    official: &OfficialIndex,
    path: &str,
    ix: &FileIndex,
    owner: &str,
    field: &str,
) -> Option<(String, Option<String>)> {
    let all = candidates(r, official, path, ix);
    let own = origin_of(r, path);
    let meta = named(&all, &own, owner)?.meta();
    let field = meta.fields.iter().find(|f| f.name == field)?;
    let (ty, default) = field_parts(&field.detail);
    Some((ty.to_string(), default.map(str::to_string)))
}

/// After `#[Name(field: `: the values of the field's type, its default, and the file's constants.
pub(super) fn values(
    r: &mut Resolver,
    official: &OfficialIndex,
    place: &Place<'_>,
    owner: &str,
    field: &str,
    out: &mut Completions,
) {
    let Some((ty, default)) = field_type(r, official, place.path, place.ix, owner, field) else { return };
    let fields = match annotation_pos(&place.ix.tokens, place.end - 2) {
        Some(AnnotationPos::Arg { paren, .. }) => {
            let all = candidates(r, official, place.path, place.ix);
            let own = origin_of(r, place.path);
            named(&all, &own, owner).map(|c| type_fields(&c.meta(), place.text, place.ix, paren)).unwrap_or_default()
        }
        _ => Vec::new(),
    };
    typed_values(r, official, place, &ty, &fields, out);
    if let Some(default) = default {
        out.add(&default, 12, "the default", None, 1);
    }
    if takes_declaration(&ty) {
        return;
    }
    for item in place.ix.items.iter().filter(|i| i.kind == Kind::Const && i.parent.is_none()) {
        out.item(item, 2);
    }
}

/// A field's type without its `Option<...>`, and whether it had one.
pub(super) fn optional(ty: &str) -> (&str, bool) {
    match ty.strip_prefix("Option<").and_then(|t| t.strip_suffix('>')) {
        Some(inner) => (inner, true),
        None => (ty, false),
    }
}

/// Whether a field of type `ty` takes a declaration, not a value (`spec/reflection.md`, RFL20).
fn takes_declaration(ty: &str) -> bool {
    wanted(optional(ty).0).is_some()
}

/// The text of the argument for `field` in the list whose `(` is token `paren`: the one named so, or the one at its
/// place among `fields` (RFL17).
pub(super) fn argument(text: &str, ix: &FileIndex, paren: usize, fields: &[&str], field: &str) -> Option<String> {
    let mut depth = 0i32;
    let mut first = paren + 1;
    let mut position = 0;
    for (i, t) in ix.tokens.iter().enumerate().skip(paren + 1) {
        let closes = t.kind == Tk::RParen && depth == 0;
        if closes || (t.kind == Tk::Comma && depth == 0) {
            let named = ix.tokens.get(first + 1).is_some_and(|t| t.kind == Tk::Colon);
            let found =
                if named { ix.tokens[first].ident() == Some(field) } else { fields.get(position) == Some(&field) };
            let value = if named { first + 2 } else { first };
            if found && value < i {
                return text.get(ix.tokens[value].lo as usize..ix.tokens[i - 1].hi as usize).map(str::to_string);
            }
            first = i + 1;
            position += 1;
        }
        match t.kind {
            _ if closes => return None,
            Tk::LParen | Tk::LBracket | Tk::LBrace | Tk::Lt => depth += 1,
            Tk::RParen | Tk::RBracket | Tk::RBrace | Tk::Gt => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The type an argument for a type field names: itself, or the one in `Option.Some(...)`. `None` for `Option.None`.
pub(super) fn type_in(value: &str) -> Option<&str> {
    let value = value.trim();
    let variant = value.strip_prefix("Option").unwrap_or(value);
    if variant == ".None" {
        return None;
    }
    Some(variant.strip_prefix(".Some(").and_then(|v| v.strip_suffix(')')).map_or(value, str::trim))
}

/// The annotation's type fields, each with the type its argument or default names. A constraint can use them
/// (`App<message>`, RFL21).
fn type_fields(meta: &AnnotationMeta, text: &str, ix: &FileIndex, paren: usize) -> Vec<(String, Option<String>)> {
    let names: Vec<&str> = meta.fields.iter().map(|f| f.name.as_str()).collect();
    meta.fields
        .iter()
        .filter_map(|f| {
            let (ty, default) = field_parts(&f.detail);
            if !matches!(wanted(ty), Some(Wanted::Type { .. })) {
                return None;
            }
            let value = argument(text, ix, paren, &names, &f.name).or_else(|| default.map(str::to_string));
            Some((f.name.clone(), value.filter(|v| !v.is_empty())))
        })
        .collect()
}

/// A type's or signature's text as words and signs, without spaces and module qualifiers (`marks.Msg` is `Msg`).
fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut joined = false;
    for c in text.chars() {
        let part = c.is_alphanumeric() || c == '_';
        match out.last_mut() {
            Some(word) if part && joined => word.push(c),
            _ if c.is_whitespace() => {}
            _ if c == '.' && joined => {
                out.pop();
            }
            _ => out.push(c.to_string()),
        }
        joined = part;
    }
    out
}

/// Words as source text: `&mut List<i32>`.
fn spelled(words: &[String]) -> String {
    let mut out = String::new();
    for word in words {
        let name = |c: char| c.is_alphanumeric() || c == '_';
        if out.ends_with([',', ':', ';']) || (out.ends_with(name) && word.starts_with(name)) {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Whether `pattern` is `target` once each of `params` stands for one type, and the type each stands for.
fn matches(pattern: &[String], target: &[String], params: &[String]) -> Option<HashMap<String, Vec<String>>> {
    let mut given: HashMap<String, Vec<String>> = HashMap::new();
    let mut at = 0;
    for word in pattern {
        if !params.contains(word) {
            if target.get(at) != Some(word) {
                return None;
            }
            at += 1;
            continue;
        }
        let start = at;
        let mut depth = 0i32;
        while let Some(t) = target.get(at) {
            match t.as_str() {
                "(" | "[" | "<" => depth += 1,
                ")" | "]" | ">" | "," | ";" if depth == 0 => break,
                ")" | "]" | ">" => depth -= 1,
                _ => {}
            }
            at += 1;
        }
        let ty = target[start..at].to_vec();
        if ty.is_empty() || given.get(word).is_some_and(|before| *before != ty) {
            return None;
        }
        given.insert(word.clone(), ty);
    }
    (at == target.len()).then_some(given)
}

/// The names in the `<...>` right after a declaration's name: `T` and `N` of `fn f<T: Clone, const N: usize>(...)`.
fn generic_names(detail: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let words = words(detail);
    for (i, word) in words.iter().enumerate() {
        match word.as_str() {
            "(" | "{" if depth == 0 => break,
            "<" => depth += 1,
            ">" => depth -= 1,
            _ => {}
        }
        if depth == 1 && matches!(word.as_str(), "<" | ",") {
            let name = if words.get(i + 1).is_some_and(|w| w == "const") { i + 2 } else { i + 1 };
            out.extend(words.get(name).cloned());
        }
        if depth == 0 && word == ">" {
            break;
        }
    }
    out
}

/// Whether the type `name` implements `bound` (`App<message>`), as far as the declarations say. `fields` are the
/// annotation's type fields; with one the bound uses not written yet, the interface's name decides.
fn implements(all: &[(String, Item)], name: &str, bound: &str, fields: &[(String, Option<String>)]) -> bool {
    let interface = short_name(bound);
    if !with_required(all, &type_interfaces(all, name)).iter().any(|i| short_name(i) == interface) {
        return false;
    }
    let mut target = Vec::new();
    for word in words(bound) {
        match fields.iter().find(|(field, _)| *field == word) {
            Some((_, Some(value))) => target.extend(words(type_in(value).unwrap_or(value))),
            Some((_, None)) => return true,
            None => target.push(word),
        }
    }
    let mut written = all
        .iter()
        .filter(|(_, i)| {
            i.kind == Kind::Impl && i.owner.as_deref() == Some(name) && i.interface.as_deref() == Some(&interface)
        })
        .filter_map(|(_, i)| i.detail.split_once(':'))
        .map(|(owner, list)| (generic_names(owner), words(list.split(" where ").next().unwrap_or(list))))
        .peekable();
    // A derive, or an interface another one requires, is listed without an impl block to compare.
    target.len() == 1
        || written.peek().is_none()
        || written.any(|(params, of)| matches(&of, &target, &params).is_some())
}

fn snippet(out: &mut Completions, label: &str, insert: &str, detail: &str) {
    let before = out.items.len();
    out.add(label, 12, detail, None, 0);
    if out.snippets && out.items.len() > before {
        let json = &mut out.items[before];
        json.set("insertText", insert);
        json.set("insertTextFormat", 2);
    }
}

/// What a field that takes a declaration (`spec/reflection.md`, RFL20) asks for.
pub(super) enum Wanted {
    /// A type of one of these kinds, with the interfaces it must implement as written (`App<message>`): alternatives,
    /// each listing all it needs.
    Type { kinds: &'static [Kind], bounds: Vec<Vec<String>> },
    /// A function of this signature, as [`signature_of`] spells it.
    Fn(Vec<String>),
}

/// What the field type `ty` asks for, when it takes a declaration: `struct impl App + Clone | Page`, `fn(i32): str`.
pub(super) fn wanted(ty: &str) -> Option<Wanted> {
    if ty.strip_prefix("fn").is_some_and(|rest| rest.trim_start().starts_with('(')) {
        return Some(Wanted::Fn(signature_of(&format!("fn f{}", &ty[2..]), false)?));
    }
    let (kind, rest) = ty.split_once(char::is_whitespace).unwrap_or((ty, ""));
    let kinds: &'static [Kind] = match kind {
        "type" => &[Kind::Struct, Kind::Enum, Kind::Alias],
        "struct" => &[Kind::Struct, Kind::Alias],
        "enum" => &[Kind::Enum, Kind::Alias],
        _ => return None,
    };
    let bounds = match rest.trim().strip_prefix("impl ") {
        Some(bounds) => bounds.split('|').map(|all| all.split('+').map(|b| b.trim().to_string()).collect()).collect(),
        None => Vec::new(),
    };
    Some(Wanted::Type { kinds, bounds })
}

/// The parameter types and the result of a function's declaration, as [`words`]: `(i32, str): String`. `named` says
/// whether its parameters have names.
fn signature_of(detail: &str, named: bool) -> Option<Vec<String>> {
    let params: Vec<String> = parameter_list(detail)?
        .iter()
        .map(|p| if named { p.split_once(':').map_or(p.as_str(), |(_, ty)| ty) } else { p.as_str() }.to_string())
        .collect();
    let mut depth = 0i32;
    let close = detail.char_indices().find_map(|(i, c)| {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                return (depth == 0).then_some(i);
            }
            _ => {}
        }
        None
    })?;
    let ret = detail[close + 1..].split(" where ").next().unwrap_or("");
    Some(words(&format!("({}){ret}", params.join(","))))
}

/// The declarations a field that takes one can name, with the `use` each needs. Those that meet what the field asks
/// for, as far as the declarations say, come first; a function of another signature is left out. A generic function is
/// inserted with the type arguments that give it the signature (`twice<i32>`, RFL20).
fn declarations(
    r: &mut Resolver,
    official: &OfficialIndex,
    place: &Place<'_>,
    wanted: &Wanted,
    ty: &str,
    fields: &[(String, Option<String>)],
    out: &mut Completions,
) {
    let Some(from) = r.p.package_of(place.path) else { return };
    let all = r.all_items();
    for (file, item) in all.iter().filter(|(_, i)| i.parent.is_none()) {
        // The standard library's own are many, and none is what an annotation of a program means.
        if file.starts_with("<std>/") || (r.p.package_of(file) != Some(from) && item.is_priv) {
            continue;
        }
        let mut insert = item.name.clone();
        let mut stops = 0;
        let group = match wanted {
            Wanted::Fn(signature) => {
                if item.kind != Kind::Function {
                    continue;
                }
                let params = generic_names(&item.detail);
                let given = signature_of(&item.detail, true).and_then(|of| matches(&of, signature, &params));
                let Some(given) = given else { continue };
                if !params.is_empty() {
                    let args: Vec<String> = params
                        .iter()
                        .map(|p| {
                            given.get(p).map(|ty| spelled(ty)).unwrap_or_else(|| {
                                stops += 1;
                                if out.snippets { format!("${{{stops}:{p}}}") } else { p.clone() }
                            })
                        })
                        .collect();
                    insert = format!("{}<{}>", item.name, args.join(", "));
                }
                u8::from(!params.is_empty())
            }
            Wanted::Type { kinds, bounds } => {
                if !kinds.contains(&item.kind) {
                    continue;
                }
                let has = |bound: &String| implements(&all, &item.name, bound, fields);
                u8::from(!(bounds.is_empty() || bounds.iter().any(|all| all.iter().all(has))))
            }
        };
        let before = out.items.len();
        out.add(&item.name, if item.kind == Kind::Function { 3 } else { 7 }, &item.detail, item.docs.as_deref(), group);
        let Some(json) = out.items.get_mut(before) else { continue };
        // The annotation names the function and never calls it.
        json.set("insertText", insert);
        json.set("insertTextFormat", if stops > 0 && out.snippets { 2 } else { 1 });
        let named = place.ix.uses.iter().any(|u| {
            u.items.iter().any(|(n, _)| *n == item.name) || u.path.last().is_some_and(|(n, _)| *n == item.name)
        });
        if file != place.path
            && !named
            && let Some(import) = import_path(r, official, from, file, item)
            && let Some(edits) = import_edits(place.imports, &[import])
        {
            json.set("additionalTextEdits", edits);
        }
    }
    if matches!(wanted, Wanted::Type { kinds, .. } if kinds.contains(&Kind::Struct) && kinds.contains(&Kind::Enum)) {
        for builtin in ["String", "bool", "char", "f64", "i32", "i64", "str", "u8", "u32", "u64"] {
            out.add(builtin, 22, ty, None, 2);
        }
    }
}

fn typed_values(
    r: &mut Resolver,
    official: &OfficialIndex,
    place: &Place<'_>,
    ty: &str,
    fields: &[(String, Option<String>)],
    out: &mut Completions,
) {
    if let Some(wanted) = wanted(ty) {
        declarations(r, official, place, &wanted, ty, fields, out);
    } else if let Some(inner) = ty.strip_prefix("Option<").and_then(|t| t.strip_suffix('>')) {
        typed_values(r, official, place, inner, fields, out);
        out.add("Option.None", 20, ty, None, 0);
        snippet(out, "Option.Some", "Option.Some($1)", ty);
    } else if ty.starts_with('[') {
        snippet(out, "[]", "[$1]", ty);
    } else if ty == "bool" {
        for word in ["true", "false"] {
            out.add(word, 12, ty, None, 0);
        }
    } else if ty == "str" {
        snippet(out, "\"\"", "\"$1\"", ty);
    } else {
        let all = r.all_items();
        let name = base_type(ty);
        let Some((file, decl)) = all.iter().find(|(_, i)| i.kind == Kind::Enum && i.name == name) else { return };
        let named = place
            .ix
            .uses
            .iter()
            .any(|u| u.items.iter().any(|(n, _)| *n == name) || u.path.last().is_some_and(|(n, _)| *n == name));
        let import = (file != place.path && !named && !file.starts_with("<std>/"))
            .then(|| r.p.package_of(place.path))
            .flatten()
            .and_then(|from| import_path(r, official, from, file, decl));
        for (_, variant) in all
            .iter()
            .filter(|(f, i)| f == file && i.kind == Kind::Variant && i.owner.as_deref() == Some(name.as_str()))
        {
            let label = format!("{name}.{}", variant.name);
            if variant.detail != label {
                continue;
            }
            let before = out.items.len();
            out.add(&label, 20, &label, variant.docs.as_deref(), 0);
            if let Some(edits) = import.as_ref().and_then(|p| import_edits(place.imports, std::slice::from_ref(p)))
                && let Some(json) = out.items.get_mut(before)
            {
                json.set("additionalTextEdits", edits);
            }
        }
    }
}

// ---- signature help ---------------------------------------------------------------------------------------------

/// For the `(` at token `open` of `#[Name(`: the annotation's signature, `Name(field: Ty = default, ...)`, and the
/// parameter being written: the one named by the argument, or else the one at its position.
pub(super) fn signature(
    r: &mut Resolver,
    official: &OfficialIndex,
    path: &str,
    ix: &FileIndex,
    open: usize,
    offset: u32,
    commas: u32,
) -> Option<(String, u32)> {
    if annotation_pos(&ix.tokens, open.checked_sub(1)?) != Some(AnnotationPos::Name) {
        return None;
    }
    let name = ix.tokens[open - 1].ident()?;
    let all = candidates(r, official, path, ix);
    let own = origin_of(r, path);
    let fields = named(&all, &own, name)?.meta().fields;
    let parameters: Vec<&str> =
        fields.iter().map(|f| f.detail.strip_suffix(" (required)").unwrap_or(&f.detail)).collect();
    // The `name:` of the argument being written.
    let written = (open + 1..ix.tokens.len())
        .take_while(|&i| ix.tokens[i].lo < offset)
        .filter(|&i| ix.tokens[i].kind == Tk::Colon && matches!(ix.tokens[i - 2].kind, Tk::LParen | Tk::Comma))
        .last()
        .filter(|&i| !ix.tokens[i..].iter().take_while(|t| t.lo < offset).any(|t| t.kind == Tk::Comma))
        .and_then(|i| ix.tokens[i - 1].ident());
    let active = written.and_then(|w| fields.iter().position(|f| f.name == w)).map_or(commas, |p| p as u32);
    Some((format!("{name}({})", parameters.join(", ")), active))
}

// ---- quick fixes ------------------------------------------------------------------------------------------------

/// The text between the first pair of backquotes after `after` in `message`.
fn quoted<'a>(message: &'a str, after: &str) -> Option<&'a str> {
    message.split_once(after)?.1.split('`').next()
}

/// A fix: its title and its `(lo, hi, new text)` edits.
type Fix = (String, Vec<(u32, u32, String)>);

/// "import `args.Arg`" for an annotation that is not in scope (E0235, E0236), and "add `Arg`" for a requirement a
/// declaration does not meet (E0237), at the annotation `lo` marks.
pub(crate) fn fixes(
    r: &mut Resolver,
    official: &OfficialIndex,
    path: &str,
    text: &str,
    code: &str,
    message: &str,
    lo: u32,
) -> Vec<Fix> {
    let Some(ix) = r.index(path) else { return Vec::new() };
    let wanted = match code {
        "E0236" if message.starts_with("no annotation `") => quoted(message, "no annotation `"),
        "E0236" if message.contains("is a type, not an annotation") => quoted(message, "`"),
        "E0235" if message.ends_with("is not an annotation in scope") => quoted(message, "`"),
        "E0237" => quoted(message, "requires `"),
        _ => None,
    };
    let Some(wanted) = wanted else { return Vec::new() };
    let all = candidates(r, official, path, &ix);
    let import = |c: &Candidate| c.import.as_ref().map(|p| use_at(text, &ix, p));
    let found = all.iter().filter(|c| c.item.name == wanted);
    if code == "E0237" {
        let Some(c) = found.min_by_key(|c| c.rank) else { return Vec::new() };
        let mut edits = vec![(lo, lo, format!("{wanted}, "))];
        edits.extend(import(c).map(|(at, line)| (at, at, line)));
        return vec![(format!("add `{wanted}`"), edits)];
    }
    found
        .filter_map(|c| {
            let (at, line) = import(c)?;
            Some((format!("import `{}`", c.import.as_ref()?), vec![(at, at, line)]))
        })
        .collect()
}
