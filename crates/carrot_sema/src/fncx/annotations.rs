//! Annotations in a body (`spec/reflection.md`, RFL17-RFL18): the value of a written annotation, which is the
//! initializer of its hidden constant, and `has<A>()`, `get<A>()`, and `get_all<A>()` on a field, a variant, or a type.

use super::annotation_decls::FieldRef;
use super::reflect::{Detail, ReflectItem};
use super::{FnCx, PathTy, error_expr, mk};
use crate::annotations::{AnnotationUse, DeclFieldKind};
use crate::globals::Global;
use carrot_diag::{Code, Span};
use carrot_syntax::ast;
use carrot_tir::{self as tir, IntTy, Ty};

/// A declaration annotations are found by.
#[derive(Clone, Copy)]
enum DeclId {
    /// A type, a field, or a variant, by its identity.
    Key(u64),
    /// A function, by the span of its name.
    Func(Span),
}

/// What carries the annotation a `let` binds: a declaration, with the hidden constant of its annotation, or a type
/// parameter of a symbolic check, by its name.
pub(super) enum Carrier {
    Declaration(tir::ConstId),
    Param(String),
}

/// Which question is asked about an annotation.
#[derive(Clone, Copy, PartialEq)]
enum Query {
    Has,
    Get,
    GetAll,
}

/// What `has<A>()`, `get<A>()`, or `get_all<A>()` asks about.
enum Subject {
    /// A declaration the checker knows: a reflection loop variable, a type path, or a function. `None` for a type that
    /// carries no annotations, or whose declaration is not known yet (a type parameter of a symbolic check).
    Known(Option<DeclId>),
    /// A `FieldInfo` or `VariantInfo` value, read at run time through its `decl` field (the field's index).
    Value(Box<tir::Expr>, usize),
}

impl FnCx<'_> {
    /// The value of the annotation `a` written on a declaration (RFL17): a literal of its value type, each field
    /// from its argument or its default. Arguments are written like a call's: by position in field order, then by
    /// name. A field of type `Option<T>` also takes a bare `T`, which means `Option.Some(value)`.
    pub(super) fn annotation_value(&mut self, a: &ast::Annotation) -> tir::Expr {
        let span = a.span;
        // An unknown annotation was reported where it is written, and has no constant.
        let Some(&index) = self.globals.modules[self.module].annotations.get(&a.name.name) else {
            return error_expr(span);
        };
        let globals = self.globals;
        let info = &globals.annotations[index];
        let value = info.value;
        let defaults = info.defaults.clone();
        let decl_fields = &info.decl_fields;
        let name = info.name.clone();
        let fields: Vec<(String, Ty)> =
            self.globals.structs[value].fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect();
        let mut given: Vec<Option<&ast::Expr>> = vec![None; fields.len()];
        let mut positional = 0;
        for arg in &a.args {
            let slot = match &arg.name {
                None => {
                    if positional >= fields.len() {
                        self.diags.error(
                            Code::ARG_COUNT,
                            arg.expr.span,
                            format!(
                                "`{name}` has {} field(s), so it takes at most {} argument(s)",
                                fields.len(),
                                fields.len()
                            ),
                        );
                        self.expr(&arg.expr, None);
                        continue;
                    }
                    positional += 1;
                    positional - 1
                }
                Some(field) => match fields.iter().position(|(n, _)| *n == field.name) {
                    Some(i) => i,
                    None => {
                        self.diags.error(
                            Code::INVALID_NAMED_ARGUMENT,
                            field.span,
                            format!("`{name}` has no field `{}`", field.name),
                        );
                        self.expr(&arg.expr, None);
                        continue;
                    }
                },
            };
            if given[slot].is_some() {
                self.diags.error(
                    Code::INVALID_NAMED_ARGUMENT,
                    arg.name.as_ref().map_or(arg.expr.span, |n| n.span),
                    format!("field `{}` of `{name}` is given twice", fields[slot].0),
                );
                self.expr(&arg.expr, None);
                continue;
            }
            given[slot] = Some(&arg.expr);
        }
        let mut values = Vec::new();
        let mut ok = true;
        let named = self.annotation_arg_types(index, &given);
        let siblings: Vec<(String, Ty)> = named.iter().map(|(i, ty, _)| (fields[*i].0.clone(), ty.clone())).collect();
        for (i, (field, ty)) in fields.iter().enumerate() {
            let takes = decl_fields[i].as_ref().map(|takes| FieldRef { annotation: &name, name: field, takes });
            let named = named.iter().find(|(at, _, _)| *at == i).map(|(_, ty, at)| (ty, *at));
            let e = match (given[i], defaults[i], takes) {
                (Some(arg), _, Some(takes)) if takes.takes.kind == DeclFieldKind::Fn => {
                    self.annotation_fn_value(&takes, arg, ty)
                }
                (Some(arg), _, Some(takes)) => self.annotation_type_value(&takes, named, &siblings, ty, arg.span),
                (Some(arg), _, None) => self.annotation_arg(arg, ty),
                (None, Some(id), takes) => {
                    // A default is checked where it is declared, except for what it must implement of another field.
                    if let (Some(takes), Some((named, _))) = (takes, named)
                        && takes
                            .takes
                            .bounds
                            .iter()
                            .flatten()
                            .any(|b| siblings.iter().any(|(n, _)| n != field && self.globals.bound_mentions(b, n)))
                        && !self.check_annotation_type(&takes, named, a.name.span, &siblings)
                    {
                        ok = false;
                        continue;
                    }
                    mk(tir::ExprKind::Const(id), ty.clone(), span)
                }
                (None, None, _) => {
                    self.diags.error(
                        Code::ARG_COUNT,
                        a.name.span,
                        format!("`{name}` is missing its field `{field}`, which has no default"),
                    );
                    ok = false;
                    continue;
                }
            };
            values.push((i, e));
        }
        if !ok {
            return error_expr(span);
        }
        let ty = Ty::Struct(self.globals.struct_refs[value].clone());
        mk(tir::ExprKind::Struct(values), ty, span)
    }

    /// One argument of an annotation, for a field of type `ty`. For `Option<T>` a value written as an `Option`
    /// (`Option.None`, `Option.Some(x)`, `.None`, `.Some(x)`) is checked as one; anything else is checked as a `T`
    /// and wrapped, or taken as it is when it already is an `Option<T>` (a constant). The wrapping is one level
    /// deep: for `Option<Option<T>>` a bare `T` is a mismatch.
    fn annotation_arg(&mut self, arg: &ast::Expr, ty: &Ty) -> tir::Expr {
        let inner = match self.globals.origin_of(ty) {
            Some((template, args)) if Some(*template) == self.globals.lang_option && args.len() == 1 => {
                Some(args[0].clone())
            }
            _ => None,
        };
        let written_as_option = |e: &ast::Expr| {
            let head = match &e.kind {
                ast::ExprKind::Call(callee, _) => callee,
                _ => e,
            };
            match &head.kind {
                ast::ExprKind::Target(name) => matches!(name.name.as_str(), "None" | "Some"),
                ast::ExprKind::Field(base, name) => {
                    matches!(name.name.as_str(), "None" | "Some")
                        && matches!(&base.kind, ast::ExprKind::Name { name, .. } if name.name == "Option")
                }
                _ => false,
            }
        };
        let Some(inner) = inner.filter(|_| !written_as_option(arg)) else {
            let e = self.expr(arg, Some(ty));
            if !crate::types::compatible(&e.ty, ty) {
                self.report_mismatch_with(arg.span, ty, &e.ty, None);
                return error_expr(arg.span);
            }
            return e;
        };
        let e = self.expr(arg, Some(&inner));
        if crate::types::compatible(&e.ty, &inner) {
            let span = e.span;
            return mk(tir::ExprKind::Variant(1, vec![(0, e)]), ty.clone(), span);
        }
        if crate::types::compatible(&e.ty, ty) {
            return e;
        }
        self.report_mismatch_with(arg.span, &inner, &e.ty, None);
        error_expr(arg.span)
    }

    /// `x.has<A>()`, `x.get<A>()`, or `x.get_all<A>()` with `A` an annotation (RFL18), as a call: on the variable of an unrolled loop
    /// or a type path a literal, on a `FieldInfo` or `VariantInfo` value a look-up of its `decl`. `None` when the
    /// call is not one, so it is checked as an ordinary method call.
    pub(super) fn annotation_query(&mut self, callee: &ast::Expr, args: &[ast::Arg], span: Span) -> Option<tir::Expr> {
        let (base, query, annotation) = self.annotation_query_parts(callee, true)?;
        let Some(annotation) = annotation else {
            return Some(error_expr(span));
        };
        if let Some(arg) = args.first() {
            self.diags.error(Code::ARG_COUNT, arg.expr.span, "`has`, `get`, and `get_all` take no arguments");
            return Some(error_expr(span));
        }
        let value_ty = Ty::Struct(self.globals.struct_refs[self.globals.annotations[annotation].value].clone());
        let get = query == Query::Get;
        let result_ty = if get { self.globals.option_ty(value_ty.clone()) } else { Ty::Bool };
        let literal = |found: Option<tir::ConstId>| -> tir::Expr {
            match (get, found) {
                (false, found) => mk(tir::ExprKind::Bool(found.is_some()), Ty::Bool, span),
                (true, Some(id)) => {
                    let value = mk(tir::ExprKind::Const(id), value_ty.clone(), span);
                    mk(tir::ExprKind::Variant(1, vec![(0, value)]), result_ty.clone(), span)
                }
                (true, None) => mk(tir::ExprKind::Variant(0, Vec::new()), result_ty.clone(), span),
            }
        };
        if query == Query::GetAll {
            return self.all_annotations(base, annotation, value_ty, span);
        }
        match self.annotation_subject(base, span)? {
            Subject::Known(decl) => {
                let found = decl.and_then(|d| self.annotation_on(annotation, d));
                Some(literal(found))
            }
            Subject::Value(info, decl_field) => {
                let mut arms: Vec<tir::Arm> = Vec::new();
                for (decl, values) in self.annotations_by_declaration(annotation) {
                    let body = literal(Some(values[0]));
                    arms.push(tir::Arm { pat: tir::Pat::Int(i128::from(decl)), guard: None, body });
                }
                arms.push(tir::Arm { pat: tir::Pat::Wild, guard: None, body: literal(None) });
                let decl = mk(tir::ExprKind::Field(info, decl_field), Ty::Int(IntTy::U64), span);
                Some(mk(tir::ExprKind::Match(Box::new(decl), arms), result_ty, span))
            }
        }
    }

    /// `x.get_all<A>()` (RFL18): on a declaration the checker knows, the array `[A; N]` of its values in the order
    /// written. On a value read at run time the number is not known while compiling, so it is only what a `for` loops
    /// over: an `[Option<A>; K]`, `K` being the most any declaration carries, which [`Self::for_all_annotations`]
    /// unwraps.
    fn all_annotations(
        &mut self,
        base: &ast::Expr,
        annotation: usize,
        value_ty: Ty,
        span: Span,
    ) -> Option<tir::Expr> {
        match self.annotation_subject(base, span)? {
            Subject::Known(decl) => {
                let found = decl.map(|d| self.annotations_on(annotation, d)).unwrap_or_default();
                let values: Vec<tir::Expr> =
                    found.into_iter().map(|id| mk(tir::ExprKind::Const(id), value_ty.clone(), span)).collect();
                let ty = Ty::Array(Box::new(value_ty), values.len() as u64);
                Some(mk(tir::ExprKind::Array(values), ty, span))
            }
            Subject::Value(info, decl_field) => {
                if self.looped_query != Some(span) {
                    self.diags.error(
                        Code::INVALID_ANNOTATION,
                        span,
                        "on a value read at run time the number of values is not known while compiling, so `get_all` \
                         works only as what a `for` loops over",
                    );
                    return Some(error_expr(span));
                }
                let uses = self.annotations_by_declaration(annotation);
                let most = uses.iter().map(|(_, values)| values.len()).max().unwrap_or(0);
                let option = self.globals.option_ty(value_ty.clone());
                let ty = Ty::Array(Box::new(option.clone()), most as u64);
                let array = |ids: &[tir::ConstId]| {
                    let mut values = Vec::with_capacity(most);
                    for &id in ids {
                        let value = mk(tir::ExprKind::Const(id), value_ty.clone(), span);
                        values.push(mk(tir::ExprKind::Variant(1, vec![(0, value)]), option.clone(), span));
                    }
                    values.resize_with(most, || mk(tir::ExprKind::Variant(0, Vec::new()), option.clone(), span));
                    mk(tir::ExprKind::Array(values), ty.clone(), span)
                };
                let mut arms: Vec<tir::Arm> = uses
                    .iter()
                    .map(|(decl, ids)| tir::Arm {
                        pat: tir::Pat::Int(i128::from(*decl)),
                        guard: None,
                        body: array(ids),
                    })
                    .collect();
                arms.push(tir::Arm { pat: tir::Pat::Wild, guard: None, body: array(&[]) });
                let decl = mk(tir::ExprKind::Field(info, decl_field), Ty::Int(IntTy::U64), span);
                Some(mk(tir::ExprKind::Match(Box::new(decl), arms), ty, span))
            }
        }
    }

    /// The body of `for pattern in x.get_all<A>() { .. }` on a value read at run time, rewritten for the array of
    /// options the query then gives: `if let Option.Some(pattern) = item { .. }`. `None` for every other loop.
    pub(super) fn for_all_annotations(
        &mut self,
        pattern: &ast::Pattern,
        iter: &ast::Expr,
        body: &ast::Block,
    ) -> Option<(ast::Pattern, ast::Block)> {
        let ast::ExprKind::Call(callee, _) = &iter.kind else { return None };
        let (base, Query::GetAll, Some(_)) = self.annotation_query_parts(callee, false)? else { return None };
        // A declaration the checker knows gives the array of values itself.
        if self.reflect_var(base).is_some()
            || self.type_path(base).is_some()
            || self.function_decl(base).is_some()
            || self.qualified_type(base).is_some()
        {
            return None;
        }
        self.looped_query = Some(iter.span);
        let span = pattern.span;
        let ident = |name: &str| ast::Ident { name: name.to_string(), span };
        let item = ident("__annotation");
        let some = ast::Pattern {
            kind: ast::PatternKind::TupleStruct(vec![ident("Option"), ident("Some")], vec![pattern.clone()]),
            span,
        };
        let mut then_block = body.clone();
        then_block.stmts.push(ast::Stmt::Expr(ast::Expr { kind: ast::ExprKind::Unit, span }));
        let unwrapped = ast::ExprKind::IfLet {
            pattern: some,
            scrutinee: Box::new(ast::Expr {
                kind: ast::ExprKind::Name { name: item.clone(), args: Vec::new() },
                span,
            }),
            then_block,
            else_expr: None,
        };
        let looped = ast::Block {
            stmts: vec![ast::Stmt::Expr(ast::Expr { kind: unwrapped, span: body.span })],
            span: body.span,
        };
        let pattern = ast::Pattern { kind: ast::PatternKind::Binding { name: item, mutable: false }, span };
        Some((pattern, looped))
    }

    /// The uses of `annotation` written so far, by declaration, each in source order, for a look-up at run time. A
    /// library's body is kept, so the check remembers what it asked for and checks the library again with a program
    /// that writes more of them.
    fn annotations_by_declaration(&mut self, annotation: usize) -> Vec<(u64, Vec<tir::ConstId>)> {
        let declared = self.globals.annotation_uses.len();
        let layer = self.globals.packages.len() - 1;
        self.globals.value_queries.borrow_mut().push((annotation, declared, layer));
        let mut found: Vec<(u64, Vec<tir::ConstId>)> = Vec::new();
        let mut at = std::collections::HashMap::new();
        for u in self.globals.annotation_uses.iter().filter(|u| u.annotation == annotation) {
            let index = *at.entry(u.decl).or_insert_with(|| {
                found.push((u.decl, Vec::new()));
                found.len() - 1
            });
            found[index].1.push(u.value);
        }
        found
    }

    /// `has<A>()` on a declaration the checker knows, for the conditions of RFL11. `None` when the call is not one,
    /// or asks about a value read at run time or a type parameter of a symbolic check.
    pub(super) fn annotation_has_known(&mut self, callee: &ast::Expr) -> Option<bool> {
        let (base, query, annotation) = self.annotation_query_parts(callee, true)?;
        if query != Query::Has {
            return None;
        }
        let annotation = annotation?;
        if let Some(item) = self.reflect_var(base) {
            let decl = DeclId::Key(item_decl(item)?);
            return Some(self.annotation_on(annotation, decl).is_some());
        }
        if let Some(func) = self.function_decl(base) {
            return Some(self.annotation_on(annotation, func).is_some());
        }
        let ty = self.queried_type(base)?;
        if self.globals.ty_has_param(&ty) {
            return None;
        }
        let decl = self.type_decl(&ty).map(DeclId::Key);
        Some(decl.is_some_and(|d| self.annotation_on(annotation, d).is_some()))
    }

    /// The type a query's base names, through a module path too (`shapes.Square`).
    fn queried_type(&mut self, base: &ast::Expr) -> Option<Ty> {
        match self.type_path(base) {
            Some(PathTy::Ty(ty)) => Some(ty),
            Some(_) => None,
            None => self.qualified_type(base),
        }
    }

    /// The function a query's base names, by its declaration.
    fn function_decl(&self, base: &ast::Expr) -> Option<DeclId> {
        let func = match self.named_function(base)? {
            Global::Func(f) => f,
            Global::Generic(g) => self.globals.generic_fns[g].identity,
            _ => return None,
        };
        Some(DeclId::Func(self.globals.fn_spans[func.0]))
    }

    /// For `X.get<A>` on a declaration the checker knows that carries `A`, or on a type parameter: `A` and what
    /// carries it.
    pub(super) fn known_annotation(&mut self, callee: &ast::Expr) -> Option<(usize, Carrier)> {
        let (base, Query::Get, Some(annotation)) = self.annotation_query_parts(callee, false)? else { return None };
        let decl = if let Some(item) = self.reflect_var(base) {
            DeclId::Key(item_decl(item)?)
        } else if let Some(func) = self.function_decl(base) {
            func
        } else {
            let ty = self.queried_type(base)?;
            if self.globals.ty_has_param(&ty) {
                return Some((annotation, Carrier::Param(ty.to_string())));
            }
            DeclId::Key(self.type_decl(&ty)?)
        };
        Some((annotation, Carrier::Declaration(self.annotation_on(annotation, decl)?)))
    }

    /// The parts of `base.has<A>`, `base.get<A>`, or `base.get_all<A>`: the base, the question, and the annotation, or `None`
    /// inside when `A` names no annotation (reported). `None` when the callee is not of that form, or `A` is not a
    /// single name with no annotation of that name and the call can still be an ordinary method. `report` is false
    /// when the same callee was already checked.
    fn annotation_query_parts<'e>(
        &mut self,
        callee: &'e ast::Expr,
        report: bool,
    ) -> Option<(&'e ast::Expr, Query, Option<usize>)> {
        let ast::ExprKind::TypeArgs(inner, targs) = &callee.kind else { return None };
        let ast::ExprKind::Field(base, member) = &inner.kind else { return None };
        let query = match member.name.as_str() {
            "has" => Query::Has,
            "get" => Query::Get,
            "get_all" => Query::GetAll,
            _ => return None,
        };
        let [targ] = targs.as_slice() else { return None };
        let ast::TypeKind::Path(segments) = &targ.kind else { return None };
        let [segment] = segments.as_slice() else { return None };
        if !segment.args.is_empty() {
            return None;
        }
        match self.globals.modules[self.module].annotations.get(&segment.name.name) {
            Some(&annotation) => Some((base, query, Some(annotation))),
            // Not an annotation: an ordinary method, unless the base is something only annotations are read from.
            None if report
                && (self.reflect_var(base).is_some()
                    || self.type_path(base).is_some()
                    || self.function_decl(base).is_some()) =>
            {
                self.diags.error(
                    Code::INVALID_ANNOTATION,
                    segment.name.span,
                    format!("no annotation `{}` is in scope", segment.name.name),
                );
                Some((base, query, None))
            }
            None => None,
        }
    }

    /// What a query's base stands for: a known declaration, or a `FieldInfo`/`VariantInfo` value.
    fn annotation_subject(&mut self, base: &ast::Expr, span: Span) -> Option<Subject> {
        if let Some(item) = self.reflect_var(base) {
            return match item_decl(item) {
                Some(decl) => Some(Subject::Known(Some(DeclId::Key(decl)))),
                None => {
                    self.diags.error(
                        Code::INVALID_ANNOTATION,
                        span,
                        "`has` and `get` read the annotations of a declaration; a type argument has none",
                    );
                    Some(Subject::Known(None))
                }
            };
        }
        if let Some(path) = self.type_path(base) {
            return Some(Subject::Known(match path {
                PathTy::Ty(ty) if !self.globals.ty_has_param(&ty) => self.type_decl(&ty).map(DeclId::Key),
                _ => None,
            }));
        }
        if let Some(func) = self.function_decl(base) {
            return Some(Subject::Known(Some(func)));
        }
        if let Some(ty) = self.qualified_type(base) {
            return Some(Subject::Known(self.type_decl(&ty).map(DeclId::Key)));
        }
        let value = self.expr(base, None);
        let value = self.auto_deref(value);
        if value.ty == Ty::Error {
            return Some(Subject::Known(None));
        }
        for info in ["FieldInfo", "VariantInfo", "MethodInfo", "MethodParamInfo"] {
            if let Some(ty) = self.globals.std_adt_ty(info)
                && ty == value.ty
                && let Ty::Struct(adt) = &ty
            {
                let index = self.globals.structs[adt.id].fields.iter().position(|f| f.name == "decl")?;
                return Some(Subject::Value(Box::new(value), index));
            }
        }
        self.diags.error(
            Code::INVALID_ANNOTATION,
            base.span,
            format!(
                "`has` and `get` read annotations from a `FieldInfo`, a `VariantInfo`, a `MethodInfo`, a `MethodParamInfo`, a type, or a function, not from a `{}`",
                value.ty
            ),
        );
        Some(Subject::Known(None))
    }

    /// The identity a struct or an enum carries its own annotations under; `None` for any other type.
    pub(super) fn type_decl(&self, ty: &Ty) -> Option<u64> {
        matches!(ty, Ty::Struct(_) | Ty::Enum(_)).then(|| super::reflect::decl_key(&[&self.decl_name(ty)]))
    }

    /// The constant of the annotation `annotation` written on the declaration `decl`, if it carries it: the first,
    /// for a `repeatable` one written more than once.
    fn annotation_on(&self, annotation: usize, decl: DeclId) -> Option<tir::ConstId> {
        self.globals.annotation_uses.iter().find(|u| is_on(u, annotation, decl)).map(|u| u.value)
    }

    /// The constants of every `annotation` written on the declaration `decl`, in source order.
    fn annotations_on(&self, annotation: usize, decl: DeclId) -> Vec<tir::ConstId> {
        self.globals.annotation_uses.iter().filter(|u| is_on(u, annotation, decl)).map(|u| u.value).collect()
    }
}

/// Whether `u` is a use of `annotation` on the declaration `decl`.
fn is_on(u: &AnnotationUse, annotation: usize, decl: DeclId) -> bool {
    u.annotation == annotation
        && match decl {
            DeclId::Key(key) => u.decl == key,
            DeclId::Func(name) => u.func == Some(name) && u.param.is_none(),
        }
}

/// The declaration identity of a reflection item. A type argument has none; a parameter of a function type has 0,
/// which carries no annotation.
fn item_decl(item: &ReflectItem) -> Option<u64> {
    match &item.detail {
        Detail::Field { decl, .. }
        | Detail::Variant { decl, .. }
        | Detail::Method { decl, .. }
        | Detail::MethodParam { decl, .. } => Some(*decl),
        Detail::Param { .. } => None,
    }
}
