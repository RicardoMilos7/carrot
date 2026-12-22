//! Annotation fields that take a declaration (`spec/reflection.md`, RFL20-RFL22): checking the type or the function an
//! argument names, the value it becomes, and the names `a.field.Type` a `let` of an annotation's value makes known.
//!
//! An argument is resolved as a name, in the module it is written in, and never evaluated: a type becomes a `TypeRef`
//! literal, and a function becomes a closure that captures nothing and calls it, like any function value.

use super::annotations::Carrier;
use super::{FnCx, error_expr, mk};
use crate::annotations::{DeclField, DeclFieldKind};
use crate::generics::{Bound, Request};
use crate::globals::{Global, Globals};
use crate::resolve::ty_has_error;
use carrot_diag::{Code, Diagnostics, Span};
use carrot_syntax::ast;
use carrot_tir::{self as tir, FnSig, FuncId, IntTy, Ty};

/// What an argument for a declaration field names.
enum Operand<'e> {
    /// `Option.None`.
    Nothing,
    Declaration(&'e ast::Expr),
}

/// The field an argument is for: the annotation's name, the field's name, and what it takes.
pub(super) struct FieldRef<'a> {
    pub annotation: &'a str,
    pub name: &'a str,
    pub takes: &'a DeclField,
}

impl FieldRef<'_> {
    fn subject(&self) -> String {
        format!("field `{}` of `{}`", self.name, self.annotation)
    }
}

/// The declaration an argument names, with `Option.Some(...)` and `Option.None` taken off for an optional field.
fn operand(e: &ast::Expr, optional: bool) -> Operand<'_> {
    if optional {
        let (head, args) = match &e.kind {
            ast::ExprKind::Call(callee, args) => (&**callee, args.as_slice()),
            _ => (e, &[][..]),
        };
        let variant = match &head.kind {
            ast::ExprKind::Target(name) => Some(name.name.as_str()),
            ast::ExprKind::Field(base, name) if matches!(&base.kind, ast::ExprKind::Name { name, .. } if name.name == "Option") => {
                Some(name.name.as_str())
            }
            _ => None,
        };
        match (variant, args) {
            (Some("None"), []) => return Operand::Nothing,
            (Some("Some"), [arg]) => return Operand::Declaration(&arg.expr),
            _ => {}
        }
    }
    Operand::Declaration(e)
}

/// The type an expression spells, when it is written like one: `Counter`, `shapes.Square`, `Pair<i32, bool>`.
fn written_type(e: &ast::Expr) -> Option<ast::Type> {
    let segments = |e: &ast::Expr| match written_type(e)?.kind {
        ast::TypeKind::Path(segments) => Some(segments),
        _ => None,
    };
    let kind = match &e.kind {
        ast::ExprKind::Name { name, args } => {
            ast::TypeKind::Path(vec![ast::PathSegment { name: name.clone(), args: args.clone() }])
        }
        ast::ExprKind::Field(base, name) => {
            let mut path = segments(base)?;
            path.push(ast::PathSegment { name: name.clone(), args: Vec::new() });
            ast::TypeKind::Path(path)
        }
        ast::ExprKind::TypeArgs(base, args) => {
            let mut path = segments(base)?;
            path.last_mut()?.args = args.clone();
            ast::TypeKind::Path(path)
        }
        _ => return None,
    };
    Some(ast::Type { kind, span: e.span })
}

/// The argument written for each field of an annotation, by position and then by name. What is wrong with the
/// arguments is reported where the annotation's value is checked.
fn written_args<'e>(a: &'e ast::Annotation, fields: &[String]) -> Vec<Option<&'e ast::Expr>> {
    let mut out = vec![None; fields.len()];
    let mut positional = 0;
    for arg in &a.args {
        let slot = match &arg.name {
            Some(name) => fields.iter().position(|f| *f == name.name),
            None => {
                positional += 1;
                Some(positional - 1)
            }
        };
        if let Some(slot) = slot.and_then(|i| out.get_mut(i)) {
            slot.get_or_insert(&arg.expr);
        }
    }
    out
}

/// A signature as a declaration writes it: `fn(i32): String`.
fn signature_text(sig: &FnSig) -> String {
    let params: Vec<String> = sig.params.iter().map(Ty::to_string).collect();
    match &*sig.ret {
        Ty::Unit => format!("fn({})", params.join(", ")),
        ret => format!("fn({}): {ret}", params.join(", ")),
    }
}

impl Globals {
    /// The type the argument `e`, written in `module`, names for a declaration field: `None` when it names nothing
    /// (`Option.None`), and `Error` when it is wrong, which `diags` says.
    fn annotation_arg_type(
        &self,
        e: &ast::Expr,
        optional: bool,
        module: usize,
        what: &str,
        diags: &mut Diagnostics,
    ) -> Option<(Ty, Span)> {
        let e = match operand(e, optional) {
            Operand::Nothing => return None,
            Operand::Declaration(e) => e,
        };
        let Some(written) = written_type(e) else {
            diags
                .error(Code::INVALID_ANNOTATION, e.span, format!("{what} takes the name of a type, not a value"))
                .label(e.span, "not a type");
            return Some((Ty::Error, e.span));
        };
        if let ast::ExprKind::Name { name, .. } = &e.kind
            && self.type_name(module, &name.name).is_none()
            && let Some(value) = self.value(module, &name.name)
        {
            let is = match value {
                Global::Func(_) | Global::Generic(_) => "a function",
                _ => "a value",
            };
            diags
                .error(Code::INVALID_ANNOTATION, e.span, format!("`{}` is {is}, but {what} takes a type", name.name))
                .label(e.span, format!("{is}, not a type"));
            return Some((Ty::Error, e.span));
        }
        Some((self.resolve_type(&written, None, module, diags), e.span))
    }
}

impl FnCx<'_> {
    /// The types the fields of an annotation that take one were given, each from its argument or its default, as
    /// `(field index, type, where it is written)`; a field that names nothing is left out. A default uses the names of
    /// the module that declares the annotation, and what is wrong with it is reported there, not here.
    pub(super) fn annotation_arg_types(
        &mut self,
        index: usize,
        given: &[Option<&ast::Expr>],
    ) -> Vec<(usize, Ty, Span)> {
        let info = &self.globals.annotations[index];
        let fields = &self.globals.structs[info.value].fields;
        let mut types = Vec::new();
        for (i, takes) in info.decl_fields.iter().enumerate() {
            let Some(takes) = takes.as_ref().filter(|t| t.kind != DeclFieldKind::Fn) else { continue };
            let Some(field) = fields.get(i) else { continue };
            let what = format!("field `{}` of `{}`", field.name, info.name);
            let found = match (given[i], info.defaults[i]) {
                (Some(arg), _) => self.globals.annotation_arg_type(arg, takes.optional, self.module, &what, self.diags),
                (None, Some(default)) => {
                    let (module, init) = &self.globals.const_inits[default.0];
                    let mut quiet = Diagnostics::default();
                    self.globals.annotation_arg_type(init, takes.optional, *module, &what, &mut quiet)
                }
                (None, None) => None,
            };
            types.extend(found.map(|(ty, span)| (i, ty, span)));
        }
        types
    }

    /// Checks that `ty`, named at `span`, is of the kind a field takes and implements what it requires (RFL21).
    /// `siblings` gives the type of each field that takes one, by the field's name. Gives whether it does.
    pub(super) fn check_annotation_type(
        &mut self,
        field: &FieldRef<'_>,
        ty: &Ty,
        span: Span,
        siblings: &[(String, Ty)],
    ) -> bool {
        if ty_has_error(ty) {
            return false;
        }
        let what = field.subject();
        let wanted = match field.takes.kind {
            DeclFieldKind::Struct if !matches!(ty, Ty::Struct(_)) => Some("a struct"),
            DeclFieldKind::Enum if !matches!(ty, Ty::Enum(_)) => Some("an enum"),
            _ => None,
        };
        if let Some(wanted) = wanted {
            let is = match ty {
                Ty::Struct(_) => "a struct",
                Ty::Enum(_) => "an enum",
                _ => "a built-in type",
            };
            self.diags
                .error(Code::INVALID_ANNOTATION, span, format!("`{ty}` is {is}, but {what} takes {wanted}"))
                .label(span, format!("{is}, not {wanted}"))
                .label(field.takes.span, "the field's type");
            return false;
        }
        // A constraint that names a field whose own type failed says nothing more.
        let unmet = |bounds: &[Bound]| {
            bounds
                .iter()
                .find(|b| {
                    !siblings.iter().any(|(name, t)| ty_has_error(t) && self.globals.bound_mentions(b, name))
                        && !self.globals.satisfies_with(ty, b, &[], siblings)
                })
                .cloned()
        };
        let mut failed = Vec::new();
        for alternative in &field.takes.bounds {
            match unmet(alternative) {
                Some(bound) => failed.push(bound),
                None => return true,
            }
        }
        let Some(first) = failed.first() else { return true };
        // The message names the type another field was given, not the field.
        let siblings: Vec<(String, Ty)> = siblings.iter().filter(|(_, t)| !ty_has_error(t)).cloned().collect();
        let named = |b: &Bound| self.globals.subst_bound(b, &siblings);
        let (code, message) = if failed.len() == 1 {
            self.globals.unmet_bound(ty, &named(first), &siblings, &[], &what)
        } else {
            let names: Vec<String> = field
                .takes
                .bounds
                .iter()
                .map(|all| {
                    let all: Vec<String> = all.iter().map(|b| self.globals.bound_name(&named(b))).collect();
                    format!("`{}`", all.join(" + "))
                })
                .collect();
            let message = format!("`{ty}` implements none of {}, and {what} requires one of them", names.join(", "));
            (Code::BOUND_NOT_SATISFIED, message)
        };
        self.diags
            .error(code, span, message)
            .label(span, "does not meet the field's constraint")
            .label(field.takes.span, "required here");
        false
    }

    /// The `TypeRef` that records `ty` (RFL22).
    fn type_ref(&mut self, ty: &Ty, span: Span) -> tir::Expr {
        let Some(info) = self.globals.std_adt_ty("TypeRef") else { return error_expr(span) };
        let Ty::Struct(adt) = &info else { return error_expr(span) };
        let names: Vec<String> = self.globals.structs[adt.id].fields.iter().map(|f| f.name.clone()).collect();
        let mut fields = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let value = match name.as_str() {
                "name" => self.text_lit(&super::reflect::short_type_name(&ty.to_string()), span),
                "path" => self.text_lit(&self.full_type_path(ty), span),
                "kind" => self.kind_value(ty, span),
                _ => {
                    let decl = self.type_decl(ty).unwrap_or(0);
                    mk(tir::ExprKind::Int(i128::from(decl)), Ty::Int(IntTy::U64), span)
                }
            };
            fields.push((i, value));
        }
        mk(tir::ExprKind::Struct(fields), info, span)
    }

    /// Wraps the value of a declaration field in `Option` when the field is optional. `None` is `Option.None`.
    fn annotation_option(value: Option<tir::Expr>, field: &FieldRef<'_>, ty: &Ty, span: Span) -> tir::Expr {
        match value {
            Some(e) if e.ty == Ty::Error => e,
            Some(e) if field.takes.optional => mk(tir::ExprKind::Variant(1, vec![(0, e)]), ty.clone(), span),
            Some(e) => e,
            None => mk(tir::ExprKind::Variant(0, Vec::new()), ty.clone(), span),
        }
    }

    /// The value of a field that takes a type, from the type it was given (`None` for `Option.None`).
    pub(super) fn annotation_type_value(
        &mut self,
        field: &FieldRef<'_>,
        given: Option<(&Ty, Span)>,
        siblings: &[(String, Ty)],
        ty: &Ty,
        span: Span,
    ) -> tir::Expr {
        let value = given.map(|(named, at)| {
            if self.check_annotation_type(field, named, at, siblings) {
                self.type_ref(named, at)
            } else {
                error_expr(at)
            }
        });
        Self::annotation_option(value, field, ty, span)
    }

    /// The value of a field that takes a function, from its argument (RFL20).
    pub(super) fn annotation_fn_value(&mut self, field: &FieldRef<'_>, arg: &ast::Expr, ty: &Ty) -> tir::Expr {
        let value = match operand(arg, field.takes.optional) {
            Operand::Nothing => None,
            Operand::Declaration(e) => {
                let payload = self.globals.option_payload(ty).filter(|_| field.takes.optional);
                let want = payload.unwrap_or_else(|| ty.clone());
                Some(self.annotation_fn(field, e, &want))
            }
        };
        Self::annotation_option(value, field, ty, arg.span)
    }

    /// The function `e` names, as a value of the closure type `want`. The argument must be the function's name: the
    /// annotation records which function it is, and nothing runs while the program is compiled.
    fn annotation_fn(&mut self, field: &FieldRef<'_>, e: &ast::Expr, want: &Ty) -> tir::Expr {
        let what = field.subject();
        let Ty::Fn { sig: want_sig, .. } = want else { return error_expr(e.span) };
        let (head, type_args) = match &e.kind {
            ast::ExprKind::Name { args, .. } => (e, args.as_slice()),
            ast::ExprKind::TypeArgs(head, args) if matches!(head.kind, ast::ExprKind::Field(..)) => {
                (&**head, args.as_slice())
            }
            ast::ExprKind::Field(..) => (e, &[][..]),
            _ => {
                let d = self.diags.error(
                    Code::INVALID_ANNOTATION,
                    e.span,
                    format!("{what} takes the name of a function, not a value"),
                );
                let d = d.label(e.span, "not a function's name").label(field.takes.span, "the field's type");
                if matches!(e.kind, ast::ExprKind::Call(..)) {
                    d.help("write the function's name without calling it: an annotation records it and never runs it");
                } else if matches!(e.kind, ast::ExprKind::Closure { .. }) {
                    d.help("declare a function with this body and write its name here");
                }
                return error_expr(e.span);
            }
        };
        let found = match self.named_function(head) {
            Some(Global::Func(f)) if type_args.is_empty() => Some(f),
            Some(Global::Func(_)) => {
                let message = "this function is not generic, so it takes no type arguments";
                self.diags.error(Code::TYPE_MISMATCH, e.span, message);
                return error_expr(e.span);
            }
            Some(Global::Generic(g)) => match self.annotation_fn_instance(g, head, type_args, e.span) {
                Some(f) => Some(f),
                None => return error_expr(e.span),
            },
            _ => None,
        };
        // The signature is compared before the value is made, so a difference is reported as one even for a function
        // that could not be a closure value at all.
        if let Some(f) = found {
            let sig = &self.globals.sigs[f.0];
            let params: Vec<Ty> = sig.params.iter().map(super::fnvalue::value_param_ty).collect();
            let ret = Box::new(sig.ret.clone());
            let known = !params.iter().chain([&*ret]).any(ty_has_error) && !ty_has_error(want);
            if known && (params != want_sig.params || ret != want_sig.ret) {
                let has = signature_text(&FnSig { params, ret, ..(**want_sig).clone() });
                let message = format!("this function is `{has}`, but {what} takes `{}`", signature_text(want_sig));
                self.diags
                    .error(Code::TYPE_MISMATCH, e.span, message)
                    .label(e.span, "its signature does not match")
                    .label(self.globals.fn_spans[f.0], "declared here")
                    .label(field.takes.span, "the field's type");
                return error_expr(e.span);
            }
        }
        let value = match found {
            Some(f) if !type_args.is_empty() => self.function_value(f, e.span),
            _ => self.expr(e, Some(want)),
        };
        if value.ty == Ty::Error {
            return value;
        }
        if found.is_none() || !matches!(&value.ty, Ty::Fn { .. }) {
            let message = format!("this is a value of type `{}`, but {what} takes the name of a function", value.ty);
            self.diags
                .error(Code::INVALID_ANNOTATION, e.span, message)
                .label(e.span, "not a function's name")
                .label(field.takes.span, "the field's type");
            return error_expr(e.span);
        }
        tir::Expr { ty: want.clone(), ..value }
    }

    /// The function or other module value a path names: `initial_count` or `factories.initial_count`.
    pub(super) fn named_function(&self, e: &ast::Expr) -> Option<Global> {
        match &e.kind {
            ast::ExprKind::Name { name, .. } if self.lookup(&name.name).is_none() => {
                self.globals.value(self.module, &name.name)
            }
            ast::ExprKind::Field(base, name) => {
                let (module, item) = self.module_member(base, name)?;
                self.globals.value(module, &item.name)
            }
            _ => None,
        }
    }

    /// The instance of the generic function `g` for the written type arguments. A generic function names no single
    /// declaration without them, so leaving them out is an error, not something the field's signature decides.
    fn annotation_fn_instance(
        &mut self,
        g: usize,
        head: &ast::Expr,
        type_args: &[ast::Type],
        span: Span,
    ) -> Option<FuncId> {
        let globals = self.globals;
        let info = &globals.generic_fns[g];
        let name = info.name.rsplit('.').next().unwrap_or(&info.name);
        if globals.is_pcm_projection(g) {
            self.diags.error(
                Code::PCM_PROJECTION,
                span,
                format!("`{name}` must be called directly with a literal closure"),
            );
            return None;
        }
        if let ast::ExprKind::Field(base, item) = &head.kind
            && let Some((module, _)) = self.module_member(base, item)
        {
            self.check_value_visibility(module, &item.name, item.span);
        }
        if info.hidden || !info.preds.is_empty() {
            self.diags
                .error(
                    Code::TYPE_MISMATCH,
                    span,
                    format!("`{name}` cannot be named here: its instances depend on a call"),
                )
                .help("declare a function without type parameters that calls it, and name that one");
            return None;
        }
        if type_args.len() != info.params.len() {
            let message = if type_args.is_empty() {
                format!("`{name}` is generic, so its name alone does not say which function it is")
            } else {
                format!("`{name}` has {} type parameter(s), not {}", info.params.len(), type_args.len())
            };
            let usage = format!("write its type arguments, as in `{name}<{}>`", info.params.join(", "));
            self.diags
                .error(Code::TYPE_MISMATCH, span, message)
                .label(span, usage)
                .label(globals.fn_spans[info.identity.0], "declared here");
            return None;
        }
        let targs: Vec<Ty> = type_args.iter().map(|t| globals.resolve_type(t, None, self.module, self.diags)).collect();
        if targs.iter().any(ty_has_error) {
            return None;
        }
        let subst: Vec<(String, Ty)> = info.params.iter().cloned().zip(targs.iter().cloned()).collect();
        for ((param, t), bounds) in info.params.iter().zip(&targs).zip(&info.bounds) {
            for b in bounds {
                if !globals.satisfies_with(t, b, &[], &subst) {
                    let (code, message) = globals.unmet_bound(t, b, &subst, &[], &format!("`{param}` of `{name}`"));
                    self.diags.error(code, span, message);
                    return None;
                }
            }
        }
        if let Some(&f) = globals.fn_instances.get(&(g, targs.clone())) {
            return Some(f);
        }
        let declared = globals.fn_spans[info.identity.0];
        if self.check_instantiation_depth(&targs, None, span, "function", name, Some(declared)) {
            globals.request_at(Request::Func(g, targs), span);
        }
        None
    }

    /// The value of the hidden constant `#Name.field` that holds the default of a field that takes a declaration. The
    /// default is checked here, where it is declared, except for a constraint that names another field, whose type
    /// each use decides.
    pub(super) fn annotation_field_default(&mut self, constant: &str, e: &ast::Expr, ty: &Ty) -> tir::Expr {
        let globals = self.globals;
        let found = constant.strip_prefix('#').and_then(|c| c.split_once('.')).and_then(|(annotation, field)| {
            let info = globals.annotations.iter().find(|a| a.module == self.module && a.name == annotation)?;
            let at = globals.structs[info.value].fields.iter().position(|f| f.name == field)?;
            Some((info, info.decl_fields[at].as_ref()?, field))
        });
        let Some((info, takes, name)) = found else { return error_expr(e.span) };
        let field = FieldRef { annotation: &info.name, name, takes };
        if takes.kind == DeclFieldKind::Fn {
            return self.annotation_fn_value(&field, e, ty);
        }
        let given = globals.annotation_arg_type(e, takes.optional, self.module, &field.subject(), self.diags);
        let siblings: Vec<(String, Ty)> = globals.structs[info.value]
            .fields
            .iter()
            .zip(&info.decl_fields)
            .filter(|(_, d)| d.as_ref().is_some_and(|d| d.kind != DeclFieldKind::Fn))
            .map(|(f, _)| {
                let ty = given.as_ref().filter(|_| f.name == name).map_or(Ty::Error, |(ty, _)| ty.clone());
                (f.name.clone(), ty)
            })
            .collect();
        self.annotation_type_value(&field, given.as_ref().map(|(t, s)| (t, *s)), &siblings, ty, e.span)
    }

    /// After `let a = X.get<A>().unwrap()`, where `X` is a declaration the checker knows: makes `a.field.Type` name the
    /// type each field was given (RFL22). In a symbolic check `X` is a type parameter, and each `a.field.Type` is an
    /// opaque type with the interfaces the field requires.
    pub(super) fn bind_annotation_types(&mut self, pattern: &ast::Pattern, init: &ast::Expr) {
        let ast::PatternKind::Binding { name, mutable: false } = &pattern.kind else { return };
        let ast::ExprKind::Call(unwrap, _) = &init.kind else { return };
        let ast::ExprKind::Field(get, method) = &unwrap.kind else { return };
        let ast::ExprKind::Call(query, args) = &get.kind else { return };
        if !args.is_empty() || !matches!(method.name.as_str(), "unwrap" | "expect") {
            return;
        }
        let Some(local) = self.lookup(&name.name) else { return };
        let Some((index, carrier)) = self.known_annotation(query) else { return };
        let globals = self.globals;
        let info = &globals.annotations[index];
        let names: Vec<String> = globals.structs[info.value].fields.iter().map(|f| f.name.clone()).collect();
        let fields: Vec<(usize, &DeclField)> = info
            .decl_fields
            .iter()
            .enumerate()
            .filter_map(|(i, d)| d.as_ref().filter(|d| d.kind != DeclFieldKind::Fn).map(|d| (i, d)))
            .collect();
        let mut known = Vec::new();
        match carrier {
            Carrier::Declaration(value) => {
                let (module, value) = &globals.const_inits[value.0];
                let module = *module;
                let ast::ExprKind::AnnotationValue(a) = &value.kind else { return };
                let given = written_args(a, &names);
                for (i, takes) in fields {
                    // What is wrong with an argument was reported where it is written.
                    let mut quiet = Diagnostics::default();
                    let written = given[i].map(|e| (module, e)).or_else(|| {
                        info.defaults[i].map(|d| {
                            let (module, e) = &globals.const_inits[d.0];
                            (*module, &**e)
                        })
                    });
                    let ty = written
                        .and_then(|(module, e)| globals.annotation_arg_type(e, takes.optional, module, "", &mut quiet))
                        .map(|(ty, _)| ty);
                    known.push((names[i].clone(), ty.is_some()));
                    if let Some(ty) = ty {
                        self.subst.push((format!("{}.{}.Type", name.name, names[i]), ty));
                    }
                }
            }
            Carrier::Param(param) => {
                let opaque = |field: &str| Ty::Param(format!("{param}.{}.{field}", info.name).into());
                let siblings: Vec<(String, Ty)> =
                    fields.iter().map(|(i, _)| (names[*i].clone(), opaque(&names[*i]))).collect();
                for (i, takes) in fields {
                    // One of several alternatives holds, and which one is not known, so none gives the body anything.
                    if let [bounds] = takes.bounds.as_slice() {
                        let bounds = bounds.iter().map(|b| globals.subst_bound(b, &siblings)).collect();
                        self.bounds.push((format!("{param}.{}.{}", info.name, names[i]), bounds));
                    }
                    self.subst.push((format!("{}.{}.Type", name.name, names[i]), opaque(&names[i])));
                }
            }
        }
        self.annotation_vars.insert(local, known);
    }

    /// `a.field` of an annotation's value bound by a `let`: the variable's name, the field's, and the local.
    fn annotation_var<'e>(&self, e: &'e ast::Expr) -> Option<(&'e str, &'e str, Option<tir::LocalId>)> {
        let ast::ExprKind::Field(base, field) = &e.kind else { return None };
        let ast::ExprKind::Name { name, args } = &base.kind else { return None };
        args.is_empty().then(|| (name.name.as_str(), field.name.as_str(), self.lookup(&name.name)))
    }

    /// The type `e.Type` names when `e` is `a.field` of an annotation's value (RFL22).
    pub(super) fn annotation_field_type(&self, e: &ast::Expr) -> Option<Ty> {
        let (var, field, local) = self.annotation_var(e)?;
        // Another local of the same name hides it. In a closure the variable is the enclosing function's.
        if local.is_some_and(|l| !self.annotation_vars.contains_key(&l)) {
            return None;
        }
        let key = format!("{var}.{field}.Type");
        self.subst.iter().rev().find(|(n, _)| *n == key).map(|(_, ty)| ty.clone())
    }

    /// `a.field.is_some` and `a.field.is_none` of an optional field that takes a type: the answer, which a condition
    /// may be decided by (RFL11).
    pub(super) fn annotation_field_given(&self, callee: &ast::Expr) -> Option<bool> {
        let ast::ExprKind::Field(base, method) = &callee.kind else { return None };
        let wants = match method.name.as_str() {
            "is_some" => true,
            "is_none" => false,
            _ => return None,
        };
        let (_, field, local) = self.annotation_var(base)?;
        let fields = self.annotation_vars.get(&local?)?;
        fields.iter().find(|(name, _)| name == field).map(|(_, given)| *given == wants)
    }
}
