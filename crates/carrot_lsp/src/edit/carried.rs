//! The types an annotation's type fields hold (`spec/reflection.md`, RFL22), read from the tokens: after
//! `let a = X.get<A>().unwrap()`, `a.field.Type` is the type `X`'s `#[A(...)]` names. Completion, hover, and
//! navigation share it, and it holds while the file does not parse.

use super::annotations::{self, Wanted, field_parts, optional, query_position, wanted};
use super::{declaration_before, dot_before, statement_end};
use crate::index::{FileIndex, Kind, Tk};
use crate::nav::{Resolver, base_type};

/// What `a.field.Type` names.
pub(crate) enum Names {
    /// The type `ty`, as the file `from` writes it.
    Type { from: String, ty: String },
    /// Any type with these interfaces: the annotated declaration is a type parameter or a loop's variable.
    Bounds(Vec<String>),
}

/// A type field of an annotation's value.
pub(crate) struct Carried {
    pub annotation: String,
    pub field: String,
    /// The field's type as declared, without `Option<...>`.
    pub ty: String,
    pub optional: bool,
    pub names: Names,
}

/// The last segment of a type's name, without its arguments: `Msg` for `marks.Msg<i32>`.
pub(crate) fn short_name(ty: &str) -> String {
    base_type(ty).rsplit('.').next().unwrap_or("").to_string()
}

/// The type field that token `at` reads (`field` in `a.field`), when `a` is a local bound to an annotation's value.
pub(crate) fn carried(r: &mut Resolver, path: &str, ix: &FileIndex, at: usize) -> Option<Carried> {
    let field = ix.tokens.get(at)?.ident()?.to_string();
    let local = at.checked_sub(2).filter(|&l| dot_before(ix, at) && !dot_before(ix, l))?;
    let binding = declaration_before(ix, ix.tokens[local].lo, ix.tokens[local].ident()?)?;
    if ix.tokens[binding - 1].kind != Tk::Keyword("let") {
        return None;
    }
    let text = r.p.text(path)?.to_string();
    let equals = ix.tokens.get(binding + 1)?;
    if text.get(equals.lo as usize..equals.hi as usize) != Some("=") {
        return None;
    }
    // `X.get<A>().unwrap()` or `X.get<A>().expect("...")`, the whole initializer.
    let first = binding + 2;
    let last = statement_end(ix, &text, first)?;
    let lt = (first..=last).find(|&i| query_position(ix, i + 1) == Some(true))?;
    let gt = (lt..=last).find(|&i| ix.tokens[i].kind == Tk::Gt)?;
    let annotation = ix.tokens[gt - 1].ident()?.to_string();
    let shape = [Tk::LParen, Tk::RParen, Tk::Dot];
    let called = shape.iter().enumerate().all(|(n, kind)| ix.tokens.get(gt + 1 + n).is_some_and(|t| t.kind == *kind));
    let method = gt + 1 + shape.len();
    if !called || !matches!(ix.tokens.get(method)?.ident()?, "unwrap" | "expect") {
        return None;
    }

    let declared = r.find(path, &annotation, |i| i.kind == Kind::Annotation)?;
    let all = r.all_items();
    let meta = all
        .iter()
        .find(|(file, i)| *file == declared.def.path && i.kind == Kind::Annotation && i.name == annotation)
        .and_then(|(_, i)| i.annotation.clone())?;
    let detail = &meta.fields.iter().find(|f| f.name == field)?.detail;
    let (ty, default) = field_parts(detail);
    let (ty, is_optional) = optional(ty);
    let Some(Wanted::Type { bounds, .. }) = wanted(ty) else { return None };

    let fields: Vec<&str> = meta.fields.iter().map(|f| f.name.as_str()).collect();
    let named = carrier(r, path, ix, first, lt - 2).and_then(|(file, name)| {
        let index = r.index(&file)?;
        let source = r.p.text(&file)?.to_string();
        let paren = annotation_on(&index, name, &annotation)?;
        let written = paren.and_then(|paren| annotations::argument(&source, &index, paren, &fields, &field));
        Some(match written {
            Some(written) => (file, written),
            None => (declared.def.path.clone(), default?.to_string()),
        })
    });
    let names = named.and_then(|(file, value)| Some((file, annotations::type_in(&value)?.to_string())));
    let names = match names {
        Some((from, ty)) => aliased(r, from, ty),
        // One of several alternatives holds, and which one is not known.
        None => Names::Bounds(match bounds.as_slice() {
            [all] => all.iter().map(|b| short_name(b)).collect(),
            _ => Vec::new(),
        }),
    };
    Some(Carried { annotation, field, ty: ty.to_string(), optional: is_optional, names })
}

/// The field whose `Type` is token `at`, when the tokens are `a.field.Type`.
pub(crate) fn carried_type(r: &mut Resolver, path: &str, ix: &FileIndex, at: usize) -> Option<Carried> {
    if ix.tokens.get(at)?.ident() != Some("Type") || !dot_before(ix, at) {
        return None;
    }
    carried(r, path, ix, at.checked_sub(2)?)
}

/// The file and the name token of the type or function that tokens `first..dot` name, when it is one declaration.
fn carrier(r: &mut Resolver, path: &str, ix: &FileIndex, first: usize, dot: usize) -> Option<(String, u32)> {
    let mut depth = 0i32;
    let mut name = None;
    for t in &ix.tokens[first..dot] {
        match &t.kind {
            Tk::Lt => depth += 1,
            Tk::Gt => depth -= 1,
            Tk::Ident(word) if depth == 0 => name = Some(word.clone()),
            Tk::SelfType => name = ix.self_owner(t.lo),
            _ => {}
        }
    }
    let name = name?;
    if ix.bounds_of(ix.tokens[first].lo, &name).is_some() {
        return None;
    }
    let found = r.find(path, &name, |i| i.parent.is_none() && (i.kind.is_type() || i.kind == Kind::Function))?;
    Some((found.def.path, found.def.lo))
}

/// The annotation `annotation` on the declaration named at byte `name`: the `(` of its arguments, or `None` inside
/// when it has none. `None` when the declaration does not carry it.
fn annotation_on(ix: &FileIndex, name: u32, annotation: &str) -> Option<Option<usize>> {
    let mut at = ix.tokens.iter().position(|t| t.lo == name)?;
    while at > 0 && matches!(ix.tokens[at - 1].kind, Tk::Keyword(_)) {
        at -= 1;
    }
    while at > 0 && ix.tokens[at - 1].kind == Tk::RBracket {
        let hash = annotations::list_start(ix, at - 1)?;
        let mut depth = 0i32;
        for i in hash + 2..at - 1 {
            match &ix.tokens[i].kind {
                Tk::LParen | Tk::LBracket | Tk::LBrace => depth += 1,
                Tk::RParen | Tk::RBracket | Tk::RBrace => depth -= 1,
                Tk::Ident(word) if depth == 0 && word == annotation => match ix.tokens[i + 1].kind {
                    Tk::LParen => return Some(Some(i + 1)),
                    Tk::Comma | Tk::RBracket => return Some(None),
                    _ => {}
                },
                _ => {}
            }
        }
        at = hash;
    }
    None
}

/// The type `ty` of file `from`, or the one the alias it names stands for.
fn aliased(r: &mut Resolver, mut from: String, mut ty: String) -> Names {
    // An alias of an alias is rare, and a cycle is an error elsewhere.
    for _ in 0..4 {
        let Some(found) = r.find(&from, &short_name(&ty), |i| i.kind.is_type()) else { break };
        let target = (found.kind == crate::nav::SymKind::Item(Kind::Alias))
            .then(|| found.detail.as_deref()?.split_once(" = ").map(|(_, target)| target.trim().to_string()))
            .flatten();
        let Some(target) = target else { break };
        (from, ty) = (found.def.path, target);
    }
    Names::Type { from, ty }
}
