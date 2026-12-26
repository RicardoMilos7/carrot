//! Reflection (`spec/reflection.md`): the members `Type.name`, `.size`, `.align`, `.fields`, `.variants`, `.methods`,
//! `.kind`, `.path`, `.params`, and `.len`, the type-valued members `item.Type`, `method.Return`, and `Type.Element`,
//! the unrolled `for` over those lists (a variant's `fields` and a method's `params` among them), the computed field
//! access `x.{name}`, and the conditions on type facts that are decided while a body is checked (RFL11).
//!
//! The members are ordinary compile-time values: `Type.fields` is an array of the standard library's `FieldInfo`
//! structs, built from the declaration. A reflection `for` is unrolled here, while the body is checked, because
//! `x.{field.name}` has a type only once the name is known: each copy of the body is checked with the loop variable
//! standing for that item's literal value (RFL4, RFL5).

use super::{FnCx, LoopScope, PathTy, error_expr, mk};
use carrot_diag::{Code, Span};
use carrot_syntax::ast;
use carrot_tir::{self as tir, IntTy, LocalKind, Ty};
use std::collections::HashMap;

/// The names every type reserves for its reflection members (RFL3).
pub(crate) const RESERVED_MEMBERS: [&str; 10] =
    ["name", "size", "align", "fields", "variants", "methods", "kind", "path", "params", "len"];

/// What one reflection item describes, beyond its name and index.
#[derive(Clone)]
pub(super) enum Detail {
    /// A field of a struct, an element of a tuple, or a field of a variant's payload.
    Field {
        /// The field's type: what `item.Type` names.
        ty: Ty,
        /// The struct or tuple type the field is a member of, for its offset. A variant's payload is laid out as
        /// the tuple of its field types.
        owner: Ty,
        is_pub: bool,
        doc: Option<String>,
        decl: u64,
    },
    /// A variant of an enum.
    Variant { arity: usize, is_tuple: bool, fields: Vec<ReflectItem>, decl: u64 },
    /// A type argument of a generic instance.
    Param {
        /// The argument: what `item.Type` names.
        ty: Ty,
    },
    /// A method or associated function of the type's own blocks (RFL23).
    Method {
        /// The result type: what `item.Return` names.
        ret: Ty,
        /// A variant of `Receiver`.
        receiver: &'static str,
        params: Vec<ReflectItem>,
        is_generic: bool,
        is_pub: bool,
        doc: Option<String>,
        decl: u64,
    },
    /// A parameter of a method or of a function type (RFL24, RFL26).
    MethodParam {
        /// The type with a reference removed: what `item.Type` names.
        ty: Ty,
        /// A variant of `ParamConvention`.
        convention: &'static str,
        has_default: bool,
        /// 0 for a parameter of a function type, which has no declaration.
        decl: u64,
    },
}

/// One item of `Type.fields`, `Type.variants`, `Type.params`, or `Type.methods`, as the checker holds it while a
/// reflection `for` is unrolled.
#[derive(Clone)]
pub(super) struct ReflectItem {
    /// `FieldInfo`, `VariantInfo`, `ParamInfo`, `MethodInfo`, or `MethodParamInfo`.
    info: Ty,
    name: String,
    index: usize,
    pub(super) detail: Detail,
}

impl ReflectItem {
    /// The type `item.Type` names: a field's or parameter's type, or a type argument. `None` for a variant and a method.
    pub(super) fn item_ty(&self) -> Option<&Ty> {
        match &self.detail {
            Detail::Field { ty, .. } | Detail::Param { ty } | Detail::MethodParam { ty, .. } => Some(ty),
            Detail::Variant { .. } | Detail::Method { .. } => None,
        }
    }

    /// The type `item.Return` names: a method's result type.
    fn return_ty(&self) -> Option<&Ty> {
        match &self.detail {
            Detail::Method { ret, .. } => Some(ret),
            _ => None,
        }
    }
}

/// The loop variables of the unrolled `for` bodies being checked: each stands for one item's literal.
pub(super) type ReflectBindings = HashMap<tir::LocalId, ReflectItem>;

/// A value the checker knows while it checks a body, for the conditions of RFL11.
#[derive(Clone, PartialEq)]
pub(super) enum Known {
    Bool(bool),
    Int(i128),
    Str(String),
    /// A variant of `TypeKind`, `Receiver`, or `ParamConvention`, by the enum's name and its own.
    Variant(&'static str, String),
}

/// A stable identity of a declaration (a field, a variant, or a type), built from its qualified name and member
/// path. `FieldInfo.decl` and `VariantInfo.decl` carry it; annotations are looked up by it (RFL13).
pub(crate) fn decl_key(parts: &[&str]) -> u64 {
    // FNV-1a over the parts, separated by a byte no name contains, so `a.bc` and `ab.c` differ.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.bytes().chain(std::iter::once(0xff)) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    // 0 means "no declaration".
    h.max(1)
}

/// The kind `Type.kind` reports, as the name of a `TypeKind` variant.
pub(super) fn kind_name(ty: &Ty) -> &'static str {
    match ty {
        Ty::Struct(_) => "Struct",
        Ty::Enum(_) => "Enum",
        Ty::Int(_) => "Int",
        Ty::Float(_) => "Float",
        Ty::Bool => "Bool",
        Ty::Char => "Char",
        Ty::Str => "Str",
        Ty::String => "String",
        Ty::Unit => "Unit",
        Ty::Tuple(_) => "Tuple",
        Ty::Array(..) => "Array",
        Ty::Slice(_) => "Slice",
        Ty::Ref { .. } => "Ref",
        Ty::Fn { .. } => "Fn",
        _ => "Other",
    }
}

impl FnCx<'_> {
    pub(super) fn text_lit(&self, s: &str, span: Span) -> tir::Expr {
        let literal = mk(tir::ExprKind::Str(s.to_string()), Ty::Str, span);
        mk(tir::ExprKind::Builtin(tir::Builtin::StringFrom, vec![literal]), Ty::String, span)
    }

    fn usize_lit(n: usize, span: Span) -> tir::Expr {
        mk(tir::ExprKind::Int(n as i128), Ty::Int(IntTy::Usize), span)
    }

    /// The value of `item.member` as an expression, for the members `FieldInfo`, `VariantInfo`, and `ParamInfo`
    /// have. Reading a member of the loop variable gives the member itself, not a field of a temporary struct.
    fn item_member(&self, item: &ReflectItem, member: &str, span: Span) -> Option<tir::Expr> {
        let bool_lit = |b: bool| mk(tir::ExprKind::Bool(b), Ty::Bool, span);
        let decl_lit = |d: u64| mk(tir::ExprKind::Int(i128::from(d)), Ty::Int(IntTy::U64), span);
        match (member, &item.detail) {
            ("name", _) => Some(self.text_lit(&item.name, span)),
            ("index", _) => Some(Self::usize_lit(item.index, span)),
            ("type_name", Detail::Field { ty, .. } | Detail::Param { ty } | Detail::MethodParam { ty, .. }) => {
                Some(self.text_lit(&ty.to_string(), span))
            }
            ("offset", Detail::Field { owner, .. }) => Some(mk(
                tir::ExprKind::LayoutOf { ty: owner.clone(), alignment: false, offset: Some(item.index) },
                Ty::Int(IntTy::Usize),
                span,
            )),
            ("is_pub", Detail::Field { is_pub, .. } | Detail::Method { is_pub, .. }) => Some(bool_lit(*is_pub)),
            ("doc", Detail::Field { doc, .. } | Detail::Method { doc, .. }) => {
                let option = self.globals.option_ty(Ty::String);
                Some(match doc {
                    Some(text) => mk(tir::ExprKind::Variant(1, vec![(0, self.text_lit(text, span))]), option, span),
                    None => mk(tir::ExprKind::Variant(0, Vec::new()), option, span),
                })
            }
            (
                "decl",
                Detail::Field { decl, .. }
                | Detail::Variant { decl, .. }
                | Detail::Method { decl, .. }
                | Detail::MethodParam { decl, .. },
            ) => Some(decl_lit(*decl)),
            ("receiver", Detail::Method { receiver, .. }) => self.std_variant("Receiver", receiver, span),
            ("return_name", Detail::Method { ret, .. }) => Some(self.text_lit(&ret.to_string(), span)),
            ("is_generic", Detail::Method { is_generic, .. }) => Some(bool_lit(*is_generic)),
            ("arity", Detail::Method { params, .. }) => Some(Self::usize_lit(params.len(), span)),
            ("convention", Detail::MethodParam { convention, .. }) => {
                self.std_variant("ParamConvention", convention, span)
            }
            ("has_default", Detail::MethodParam { has_default, .. }) => Some(bool_lit(*has_default)),
            // A method's parameters, like a variant's `fields`: the list exists only on the loop variable.
            ("params", Detail::Method { params, .. }) => {
                let info = self.globals.std_adt_ty("MethodParamInfo")?;
                Some(self.item_array(params, info, span))
            }
            ("arity", Detail::Variant { arity, .. }) => Some(Self::usize_lit(*arity, span)),
            ("is_tuple", Detail::Variant { is_tuple, .. }) => Some(bool_lit(*is_tuple)),
            // A variant's payload, as an array like `Type.fields` (RFL10). It exists only on the loop variable:
            // `VariantInfo` cannot hold an array whose length differs from one variant to the next.
            ("fields", Detail::Variant { fields, .. }) => {
                let info = self.globals.std_adt_ty("FieldInfo")?;
                Some(self.item_array(fields, info, span))
            }
            _ => None,
        }
    }

    /// The literals of `items` as an array of their `info` struct.
    fn item_array(&self, items: &[ReflectItem], info: Ty, span: Span) -> tir::Expr {
        let elems: Vec<tir::Expr> = items.iter().map(|item| self.item_literal(item, span)).collect();
        let len = elems.len() as u64;
        mk(tir::ExprKind::Array(elems), Ty::Array(Box::new(info), len), span)
    }

    /// The variant `name` of the standard library's payload-free enum `of`.
    fn std_variant(&self, of: &str, name: &str, span: Span) -> Option<tir::Expr> {
        let ty @ Ty::Enum(_) = self.globals.std_adt_ty(of)? else { return None };
        let Ty::Enum(adt) = &ty else { return None };
        let index = self.globals.enums[adt.id].variants.iter().position(|v| v.name == name)?;
        Some(mk(tir::ExprKind::Variant(index, Vec::new()), ty.clone(), span))
    }

    /// The compile-time value of `item.member`, for the conditions of RFL11.
    fn item_known(item: &ReflectItem, member: &str) -> Option<Known> {
        Some(match (member, &item.detail) {
            ("name", _) => Known::Str(item.name.clone()),
            ("index", _) => Known::Int(item.index as i128),
            ("type_name", Detail::Field { ty, .. } | Detail::Param { ty } | Detail::MethodParam { ty, .. }) => {
                Known::Str(ty.to_string())
            }
            ("is_pub", Detail::Field { is_pub, .. } | Detail::Method { is_pub, .. }) => Known::Bool(*is_pub),
            ("receiver", Detail::Method { receiver, .. }) => Known::Variant("Receiver", (*receiver).to_string()),
            ("return_name", Detail::Method { ret, .. }) => Known::Str(ret.to_string()),
            ("is_generic", Detail::Method { is_generic, .. }) => Known::Bool(*is_generic),
            ("arity", Detail::Method { params, .. }) => Known::Int(params.len() as i128),
            ("convention", Detail::MethodParam { convention, .. }) => {
                Known::Variant("ParamConvention", (*convention).to_string())
            }
            ("has_default", Detail::MethodParam { has_default, .. }) => Known::Bool(*has_default),
            ("arity", Detail::Variant { arity, .. }) => Known::Int(*arity as i128),
            ("is_tuple", Detail::Variant { is_tuple, .. }) => Known::Bool(*is_tuple),
            _ => return None,
        })
    }

    /// The struct literal of an item's `FieldInfo` (or other info struct), built field by field from the standard
    /// library's declaration.
    fn item_literal(&self, item: &ReflectItem, span: Span) -> tir::Expr {
        let Ty::Struct(adt) = &item.info else { return error_expr(span) };
        let fields = self.globals.structs[adt.id]
            .fields
            .iter()
            .enumerate()
            .filter_map(|(i, f)| self.item_member(item, &f.name, span).map(|e| (i, e)))
            .collect();
        mk(tir::ExprKind::Struct(fields), item.info.clone(), span)
    }

    /// The `TypeKind` value of `ty` (RFL2).
    pub(super) fn kind_value(&mut self, ty: &Ty, span: Span) -> tir::Expr {
        let Some(ref kind_ty @ Ty::Enum(ref adt)) = self.globals.std_adt_ty("TypeKind") else {
            self.diags.error(Code::INVALID_REFLECTION, span, "`kind` needs the standard library's `TypeKind`");
            return error_expr(span);
        };
        let name = kind_name(ty);
        let index = self.globals.enums[adt.id].variants.iter().position(|v| v.name == name).unwrap_or(0);
        mk(tir::ExprKind::Variant(index, Vec::new()), kind_ty.clone(), span)
    }

    /// `Type.name`, `.size`, `.align`, `.fields`, `.variants`, `.methods`, `.kind`, `.path`, `.params`, or `.len`
    /// (RFL2), or `None` when `name` is no reflection member.
    pub(super) fn reflect_member(&mut self, ty: &Ty, name: &ast::Ident, span: Span) -> Option<tir::Expr> {
        let member = name.name.as_str();
        if !RESERVED_MEMBERS.contains(&member) {
            return None;
        }
        if *ty == Ty::Error {
            return Some(error_expr(span));
        }
        Some(match member {
            "name" => mk(tir::ExprKind::Str(short_type_name(&ty.to_string())), Ty::Str, span),
            "path" => mk(tir::ExprKind::Str(self.full_type_path(ty)), Ty::Str, span),
            "size" | "align" => mk(
                tir::ExprKind::LayoutOf { ty: ty.clone(), alignment: member == "align", offset: None },
                Ty::Int(IntTy::Usize),
                span,
            ),
            "kind" => self.kind_value(ty, span),
            "len" => match ty {
                Ty::Array(_, n) => mk(tir::ExprKind::Int(i128::from(*n)), Ty::Int(IntTy::Usize), span),
                // A type parameter has no length until the body is checked for an instance (RFL7).
                Ty::Param(_) => Self::usize_lit(0, span),
                _ => {
                    self.diags.error(
                        Code::INVALID_REFLECTION,
                        name.span,
                        format!("`{ty}` has no `len`: only an array type has a length (spec/reflection.md, RFL2)"),
                    );
                    error_expr(span)
                }
            },
            _ => {
                let Some(items) = self.reflect_items(ty, member, name.span) else { return Some(error_expr(span)) };
                let Some(info) = self.reflect_info_ty(member, ty) else { return Some(error_expr(span)) };
                self.item_array(&items, info, span)
            }
        })
    }

    /// `Type.path` (RFL2): the package's name, then the type as the checker prints it, with its module path and
    /// its arguments (`shapes.geometry.Square`, `app.Pair<i32, app.Leaf>`). A built-in type has no package.
    pub(super) fn full_type_path(&self, ty: &Ty) -> String {
        let package = match ty {
            Ty::Struct(a) => Some(self.globals.struct_pkg[a.id]),
            Ty::Enum(a) => Some(self.globals.enum_pkg[a.id]),
            _ => None,
        };
        let printed = ty.to_string();
        match package.map(|p| &self.globals.packages[p].name) {
            // A dependency's types already print with their package's root module first (`std.list.List<i32>`).
            Some(name) if !name.is_empty() && !printed.starts_with(&format!("{name}.")) => format!("{name}.{printed}"),
            _ => printed,
        }
    }

    /// `FieldInfo` for `fields`, `VariantInfo` for `variants`, `MethodInfo` for `methods`, and for `params`
    /// `ParamInfo` or, on a function type, `MethodParamInfo`, from the standard library.
    fn reflect_info_ty(&self, member: &str, ty: &Ty) -> Option<Ty> {
        self.globals.std_adt_ty(match member {
            "fields" => "FieldInfo",
            "variants" => "VariantInfo",
            "methods" => "MethodInfo",
            _ if matches!(ty, Ty::Fn { .. }) => "MethodParamInfo",
            _ => "ParamInfo",
        })
    }

    /// The doc comment written above a declaration at `span`, as `carrot doc` reads it.
    fn doc_at(&self, span: Span) -> Option<String> {
        if (span.file.0 as usize) >= self.sources.len() {
            return None;
        }
        let file = self.sources.get(span.file);
        carrot_syntax::docs::doc_before(span.file, &file.text, span.lo).map(|d| d.text)
    }

    /// The name a declaration's annotations and `decl` identity are keyed by: the generic type's name for an
    /// instance (`Pair<Leaf>` is a `Pair`), the type's own name otherwise.
    pub(super) fn decl_name(&self, ty: &Ty) -> String {
        if let Some((template, _)) = self.globals.origin_of(ty) {
            return self.globals.generic_adts[*template].name.clone();
        }
        match ty {
            Ty::Struct(a) => self.globals.structs[a.id].name.clone(),
            Ty::Enum(a) => self.globals.enums[a.id].name.clone(),
            other => other.to_string(),
        }
    }

    /// The fields of a struct type, as reflection items.
    fn struct_field_items(&self, ty: &Ty, info: &Ty) -> Vec<ReflectItem> {
        let Ty::Struct(a) = ty else { return Vec::new() };
        let owner = self.decl_name(ty);
        self.globals.structs[a.id]
            .fields
            .iter()
            .enumerate()
            .map(|(index, f)| ReflectItem {
                info: info.clone(),
                name: f.name.clone(),
                index,
                detail: Detail::Field {
                    ty: f.ty.clone(),
                    owner: ty.clone(),
                    is_pub: !f.is_priv,
                    doc: self.doc_at(f.span),
                    decl: decl_key(&[&owner, &f.name]),
                },
            })
            .collect()
    }

    /// The variants of an enum type, each with its payload fields, as reflection items.
    fn variant_items(&self, ty: &Ty, info: &Ty) -> Vec<ReflectItem> {
        let Ty::Enum(a) = ty else { return Vec::new() };
        let Some(field_info) = self.globals.std_adt_ty("FieldInfo") else { return Vec::new() };
        let owner = self.decl_name(ty);
        self.globals.enums[a.id]
            .variants
            .iter()
            .enumerate()
            .map(|(index, v)| {
                let payload = Ty::Tuple(v.fields.iter().map(|f| f.ty.clone()).collect());
                let fields = v
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(i, f)| ReflectItem {
                        info: field_info.clone(),
                        name: f.name.clone(),
                        index: i,
                        detail: Detail::Field {
                            ty: f.ty.clone(),
                            owner: payload.clone(),
                            is_pub: true,
                            doc: self.doc_at(f.span),
                            decl: decl_key(&[&owner, &v.name, &f.name]),
                        },
                    })
                    .collect();
                ReflectItem {
                    info: info.clone(),
                    name: v.name.clone(),
                    index,
                    detail: Detail::Variant {
                        arity: v.fields.len(),
                        is_tuple: v.shape == tir::VariantShape::Tuple,
                        fields,
                        decl: decl_key(&[&owner, &v.name]),
                    },
                }
            })
            .collect()
    }

    /// The type arguments of a generic instance, as reflection items. A const argument is not a type, so it is
    /// not listed.
    fn param_items(&self, ty: &Ty, info: &Ty) -> Vec<ReflectItem> {
        let Some((template, args)) = self.globals.origin_of(ty) else { return Vec::new() };
        let names = &self.globals.generic_adts[*template].params;
        args.iter()
            .zip(names)
            .filter(|(arg, _)| !matches!(arg, Ty::Const(_) | Ty::ConstStr(_)))
            .enumerate()
            .map(|(index, (arg, name))| ReflectItem {
                info: info.clone(),
                name: name.clone(),
                index,
                detail: Detail::Param { ty: arg.clone() },
            })
            .collect()
    }

    /// The methods of the type's own blocks, in declaration order (RFL23). `None` when one of them does not exist
    /// yet: the lookup requested it, and the pass that asked is followed by one in which it does (QL12).
    fn method_items(&self, ty: &Ty, info: &Ty) -> Option<Vec<ReflectItem>> {
        let Some(key) = crate::globals::adt_key(ty) else { return Some(Vec::new()) };
        let param_info = self.globals.std_adt_ty("MethodParamInfo")?;
        let mut found: Vec<(Span, &String, bool)> = self
            .globals
            .methods
            .names(key)
            .filter_map(|name| {
                let m = self.globals.methods.get(key, name)?;
                (m.is_inherent && !m.is_const).then_some((m.span, name, m.is_priv))
            })
            .collect();
        found.sort_by_key(|(span, _, _)| (span.file.0, span.lo));
        // Every method is asked for before giving up, so one more pass is enough.
        let funcs: Vec<Option<tir::FuncId>> = found.iter().map(|(_, n, _)| self.globals.method(key, n)).collect();
        let owner = self.decl_name(ty);
        let mut items = Vec::with_capacity(found.len());
        for (index, ((span, name, is_priv), func)) in found.into_iter().zip(funcs).enumerate() {
            let func = func?;
            let sig = &self.globals.sigs[func.0];
            let decl = |param: Option<u32>| {
                self.globals
                    .annotation_uses
                    .iter()
                    .find(|u| u.func == Some(span) && u.param == param)
                    .map(|u| u.decl)
                    .unwrap_or_else(|| {
                        let at = param.map(|p| p.to_string()).unwrap_or_default();
                        decl_key(&["method", &owner, name, &at])
                    })
            };
            let receiver = match sig.params.first() {
                Some(p) if sig.has_self => self.convention(p),
                _ => "None",
            };
            let params = sig
                .params
                .iter()
                .skip(usize::from(sig.has_self))
                .enumerate()
                .map(|(i, p)| ReflectItem {
                    info: param_info.clone(),
                    name: p.name.clone().unwrap_or_else(|| i.to_string()),
                    index: i,
                    detail: Detail::MethodParam {
                        ty: without_ref(&p.ty),
                        convention: self.convention(p),
                        has_default: p.default.is_some(),
                        decl: decl(Some(i as u32)),
                    },
                })
                .collect();
            items.push(ReflectItem {
                info: info.clone(),
                name: name.clone(),
                index,
                detail: Detail::Method {
                    ret: sig.ret.clone(),
                    receiver,
                    params,
                    is_generic: self.globals.method_templates.contains_key(&func),
                    is_pub: !is_priv,
                    doc: self.doc_at(span),
                    decl: decl(None),
                },
            });
        }
        Some(items)
    }

    /// How a parameter is passed, as a variant of `ParamConvention`.
    fn convention(&self, p: &tir::ParamSig) -> &'static str {
        match (p.written, &p.ty) {
            (_, Ty::Ref { mutable: true, .. }) | (tir::ParamSurface::RefMut, _) => "Mut",
            (_, Ty::Ref { .. }) | (tir::ParamSurface::Ref, _) => "Ref",
            (tir::ParamSurface::Value, _) => "Own",
            (tir::ParamSurface::Builtin, _) if p.own => "Own",
            (tir::ParamSurface::Builtin, _) if p.mut_param || p.exclusive => "Mut",
            (tir::ParamSurface::Builtin, ty) if self.globals.is_copy(ty) => "Own",
            (tir::ParamSurface::Builtin, _) => "Ref",
        }
    }

    /// The parameters of a function type, as `F.params` lists them (RFL26).
    fn fn_param_items(&self, params: &[Ty], info: &Ty) -> Vec<ReflectItem> {
        params
            .iter()
            .enumerate()
            .map(|(index, ty)| ReflectItem {
                info: info.clone(),
                name: index.to_string(),
                index,
                detail: Detail::MethodParam {
                    ty: without_ref(ty),
                    convention: match ty {
                        Ty::Ref { mutable: true, .. } => "Mut",
                        Ty::Ref { .. } => "Ref",
                        _ => "Own",
                    },
                    has_default: false,
                    decl: 0,
                },
            })
            .collect()
    }

    /// The items `ty.fields`, `ty.variants`, `ty.methods`, or `ty.params` lists, in declaration order. Reports E0230
    /// and returns `None` when the member does not apply to `ty`, and `None` without a report when the list is not
    /// complete yet ([`Self::method_items`]).
    fn reflect_items(&mut self, ty: &Ty, member: &str, at: Span) -> Option<Vec<ReflectItem>> {
        let Some(info) = self.reflect_info_ty(member, ty) else {
            self.diags.error(
                Code::INVALID_REFLECTION,
                at,
                format!("`{member}` needs the standard library's reflection types, which are not available"),
            );
            return None;
        };
        match (member, ty) {
            ("params", Ty::Fn { sig, .. }) => Some(self.fn_param_items(&sig.params, &info)),
            ("params", _) => Some(self.param_items(ty, &info)),
            ("methods", Ty::Struct(_) | Ty::Enum(_)) => self.method_items(ty, &info),
            ("fields", Ty::Struct(_)) => Some(self.struct_field_items(ty, &info)),
            // A tuple's elements are its fields, named by position (RFL2).
            ("fields", Ty::Tuple(elems)) => Some(
                elems
                    .iter()
                    .enumerate()
                    .map(|(index, t)| ReflectItem {
                        info: info.clone(),
                        name: index.to_string(),
                        index,
                        detail: Detail::Field { ty: t.clone(), owner: ty.clone(), is_pub: true, doc: None, decl: 0 },
                    })
                    .collect(),
            ),
            ("fields", Ty::Unit) => Some(Vec::new()),
            ("variants", Ty::Enum(_)) => Some(self.variant_items(ty, &info)),
            // A struct has no variants and an enum has no fields, so a derive written for both kinds can ask for
            // either one (RFL2).
            ("fields", Ty::Enum(_)) | ("variants", Ty::Struct(_) | Ty::Tuple(_) | Ty::Unit) => Some(Vec::new()),
            // A type parameter has no members until the body is checked for an instance; the symbolic check of a
            // generic body sees none (RFL7).
            (_, Ty::Param(_)) => Some(Vec::new()),
            (_, Ty::Error) => None,
            _ => {
                self.diags.error(
                    Code::INVALID_REFLECTION,
                    at,
                    format!(
                        "`{ty}` has no `{member}`: only a struct and a tuple have fields, only an enum has \
                         variants, and only a struct or an enum has methods (spec/reflection.md, RFL2, RFL23)"
                    ),
                );
                None
            }
        }
    }

    /// Whether `ty` is one of the standard library's reflection structs.
    pub(super) fn is_reflection_info(&self, ty: &Ty) -> bool {
        ["FieldInfo", "VariantInfo", "ParamInfo", "MethodInfo", "MethodParamInfo"]
            .iter()
            .any(|n| self.globals.std_adt_ty(n).as_ref() == Some(ty))
    }

    /// The reflection loop variable `e` names, when it is one.
    pub(super) fn reflect_var(&self, e: &ast::Expr) -> Option<&ReflectItem> {
        let ast::ExprKind::Name { name, args } = &e.kind else { return None };
        if !args.is_empty() {
            return None;
        }
        let local = self.lookup(&name.name)?;
        self.reflect.get(&local)
    }

    /// The type a type-valued reflection path names: `f.Type` for the variable of an unrolled loop over fields, type
    /// arguments, or parameters, `m.Return` and `F.Return` for a method or a function type, and `T.Element` for an
    /// array or slice type (RFL2). `None` when `e` is none of these.
    pub(super) fn reflect_type_path(&mut self, e: &ast::Expr) -> Option<Ty> {
        let ast::ExprKind::Field(base, member) = &e.kind else { return None };
        match member.name.as_str() {
            "Type" => match self.reflect_var(base).and_then(ReflectItem::item_ty) {
                Some(ty) => Some(ty.clone()),
                None => self.annotation_field_type(base),
            },
            "Return" => {
                if let Some(ret) = self.reflect_var(base).and_then(ReflectItem::return_ty) {
                    return Some(ret.clone());
                }
                match self.type_path(base)? {
                    PathTy::Ty(Ty::Fn { sig, .. }) => Some((*sig.ret).clone()),
                    PathTy::Ty(Ty::Param(name)) => Some(Ty::Param(format!("{name}.Return").into())),
                    _ => None,
                }
            }
            "Element" => {
                let base_ty = match self.type_path(base)? {
                    PathTy::Ty(ty) => ty,
                    PathTy::Template(_) => return None,
                };
                element_ty(&base_ty, &e_name(base))
            }
            _ => None,
        }
    }

    /// `for item in <reflection list> { ... }`: the body is checked once per item with the loop variable standing
    /// for the item's literal, and the checked copies are the result (RFL4). The list is `Type.fields`,
    /// `Type.variants`, `Type.params`, `Type.methods`, the `fields` of a variant loop variable, or the `params` of a
    /// method loop variable (RFL10). Returns `None` when
    /// `iter` is none of these or the pattern is not a plain name, and the ordinary run-time `for` applies.
    pub(super) fn for_reflect(
        &mut self,
        pattern: &ast::Pattern,
        iter: &ast::Expr,
        body: &ast::Block,
        span: Span,
    ) -> Option<tir::Expr> {
        let binding = match &pattern.kind {
            ast::PatternKind::Binding { name, mutable: false } => Some(name),
            ast::PatternKind::Wild => None,
            _ => return None,
        };
        let Some(items) = self.reflect_list(iter)? else { return Some(error_expr(span)) };
        let mut copies = Vec::with_capacity(items.len());
        for item in items {
            // `break` and `continue` cannot leave the unrolled body: it is not a loop in the generated code.
            let block = self.with_reflect_item(binding, item, |cx| {
                let saved_barrier = cx.reflect_loop_barrier.replace(cx.loops.len());
                cx.loops.push(LoopScope::for_body(None));
                let block = cx.discard_block(body);
                cx.loops.pop();
                cx.reflect_loop_barrier = saved_barrier;
                block
            });
            copies.push(tir::Stmt::Expr(mk(tir::ExprKind::Block(block), Ty::Unit, span)));
        }
        Some(mk(tir::ExprKind::Block(tir::Block { stmts: copies, tail: None, close: span }), Ty::Unit, span))
    }

    /// The items of a reflection list: `Type.fields`, `Type.variants`, `Type.params`, `Type.methods`, the `fields` of
    /// a variant loop variable, or the `params` of a method loop variable (RFL4, RFL13, RFL24). `None` when `iter` is not one; `Some(None)` when it is one and an error about it
    /// was reported.
    pub(super) fn reflect_list(&mut self, iter: &ast::Expr) -> Option<Option<Vec<ReflectItem>>> {
        let ast::ExprKind::Field(base, member) = &iter.kind else { return None };
        if !matches!(member.name.as_str(), "fields" | "variants" | "params" | "methods") {
            return None;
        }
        if let Some(item) = self.reflect_var(base) {
            match (&item.detail, member.name.as_str()) {
                (Detail::Variant { fields, .. }, "fields") => return Some(Some(fields.clone())),
                (Detail::Method { params, .. }, "params") => return Some(Some(params.clone())),
                _ => return None,
            }
        }
        let ty = match self.type_path(base) {
            Some(PathTy::Ty(ty)) => ty,
            Some(PathTy::Template(_)) => return None,
            None => self.qualified_type(base)?,
        };
        Some(self.reflect_items(&ty, &member.name, member.span))
    }

    /// Runs `f` with `var` standing for the reflection item `item`, as in one copy of an unrolled loop body: the
    /// variable is a reflection binding and `var.Type` names the item's type.
    pub(super) fn with_reflect_item<R>(
        &mut self,
        var: Option<&ast::Ident>,
        item: ReflectItem,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.scopes.push(Default::default());
        let type_entry = var.and_then(|name| match (item.item_ty(), item.return_ty()) {
            (Some(ty), _) => Some((format!("{}.Type", name.name), ty.clone())),
            (None, Some(ret)) => Some((format!("{}.Return", name.name), ret.clone())),
            (None, None) => None,
        });
        if let Some(entry) = &type_entry {
            self.subst.push(entry.clone());
        }
        if let Some(name) = var {
            let local = self.declare(&name.name, item.info.clone(), false, LocalKind::Owned, name.span);
            self.reflect.insert(local, item);
        }
        let result = f(self);
        if type_entry.is_some() {
            self.subst.pop();
        }
        self.scopes.pop();
        result
    }

    /// Whether a `break` or `continue` that names the loop scope at `target` would leave the body of an unrolled
    /// reflection loop (RFL4); reports E0220 when it would. The body's own scope is the barrier; a scope inside it
    /// is a loop of the generated code, and a scope outside it is not.
    pub(super) fn leaves_reflect_loop(&mut self, word: &str, span: Span, target: usize) -> bool {
        if self.reflect_loop_barrier.is_some_and(|barrier| target <= barrier) {
            self.diags.error(
                Code::INVALID_CONST_EVAL,
                span,
                format!(
                    "`{word}` cannot leave an unrolled reflection `for`: the body is repeated in \
                     the generated code, not looped (spec/reflection.md, RFL4)"
                ),
            );
            return true;
        }
        false
    }

    /// `variable.member` where `variable` is a reflection loop variable: the member's literal.
    pub(super) fn reflect_member_of_loop_variable(
        &mut self,
        base: &ast::Expr,
        member: &ast::Ident,
        span: Span,
    ) -> Option<tir::Expr> {
        let item = self.reflect_var(base)?.clone();
        if member.name == "Type" || member.name == "Return" && matches!(item.detail, Detail::Method { .. }) {
            let what = match &item.detail {
                Detail::Variant { .. } => "a variant has no `Type`; its payload is `fields`",
                Detail::Method { .. } if member.name == "Type" => "a method has no `Type`; its result is `Return`",
                Detail::Method { .. } => "`method.Return` is a type, not a value: use it where a type goes",
                _ => "`item.Type` is a type, not a value: use it where a type goes, or ask for one of its members",
            };
            self.diags.error(Code::TYPE_MISMATCH, member.span, what);
            return Some(error_expr(span));
        }
        self.item_member(&item, &member.name, span)
    }

    /// The literal a reflection loop variable stands for, when `local` is one.
    pub(super) fn reflect_literal(&self, local: tir::LocalId, span: Span) -> Option<tir::Expr> {
        self.reflect.get(&local).map(|item| self.item_literal(item, span))
    }

    /// Whether an argument list has a `for` entry that has not been expanded (RFL25).
    pub(super) fn has_each_arg(args: &[ast::Arg]) -> bool {
        args.iter().any(|a| matches!(&a.expr.kind, ast::ExprKind::EachArg(each) if each.index.is_none()))
    }

    /// Checks `f` with the loop variable of one copy of a `for` entry standing for its item.
    pub(super) fn with_each_item(
        &mut self,
        each: &ast::EachArg,
        span: Span,
        f: impl FnOnce(&mut Self) -> tir::Expr,
    ) -> tir::Expr {
        let item = match (self.reflect_list(&each.iter), each.index) {
            (Some(Some(items)), Some(index)) => items.into_iter().nth(index as usize),
            _ => None,
        };
        match item {
            Some(item) => self.with_reflect_item(Some(&each.var), item, f),
            None => error_expr(span),
        }
    }

    /// One copy of a `for` entry checked outside an argument's own checks (a generic call infers its type
    /// arguments from it). An entry that was never expanded is not an argument of a call that can take it.
    pub(super) fn each_arg_value(&mut self, each: &ast::EachArg, expect: Option<&Ty>, span: Span) -> tir::Expr {
        if each.index.is_none() {
            self.diags.error(
                Code::INVALID_COMPUTED_FIELD,
                span,
                "a `for` entry stands for arguments of a function or method call (spec/reflection.md, RFL25)",
            );
            return error_expr(span);
        }
        self.with_each_item(each, span, |cx| cx.expr(&each.value, expect))
    }

    /// A call with `for` entries among its arguments: each becomes one argument per item of its list, and the call
    /// is then checked as written (RFL25). In the symbolic check of a body generic in an unbounded `F`, the
    /// parameters of `F` are not known, and the call has the opaque type `F.Return` (RFL26).
    pub(super) fn each_call(
        &mut self,
        callee: &ast::Expr,
        args: &[ast::Arg],
        span: Span,
        expect: Option<&Ty>,
    ) -> tir::Expr {
        let mut expanded = Vec::with_capacity(args.len());
        let mut opaque = None;
        for arg in args {
            let ast::ExprKind::EachArg(each) = &arg.expr.kind else {
                expanded.push(arg.clone());
                continue;
            };
            let ast::ExprKind::Field(base, member) = &each.iter.kind else {
                return self.bad_each_list(each.iter.span, span);
            };
            if member.name != "params" {
                return self.bad_each_list(each.iter.span, span);
            }
            let is_method = self.reflect_var(base).is_some_and(|item| matches!(item.detail, Detail::Method { .. }));
            if !is_method {
                match self.type_path(base) {
                    Some(PathTy::Ty(Ty::Param(name))) => {
                        opaque = Some(name);
                        continue;
                    }
                    Some(PathTy::Ty(Ty::Fn { .. })) => {}
                    Some(PathTy::Ty(Ty::Error)) => return error_expr(span),
                    _ => return self.bad_each_list(each.iter.span, span),
                }
            }
            let items = match self.reflect_list(&each.iter) {
                Some(Some(items)) => items,
                _ => return error_expr(span),
            };
            for (index, item) in items.into_iter().enumerate() {
                let value = self.selected_branch(&each.var, item, &each.value);
                let span = value.span;
                let copy = ast::EachArg { value, index: Some(index as u32), ..(**each).clone() };
                let expr = ast::Expr { kind: ast::ExprKind::EachArg(Box::new(copy)), span };
                expanded.push(ast::Arg { expr, ..arg.clone() });
            }
        }
        let Some(param) = opaque else { return self.call(callee, &expanded, span, expect) };
        self.opaque_call(callee, &expanded, &param, span)
    }

    /// The argument one copy of a `for` entry writes: an `if` the checker decides (RFL11) is the branch it selects,
    /// when that branch is one expression. So `if p.convention == ParamConvention.Ref { &e } else { e }` passes
    /// `&e` to a `&T` parameter as if it were written so.
    fn selected_branch(&mut self, var: &ast::Ident, item: ReflectItem, value: &ast::Expr) -> ast::Expr {
        let ast::ExprKind::If { cond, then_block, else_expr } = &value.kind else { return value.clone() };
        let mut known = None;
        self.with_reflect_item(Some(var), item.clone(), |cx| {
            known = cx.known_condition(cond);
            error_expr(value.span)
        });
        let only = |b: &ast::Block| match b.stmts.as_slice() {
            [ast::Stmt::Expr(e)] => Some(e.clone()),
            _ => None,
        };
        let chosen = match known {
            Some(true) => only(then_block),
            Some(false) => else_expr.as_ref().and_then(|other| match &other.kind {
                ast::ExprKind::Block(b) => only(b),
                _ => Some((**other).clone()),
            }),
            None => None,
        };
        match chosen {
            Some(chosen) => self.selected_branch(var, item, &chosen),
            None => value.clone(),
        }
    }

    fn bad_each_list(&mut self, at: Span, span: Span) -> tir::Expr {
        self.diags.error(
            Code::INVALID_COMPUTED_FIELD,
            at,
            "a `for` among the arguments of a call goes over `method.params` or `F.params` (spec/reflection.md, RFL25)",
        );
        error_expr(span)
    }

    /// The symbolic form of `f(for p in F.params { ... })`: the callee and the written arguments are checked, and
    /// the result has the type `F.Return`. No code is made for a symbolic body, and every instance is checked in
    /// full.
    fn opaque_call(&mut self, callee: &ast::Expr, written: &[ast::Arg], param: &str, span: Span) -> tir::Expr {
        for arg in written {
            self.expr(&arg.expr, None);
        }
        let ret = Ty::Param(format!("{param}.Return").into());
        let before = self.diags.len();
        let value = self.expr(callee, None);
        let value = self.auto_deref(value);
        if value.ty != Ty::Param(param.into()) {
            // The callee is not a value of the type whose parameters were asked for (a method, say): only the
            // instances can check it.
            self.diags.truncate(before);
            let literal = mk(tir::ExprKind::Str(String::new()), Ty::Str, span);
            return mk(tir::ExprKind::Builtin(tir::Builtin::Panic, vec![literal]), Ty::Never, span);
        }
        let call = tir::ExprKind::ClosureCall { callee: Box::new(value), args: Vec::new(), kind: tir::FnKind::Fn };
        mk(call, ret, span)
    }

    /// `base.{name}`: the field called by a compile-time string (RFL5). The name is a string literal or
    /// `item.name` of a reflection loop variable; the access then means `base.that_name`. A tuple's elements are
    /// named by their position, so `t.{"0"}` is `t.0`.
    pub(super) fn dyn_field(
        &mut self,
        base: &ast::Expr,
        name: &ast::Expr,
        expect: Option<&Ty>,
        span: Span,
    ) -> tir::Expr {
        let Some(text) = self.computed_name(name) else {
            // `x.{F}` in the symbolic check of a body with the `str` const parameter `F`: the field is not known
            // yet, so the access has the opaque type `T.field<F>` (RFL15), and the instance checks the field.
            if let Some(param) = self.str_param_name(name) {
                let base = self.expr(base, None);
                let base = self.auto_deref(base);
                if base.ty == Ty::Error {
                    return error_expr(span);
                }
                let ty = Ty::FieldOf { base: Box::new(base.ty.clone()), name: Box::new(Ty::Param(param.into())) };
                return mk(tir::ExprKind::Field(Box::new(base), 0), ty, span);
            }
            self.diags.error(
                Code::INVALID_COMPUTED_FIELD,
                name.span,
                "the name in `x.{...}` must be a string literal, the `name` of a `for` variable over \
                 `Type.fields`, or a `str` const parameter, so that the field is known while compiling \
                 (spec/reflection.md, RFL5)",
            );
            self.expr(base, None);
            return error_expr(span);
        };
        if let ast::ExprKind::Name { name: payload, args } = &base.kind
            && args.is_empty()
            && self.lookup(&payload.name).is_none()
        {
            let hidden = super::pattern::payload_local(&payload.name, &text);
            if self.lookup(&hidden).is_some() {
                let read = ast::Expr {
                    kind: ast::ExprKind::Name { name: ast::Ident { name: hidden, span }, args: Vec::new() },
                    span,
                };
                return self.expr(&read, expect);
            }
        }
        if let Ok(position) = text.parse::<u32>() {
            let access =
                ast::Expr { kind: ast::ExprKind::TupleField(Box::new(base.clone()), position, name.span), span };
            return self.expr(&access, expect);
        }
        let from_param = self.str_param_name(name).is_some();
        let before = self.diags.len();
        let ident = ast::Ident { name: text, span: name.span };
        let access = self.field(base, &ident, expect, span);
        if from_param {
            // A missing or private field is the call's error: it is reported where the instance was asked for
            // (RFL15).
            let tail: Vec<carrot_diag::Diagnostic> = self.diags.iter().skip(before).cloned().collect();
            self.diags.truncate(before);
            for mut d in tail {
                if (d.code == Code::UNKNOWN_NAME && d.message.starts_with("no field")) || d.code == Code::PRIVATE_ITEM {
                    d.message.push_str(crate::types::FROM_STR_ARGUMENT);
                }
                self.diags.push(d);
            }
        }
        access
    }

    /// The compile-time string of a computed field name.
    pub(super) fn computed_name(&self, e: &ast::Expr) -> Option<String> {
        match &e.kind {
            ast::ExprKind::Str(text) => Some(text.clone()),
            ast::ExprKind::Field(base, member) => match self.reflect_var(base)?.clone() {
                item if member.name == "name" => Some(item.name),
                item if member.name == "type_name" => item.item_ty().map(Ty::to_string),
                _ => None,
            },
            ast::ExprKind::Name { name, args } if args.is_empty() => self.const_str_param(&name.name),
            _ => None,
        }
    }

    /// The value of a `str` const parameter in scope, in an instance (`spec/const-generics.md`, CG10).
    pub(super) fn const_str_param(&self, name: &str) -> Option<String> {
        if self.lookup(name).is_some() {
            return None;
        }
        match self.subst.iter().rev().find(|(n, _)| n == name)? {
            (_, Ty::ConstStr(text)) => Some(text.to_string()),
            _ => None,
        }
    }

    /// Whether `e` names a `str` const parameter: known in an instance, unknown in a symbolic check (RFL15).
    fn str_param_name(&self, e: &ast::Expr) -> Option<String> {
        let ast::ExprKind::Name { name, args } = &e.kind else { return None };
        if !args.is_empty() || self.lookup(&name.name).is_some() {
            return None;
        }
        let is_str = self.bounds.iter().any(|(n, bs)| {
            *n == name.name && crate::globals::Globals::const_param_ty(bs).is_some_and(|t| *t == Ty::Str)
        });
        let in_subst = self
            .subst
            .iter()
            .any(|(n, t)| *n == name.name && matches!(t, Ty::Const(_) | Ty::ConstStr(_) | Ty::Param(_)));
        (is_str && in_subst).then(|| name.name.clone())
    }

    /// `T.field_index<F>` (RFL15): the position of the field of `T` named by `F`, as a `usize`. In a symbolic
    /// check, where `F` or `T` is not known, its value is a placeholder that is never run.
    pub(super) fn field_index_expr(&mut self, e: &ast::Expr) -> Option<tir::Expr> {
        let ast::ExprKind::TypeArgs(head, args) = &e.kind else { return None };
        let ast::ExprKind::Field(base, member) = &head.kind else { return None };
        if member.name != "field_index" || args.len() != 1 {
            return None;
        }
        let ty = match self.type_path(base) {
            Some(PathTy::Ty(ty)) => ty,
            _ => self.qualified_type(base)?,
        };
        let usize_ty = Ty::Int(tir::IntTy::Usize);
        let Some((name, from_param)) = crate::globals::Globals::field_name_arg(&args[0], &self.subst) else {
            self.diags.error(
                Code::INVALID_COMPUTED_FIELD,
                args[0].span,
                "the name in `T.field_index<...>` is a string literal or a `str` const parameter",
            );
            return Some(error_expr(e.span));
        };
        let crate::types::FieldName::Known(text) = name else {
            return Some(mk(tir::ExprKind::Int(0), usize_ty, e.span));
        };
        let index = match &ty {
            Ty::Struct(a) => self.globals.structs[a.id].fields.iter().position(|f| f.name == text),
            Ty::Tuple(ts) => text.parse::<usize>().ok().filter(|i| *i < ts.len()),
            Ty::Param(_) => return Some(mk(tir::ExprKind::Int(0), usize_ty, e.span)),
            Ty::Error => return Some(error_expr(e.span)),
            _ => None,
        };
        match index {
            Some(i) => Some(mk(tir::ExprKind::Int(i as i128), usize_ty, e.span)),
            None => {
                let why = if from_param { crate::types::FROM_STR_ARGUMENT } else { "" };
                self.diags.error(Code::UNKNOWN_NAME, e.span, format!("no field `{text}` on type `{ty}`{why}"));
                Some(error_expr(e.span))
            }
        }
    }

    /// The value of a condition built only from facts the checker knows while it checks this body (RFL11):
    /// literals, the members of a reflection loop variable, `Type.kind` and the `TypeKind` variants,
    /// `implements<T, I>()`, `has<A>()`, and `!`, `&&`, `||`, and the comparisons over them. `None` when the
    /// condition is anything else, or names a type parameter of a symbolic check, whose facts are not known yet.
    /// Nothing is reported: an undecided condition is checked as an ordinary one afterwards.
    pub(super) fn known_condition(&mut self, e: &ast::Expr) -> Option<bool> {
        // A condition of literals alone is an ordinary condition (CE4): both branches are checked.
        if !self.names_reflection_fact(e) {
            return None;
        }
        let before = self.diags.len();
        let value = self.known(e);
        if self.diags.len() > before {
            self.diags.truncate(before);
            return None;
        }
        match value? {
            Known::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// Whether a condition names at least one fact of RFL11 besides literals: a member of a reflection loop
    /// variable, a reflection member of a type, a `TypeKind` variant, `implements`, or `has`.
    fn names_reflection_fact(&self, e: &ast::Expr) -> bool {
        match &e.kind {
            ast::ExprKind::Unary(_, x) => self.names_reflection_fact(x),
            ast::ExprKind::Binary(_, a, b) => self.names_reflection_fact(a) || self.names_reflection_fact(b),
            ast::ExprKind::Field(base, member) => {
                self.reflect_var(base).is_some()
                    || matches!(member.name.as_str(), "kind" | "name" | "path" | "len")
                    || matches!(&base.kind, ast::ExprKind::Name { name, .. } if fact_enum(&name.name).is_some())
            }
            ast::ExprKind::Call(callee, args) if args.is_empty() => match &callee.kind {
                ast::ExprKind::Name { name, args } => name.name == "implements" && args.len() == 2,
                ast::ExprKind::TypeArgs(base, _) => {
                    matches!(&base.kind, ast::ExprKind::Field(_, m) if m.name == "has")
                }
                ast::ExprKind::Field(..) => self.annotation_field_given(callee).is_some(),
                _ => false,
            },
            _ => false,
        }
    }

    fn known(&mut self, e: &ast::Expr) -> Option<Known> {
        use ast::BinOp as B;
        match &e.kind {
            ast::ExprKind::Bool(b) => Some(Known::Bool(*b)),
            ast::ExprKind::Int(n) => Some(Known::Int(*n as i128)),
            ast::ExprKind::Str(s) => Some(Known::Str(s.clone())),
            ast::ExprKind::Unary(ast::UnOp::Not, x) => match self.known(x)? {
                Known::Bool(b) => Some(Known::Bool(!b)),
                _ => None,
            },
            ast::ExprKind::Binary(op, a, b) => {
                let a = self.known(a);
                match (op, &a) {
                    (B::And, Some(Known::Bool(false))) => return Some(Known::Bool(false)),
                    (B::Or, Some(Known::Bool(true))) => return Some(Known::Bool(true)),
                    _ => {}
                }
                let (a, b) = (a?, self.known(b)?);
                Some(Known::Bool(match (op, &a, &b) {
                    (B::And | B::Or, Known::Bool(_), Known::Bool(y)) => *y,
                    (B::Eq, _, _) => a == b,
                    (B::Ne, _, _) => a != b,
                    (B::Lt, Known::Int(x), Known::Int(y)) => x < y,
                    (B::Le, Known::Int(x), Known::Int(y)) => x <= y,
                    (B::Gt, Known::Int(x), Known::Int(y)) => x > y,
                    (B::Ge, Known::Int(x), Known::Int(y)) => x >= y,
                    _ => return None,
                }))
            }
            ast::ExprKind::Field(base, member) => {
                if let Some(item) = self.reflect_var(base) {
                    return Self::item_known(item, &member.name);
                }
                // `TypeKind.Struct`, `Receiver.Ref`, or `ParamConvention.Mut`: a variant of the standard library's
                // enum, unless a local or a type of the module hides the name.
                if let ast::ExprKind::Name { name, args } = &base.kind
                    && let Some(of) = fact_enum(&name.name)
                    && args.is_empty()
                {
                    let kind = self.globals.std_adt_ty(of);
                    let here = self.type_path(base).and_then(|p| match p {
                        PathTy::Ty(t) => Some(t),
                        PathTy::Template(_) => None,
                    });
                    return (kind.is_some() && here == kind).then(|| Known::Variant(of, member.name.clone()));
                }
                let ty = self.simple_type_path(base)?;
                if self.globals.ty_has_param(&ty) {
                    return None;
                }
                match member.name.as_str() {
                    "kind" => Some(Known::Variant("TypeKind", kind_name(&ty).to_string())),
                    "name" => Some(Known::Str(short_type_name(&ty.to_string()))),
                    "path" => Some(Known::Str(self.full_type_path(&ty))),
                    "len" => match ty {
                        Ty::Array(_, n) => Some(Known::Int(i128::from(n))),
                        _ => None,
                    },
                    _ => None,
                }
            }
            ast::ExprKind::Call(callee, args) if args.is_empty() => {
                if let Some(answer) = self.implements_known(callee) {
                    return answer.map(Known::Bool);
                }
                if let Some(given) = self.annotation_field_given(callee) {
                    return Some(Known::Bool(given));
                }
                self.annotation_has_known(callee).map(Known::Bool)
            }
            _ => None,
        }
    }

    /// A type path the conditions of RFL11 may ask about without reporting anything: a name without arguments,
    /// `Self`, `item.Type`, or `T.Element`.
    fn simple_type_path(&mut self, e: &ast::Expr) -> Option<Ty> {
        match &e.kind {
            ast::ExprKind::Name { args, .. } if args.is_empty() => match self.type_path(e)? {
                PathTy::Ty(t) => Some(t),
                PathTy::Template(_) => None,
            },
            ast::ExprKind::Field(..) => self.reflect_type_path(e),
            _ => None,
        }
    }

    /// `implements<T, I>()` (RFL12): whether `T` implements the interface `I`, when the call is one and no local
    /// or value named `implements` hides it. `Some(None)` when it is the query but the answer is not known yet (a
    /// type parameter in a symbolic check). `None` when the call is something else.
    fn implements_known(&mut self, callee: &ast::Expr) -> Option<Option<bool>> {
        let (ty, bound) = self.implements_parts(callee)?;
        if self.globals.ty_has_param(&ty) && !self.globals.satisfies(&ty, &bound, &self.bounds) {
            return Some(None);
        }
        Some(Some(self.globals.satisfies(&ty, &bound, &self.bounds)))
    }

    /// The type and the interface of an `implements<T, I>` callee, resolved. `None` when `callee` is not one.
    pub(super) fn implements_parts(&mut self, callee: &ast::Expr) -> Option<(Ty, crate::generics::Bound)> {
        let ast::ExprKind::Name { name, args } = &callee.kind else { return None };
        if name.name != "implements"
            || args.len() != 2
            || self.lookup("implements").is_some()
            || self.globals.value(self.module, "implements").is_some()
        {
            return None;
        }
        let ty = self.resolve(&args[0]);
        let bound = self.globals.resolve_bound(&args[1], &self.subst, self.module, self.diags)?;
        Some((ty, bound))
    }

    /// `implements<T, I>()` as an expression (RFL12): a `bool` literal, `false` while it is not known (a type
    /// parameter of a symbolic check whose bounds do not provide `I`).
    pub(super) fn implements_call(&mut self, callee: &ast::Expr, span: Span) -> Option<tir::Expr> {
        let (ty, bound) = self.implements_parts(callee)?;
        if ty == Ty::Error {
            return Some(error_expr(span));
        }
        let answer = self.globals.satisfies(&ty, &bound, &self.bounds);
        Some(mk(tir::ExprKind::Bool(answer), Ty::Bool, span))
    }

    /// The `implements<P, I>()` facts a condition asserts when it holds, for type parameters `P` of a symbolic
    /// check: the conjuncts of `&&` that are such a query. The taken branch is checked with them known (RFL12).
    pub(super) fn implied_bounds(&mut self, e: &ast::Expr) -> Vec<(String, crate::generics::Bound)> {
        match &e.kind {
            ast::ExprKind::Binary(ast::BinOp::And, a, b) => {
                let mut out = self.implied_bounds(a);
                out.extend(self.implied_bounds(b));
                out
            }
            ast::ExprKind::Call(callee, args) if args.is_empty() => {
                let before = self.diags.len();
                let parts = self.implements_parts(callee);
                self.diags.truncate(before);
                match parts {
                    Some((Ty::Param(name), bound)) => vec![(name.to_string(), bound)],
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }
}

/// The standard library's enum called `name` whose variants are facts of RFL11.
fn fact_enum(name: &str) -> Option<&'static str> {
    ["TypeKind", "Receiver", "ParamConvention"].into_iter().find(|of| *of == name)
}

/// A parameter's type as `p.Type` gives it: a reference is removed (RFL24).
fn without_ref(ty: &Ty) -> Ty {
    match ty {
        Ty::Ref { inner, .. } => (**inner).clone(),
        other => other.clone(),
    }
}

/// The element type of an array or slice type, for `T.Element` (RFL2). For a type parameter of a symbolic check it
/// is an opaque type of its own, only equal to itself (RFL7).
fn element_ty(ty: &Ty, written: &str) -> Option<Ty> {
    match ty {
        Ty::Array(elem, _) | Ty::Slice(elem) => Some((**elem).clone()),
        Ty::Param(name) => Some(Ty::Param(format!("{name}.Element").into())),
        _ => {
            let _ = written;
            None
        }
    }
}

/// How a type path was written, for messages.
pub(super) fn e_name(e: &ast::Expr) -> String {
    match &e.kind {
        ast::ExprKind::Name { name, .. } => name.name.clone(),
        ast::ExprKind::Field(base, member) => format!("{}.{}", e_name(base), member.name),
        _ => "the type".to_string(),
    }
}

/// A type as `Type.name` shows it: the name as written, without the module a type lives in (`geometry.Square`
/// is `Square`), with the arguments of a generic instance (`Pair<Leaf>`).
pub(crate) fn short_type_name(full: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in full.chars() {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else if c == '.' {
            // A module qualifier: what came before the dot is a module, not part of the name.
            word.clear();
        } else {
            out.push_str(&word);
            word.clear();
            out.push(c);
        }
    }
    out.push_str(&word);
    out
}

#[cfg(test)]
mod tests {
    use super::{decl_key, short_type_name};

    #[test]
    fn module_qualifiers_are_dropped() {
        assert_eq!(short_type_name("main.User"), "User");
        assert_eq!(short_type_name("geometry.shapes.Square"), "Square");
        assert_eq!(short_type_name("main.Pair<main.Leaf>"), "Pair<Leaf>");
        assert_eq!(short_type_name("List<i32>"), "List<i32>");
        assert_eq!(short_type_name("[i32; 4]"), "[i32; 4]");
    }

    #[test]
    fn decl_keys_separate_their_parts() {
        assert_ne!(decl_key(&["a.bc"]), decl_key(&["ab.c"]));
        assert_ne!(decl_key(&["a", "bc"]), decl_key(&["ab", "c"]));
        assert_ne!(decl_key(&["main.User", "id"]), 0);
    }
}
