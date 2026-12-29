//! WebAssembly Component Model WIT generation and Canonical ABI adapter synthesis (`spec/wasm.md`, WA8, issue #1846).
//!
//! Generates a deterministic WIT (`package` + `interface` + `world`) and a matching Carrot Canonical ABI adapter
//! (`cabi_realloc`, UTF-8 string lift/lower with ownership transfer, tagged-enum `variant` lift/lower, `Result`
//! lift/lower, and `cabi_post_*` cleanup) for a strictly constrained portable subset:
//! - Scalars: `bool`, `u8`/`u16`/`u32`/`u64`, `i8`/`i16`/`i32`/`i64`, `f32`/`f64`, and `()` return
//! - Owned `String` -> `string`
//! - `Result<T, E>` -> `result<T, E>`
//! - Tagged enums with unit or single-payload variants in this subset -> `variant`
//!
//! Host capabilities outside this portable core (threads, tasks, channels, HTTP/networking, browser APIs, borrowed
//! references/views, raw pointers, generics, closures) are rejected with clear diagnostics.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

use carrot_diag::{Code, Diagnostics, FileId, Span};
use carrot_syntax::ast;
use carrot_tir::{EnumDef, FloatTy, IntTy, LangItem, Program, Ty};

use crate::{CompileOptions, DiagnosticOptions, EntryMode, FrontEnd, SourceOverrides, front_end, render_options};

/// Constrained WIT type subset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WitType {
    Unit,
    Bool,
    U8,
    U16,
    U32,
    U64,
    S8,
    S16,
    S32,
    S64,
    F32,
    F64,
    String,
    Variant { carrot_name: String, wit_name: String },
    Result { ok: Box<WitType>, err: Box<WitType> },
}

impl WitType {
    pub(crate) fn wit_spelling(&self) -> String {
        match self {
            WitType::Unit => "unit".to_string(),
            WitType::Bool => "bool".to_string(),
            WitType::U8 => "u8".to_string(),
            WitType::U16 => "u16".to_string(),
            WitType::U32 => "u32".to_string(),
            WitType::U64 => "u64".to_string(),
            WitType::S8 => "s8".to_string(),
            WitType::S16 => "s16".to_string(),
            WitType::S32 => "s32".to_string(),
            WitType::S64 => "s64".to_string(),
            WitType::F32 => "f32".to_string(),
            WitType::F64 => "f64".to_string(),
            WitType::String => "string".to_string(),
            WitType::Variant { wit_name, .. } => wit_name.clone(),
            WitType::Result { ok, err } => match (ok.as_ref(), err.as_ref()) {
                (WitType::Unit, WitType::Unit) => "result".to_string(),
                (ok, WitType::Unit) => format!("result<{}>", ok.wit_spelling()),
                (WitType::Unit, err) => format!("result<_, {}>", err.wit_spelling()),
                (ok, err) => format!("result<{}, {}>", ok.wit_spelling(), err.wit_spelling()),
            },
        }
    }

    fn carrot_scalar_type(&self) -> Option<&'static str> {
        match self {
            WitType::Bool => Some("u8"),
            WitType::U8 => Some("u8"),
            WitType::U16 => Some("u16"),
            WitType::U32 => Some("u32"),
            WitType::U64 => Some("u64"),
            WitType::S8 => Some("i8"),
            WitType::S16 => Some("i16"),
            WitType::S32 => Some("i32"),
            WitType::S64 => Some("i64"),
            WitType::F32 => Some("f32"),
            WitType::F64 => Some("f64"),
            _ => None,
        }
    }

    fn carrot_type_name(&self) -> String {
        match self {
            WitType::Unit => "()".to_string(),
            WitType::Bool => "bool".to_string(),
            WitType::U8 => "u8".to_string(),
            WitType::U16 => "u16".to_string(),
            WitType::U32 => "u32".to_string(),
            WitType::U64 => "u64".to_string(),
            WitType::S8 => "i8".to_string(),
            WitType::S16 => "i16".to_string(),
            WitType::S32 => "i32".to_string(),
            WitType::S64 => "i64".to_string(),
            WitType::F32 => "f32".to_string(),
            WitType::F64 => "f64".to_string(),
            WitType::String => "String".to_string(),
            WitType::Variant { carrot_name, .. } => carrot_name.clone(),
            WitType::Result { ok, err } => format!("Result<{}, {}>", ok.carrot_type_name(), err.carrot_type_name()),
        }
    }

    fn is_signed_int(&self) -> bool {
        matches!(self, WitType::S8 | WitType::S16 | WitType::S32 | WitType::S64)
    }

    fn is_unsigned_int(&self) -> bool {
        matches!(self, WitType::U8 | WitType::U16 | WitType::U32 | WitType::U64)
    }

    fn is_float(&self) -> bool {
        matches!(self, WitType::F32 | WitType::F64)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitVariantCase {
    pub carrot_name: String,
    pub wit_name: String,
    pub payload: Option<WitType>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitVariant {
    pub carrot_name: String,
    pub wit_name: String,
    pub cases: Vec<WitVariantCase>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitParam {
    pub carrot_name: String,
    pub wit_name: String,
    pub ty: WitType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitFunction {
    pub carrot_name: String,
    pub wit_name: String,
    pub params: Vec<WitParam>,
    pub result: WitType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WitWorld {
    pub package: String,
    pub world_name: String,
    pub interface_name: String,
    pub variants: Vec<WitVariant>,
    pub functions: Vec<WitFunction>,
}

impl WitWorld {
    /// Renders a deterministic, syntactically valid WIT document (`package` + `interface` + `world`).
    pub(crate) fn render_wit(&self) -> String {
        let mut out = String::new();
        out.push_str("// Generated by `carrot bindgen --wit`; do not edit.\n");
        let _ = writeln!(out, "package {};\n", self.package);
        let _ = writeln!(out, "interface {} {{", self.interface_name);
        for variant in &self.variants {
            let _ = writeln!(out, "  variant {} {{", variant.wit_name);
            for case in &variant.cases {
                match &case.payload {
                    None => {
                        let _ = writeln!(out, "    {},", case.wit_name);
                    }
                    Some(ty) => {
                        let _ = writeln!(out, "    {}({}),", case.wit_name, ty.wit_spelling());
                    }
                }
            }
            out.push_str("  }\n\n");
        }
        for func in &self.functions {
            let params: Vec<String> =
                func.params.iter().map(|p| format!("{}: {}", p.wit_name, p.ty.wit_spelling())).collect();
            if func.result == WitType::Unit {
                let _ = writeln!(out, "  {}: func({});", func.wit_name, params.join(", "));
            } else {
                let _ = writeln!(
                    out,
                    "  {}: func({}) -> {};",
                    func.wit_name,
                    params.join(", "),
                    func.result.wit_spelling()
                );
            }
        }
        out.push_str("}\n\n");
        let _ = writeln!(out, "world {} {{", self.world_name);
        let _ = writeln!(out, "  export {};", self.interface_name);
        out.push_str("}\n");
        out
    }

    /// Renders a compilable Carrot Canonical ABI adapter module implementing `cabi_realloc`, UTF-8 string
    /// lowering/lifting with ownership transfer, variant discriminant/payload lowering/lifting, `Result`
    /// lowering, explicit error codes, and `cabi_post_*` cleanup.
    pub(crate) fn render_adapter(&self, source_module: &str) -> String {
        let mut out = String::new();
        out.push_str("// Generated by `carrot bindgen --wit`; do not edit.\n");
        out.push_str("// lint: allow-file(dead_code, non_pascal_case, non_snake_case, non_screaming_case)\n\n");
        out.push_str("use atomic.AtomicUsize\n");
        out.push_str("use encoding.from_utf8\n");

        let mut imports: Vec<String> = Vec::new();
        for v in &self.variants {
            imports.push(v.carrot_name.clone());
        }
        for f in &self.functions {
            imports.push(f.carrot_name.clone());
        }
        if !imports.is_empty() {
            let _ = writeln!(out, "use {source_module}.{{{}}}", imports.join(", "));
        }
        out.push('\n');

        // Allocator & status codes
        out.push_str(
            "const CABI_OK: i32 = 0\n\
             const CABI_ERR_NULL_PTR: i32 = 1\n\
             const CABI_ERR_INVALID_UTF8: i32 = 2\n\
             const CABI_ERR_INVALID_DISCRIMINANT: i32 = 3\n\
             const CABI_ERR_ALLOC: i32 = 4\n\n\
             static CABI_LIVE_ALLOCS: AtomicUsize = AtomicUsize.new(0)\n\
             static CABI_LIVE_BYTES: AtomicUsize = AtomicUsize.new(0)\n\n\
             fn cabi_live_allocs(): usize {\n\
             \x20   CABI_LIVE_ALLOCS.load()\n\
             }\n\n\
             fn cabi_live_bytes(): usize {\n\
             \x20   CABI_LIVE_BYTES.load()\n\
             }\n\n\
             /// Canonical ABI allocator export (`cabi_realloc`).\n\
             c fn cabi_realloc(old_ptr: CPtr<u8>, old_size: usize, align: usize, new_size: usize): CPtr<u8> {\n\
             \x20   let eff_align: usize = if align == 0 { 1 } else { align }\n\
             \x20   if (eff_align & (eff_align - 1)) != 0 {\n\
             \x20       return unsafe { CPtr<u8>.null() }\n\
             \x20   }\n\
             \x20   if new_size == 0 {\n\
             \x20       if old_size > 0 && unsafe { !old_ptr.is_null() } {\n\
             \x20           unsafe { __dealloc(old_ptr, old_size, eff_align) }\n\
             \x20           CABI_LIVE_ALLOCS.fetch_sub(1)\n\
             \x20           CABI_LIVE_BYTES.fetch_sub(old_size)\n\
             \x20       }\n\
             \x20       return unsafe { CPtr<u8>.null() }\n\
             \x20   }\n\
             \x20   if old_size == 0 || unsafe { old_ptr.is_null() } {\n\
             \x20       let ptr = unsafe { __try_alloc(new_size, eff_align) }\n\
             \x20       if unsafe { !ptr.is_null() } {\n\
             \x20           CABI_LIVE_ALLOCS.fetch_add(1)\n\
             \x20           CABI_LIVE_BYTES.fetch_add(new_size)\n\
             \x20       }\n\
             \x20       return ptr\n\
             \x20   }\n\
             \x20   let ptr = unsafe { __try_realloc(old_ptr, old_size, new_size, eff_align) }\n\
             \x20   if unsafe { !ptr.is_null() } {\n\
             \x20       if new_size >= old_size {\n\
             \x20           CABI_LIVE_BYTES.fetch_add(new_size - old_size)\n\
             \x20       } else {\n\
             \x20           CABI_LIVE_BYTES.fetch_sub(old_size - new_size)\n\
             \x20       }\n\
             \x20   }\n\
             \x20   ptr\n\
             }\n\n\
             /// Releases a buffer allocated by `cabi_realloc`.\n\
             c fn cabi_dealloc(ptr: CPtr<u8>, size: usize, align: usize) {\n\
             \x20   if size == 0 || unsafe { ptr.is_null() } {\n\
             \x20       return\n\
             \x20   }\n\
             \x20   let eff_align: usize = if align == 0 { 1 } else { align }\n\
             \x20   unsafe { __dealloc(ptr, size, eff_align) }\n\
             \x20   CABI_LIVE_ALLOCS.fetch_sub(1)\n\
             \x20   CABI_LIVE_BYTES.fetch_sub(size)\n\
             }\n\n\
             struct CabiSlice: C, Copy {\n\
             \x20   ptr: CPtr<u8>,\n\
             \x20   len: usize,\n\
             }\n\n\
             fn cabi_free_slice(slice: CabiSlice) {\n\
             \x20   if slice.len > 0 && unsafe { !slice.ptr.is_null() } {\n\
             \x20       unsafe { cabi_dealloc(slice.ptr, slice.len, 1) }\n\
             \x20   }\n\
             }\n\n\
             fn cabi_lift_string(ptr: CPtr<u8>, len: usize): Result<String, i32> {\n\
             \x20   if len == 0 {\n\
             \x20       return Result.Ok(String.new())\n\
             \x20   }\n\
             \x20   if unsafe { ptr.is_null() } {\n\
             \x20       return Result.Err(CABI_ERR_NULL_PTR)\n\
             \x20   }\n\
             \x20   let res = from_utf8(unsafe { __slice_raw(ptr, len) })\n\
             \x20   unsafe { cabi_dealloc(ptr, len, 1) }\n\
             \x20   match res {\n\
             \x20       Result.Ok(s) => Result.Ok(s),\n\
             \x20       Result.Err(_) => Result.Err(CABI_ERR_INVALID_UTF8),\n\
             \x20   }\n\
             }\n\n\
             fn cabi_lower_string(value: String): Result<CabiSlice, i32> {\n\
             \x20   let bytes = value.as_bytes()\n\
             \x20   let len = bytes.len()\n\
             \x20   if len == 0 {\n\
             \x20       return Result.Ok(CabiSlice { ptr: unsafe { CPtr<u8>.null() }, len: 0 })\n\
             \x20   }\n\
             \x20   let ptr = unsafe { cabi_realloc(CPtr<u8>.null(), 0, 1, len) }\n\
             \x20   if unsafe { ptr.is_null() } {\n\
             \x20       return Result.Err(CABI_ERR_ALLOC)\n\
             \x20   }\n\
             \x20   let mut i: usize = 0\n\
             \x20   while i < len {\n\
             \x20       unsafe { *(ptr + i) = bytes[i] }\n\
             \x20       i = i + 1\n\
             \x20   }\n\
             \x20   Result.Ok(CabiSlice { ptr, len })\n\
             }\n",
        );

        // Variant adapters
        for variant in &self.variants {
            render_variant_adapter(variant, &mut out);
        }

        // Exported function adapters
        for func in &self.functions {
            render_function_adapter(func, &mut out);
        }

        out
    }
}

fn cabi_variant_struct_name(carrot_name: &str) -> String {
    format!("Cabi{carrot_name}")
}

fn cabi_variant_zero(carrot_name: &str) -> String {
    format!("cabi_zero_{}()", carrot_name.to_ascii_lowercase())
}

fn render_variant_adapter(variant: &WitVariant, out: &mut String) {
    let cname = &variant.carrot_name;
    let lower_name = cname.to_ascii_lowercase();
    let sname = cabi_variant_struct_name(cname);

    let _ = writeln!(
        out,
        "\nstruct {sname}: C, Copy {{\n\
         \x20   tag: u32,\n\
         \x20   payload_int: i64,\n\
         \x20   payload_float: f64,\n\
         \x20   payload_ptr: CPtr<u8>,\n\
         \x20   payload_len: usize,\n\
         }}\n\n\
         fn cabi_zero_{lower_name}(): {sname} {{\n\
         \x20   {sname} {{\n\
         \x20       tag: 0,\n\
         \x20       payload_int: 0,\n\
         \x20       payload_float: 0.0,\n\
         \x20       payload_ptr: unsafe {{ CPtr<u8>.null() }},\n\
         \x20       payload_len: 0,\n\
         \x20   }}\n\
         }}\n"
    );

    // cabi_free_<variant>
    let _ = writeln!(out, "fn cabi_free_{lower_name}(raw: {sname}) {{");
    let string_tags: Vec<usize> = variant
        .cases
        .iter()
        .enumerate()
        .filter_map(|(i, c)| matches!(c.payload, Some(WitType::String)).then_some(i))
        .collect();
    if string_tags.is_empty() {
        out.push_str("    let _ = raw\n");
    } else {
        for tag in &string_tags {
            let _ = writeln!(
                out,
                "    if raw.tag == {tag} {{\n\
                 \x20       cabi_free_slice(CabiSlice {{ ptr: raw.payload_ptr, len: raw.payload_len }})\n\
                 \x20   }}"
            );
        }
    }
    out.push_str("}\n\n");

    // cabi_lift_<variant>
    let _ = writeln!(out, "fn cabi_lift_{lower_name}(raw: {sname}): Result<{cname}, i32> {{");
    for (idx, case) in variant.cases.iter().enumerate() {
        let _ = writeln!(out, "    if raw.tag == {idx} {{");
        match &case.payload {
            None => {
                let _ = writeln!(out, "        return Result.Ok({cname}.{})", case.carrot_name);
            }
            Some(WitType::Bool) => {
                let _ = writeln!(out, "        return Result.Ok({cname}.{}(raw.payload_int != 0))", case.carrot_name);
            }
            Some(ty) if ty.is_signed_int() || ty.is_unsigned_int() => {
                let target = ty.carrot_type_name();
                let _ = writeln!(
                    out,
                    "        return Result.Ok({cname}.{}(raw.payload_int as {target}))",
                    case.carrot_name
                );
            }
            Some(ty) if ty.is_float() => {
                let target = ty.carrot_type_name();
                let _ = writeln!(
                    out,
                    "        return Result.Ok({cname}.{}(raw.payload_float as {target}))",
                    case.carrot_name
                );
            }
            Some(WitType::String) => {
                let _ = writeln!(
                    out,
                    "        match cabi_lift_string(raw.payload_ptr, raw.payload_len) {{\n\
                     \x20           Result.Ok(s) => return Result.Ok({cname}.{}(s)),\n\
                     \x20           Result.Err(code) => return Result.Err(code),\n\
                     \x20       }}",
                    case.carrot_name
                );
            }
            Some(_) => {}
        }
        out.push_str("    }\n");
    }
    out.push_str("    Result.Err(CABI_ERR_INVALID_DISCRIMINANT)\n}\n\n");

    // cabi_lower_<variant>
    let _ = writeln!(out, "fn cabi_lower_{lower_name}(val: {cname}): Result<{sname}, i32> {{");
    out.push_str("    match val {\n");
    for (idx, case) in variant.cases.iter().enumerate() {
        match &case.payload {
            None => {
                let _ = writeln!(
                    out,
                    "        {cname}.{} => Result.Ok({sname} {{ tag: {idx}, payload_int: 0, payload_float: 0.0, payload_ptr: unsafe {{ CPtr<u8>.null() }}, payload_len: 0 }}),",
                    case.carrot_name
                );
            }
            Some(WitType::Bool) => {
                let _ = writeln!(
                    out,
                    "        {cname}.{}(v) => Result.Ok({sname} {{ tag: {idx}, payload_int: if v {{ 1 }} else {{ 0 }}, payload_float: 0.0, payload_ptr: unsafe {{ CPtr<u8>.null() }}, payload_len: 0 }}),",
                    case.carrot_name
                );
            }
            Some(ty) if ty.is_signed_int() || ty.is_unsigned_int() => {
                let _ = writeln!(
                    out,
                    "        {cname}.{}(v) => Result.Ok({sname} {{ tag: {idx}, payload_int: v as i64, payload_float: 0.0, payload_ptr: unsafe {{ CPtr<u8>.null() }}, payload_len: 0 }}),",
                    case.carrot_name
                );
            }
            Some(ty) if ty.is_float() => {
                let _ = writeln!(
                    out,
                    "        {cname}.{}(v) => Result.Ok({sname} {{ tag: {idx}, payload_int: 0, payload_float: v as f64, payload_ptr: unsafe {{ CPtr<u8>.null() }}, payload_len: 0 }}),",
                    case.carrot_name
                );
            }
            Some(WitType::String) => {
                let _ = writeln!(
                    out,
                    "        {cname}.{}(v) => match cabi_lower_string(v) {{\n\
                     \x20           Result.Ok(s) => Result.Ok({sname} {{ tag: {idx}, payload_int: 0, payload_float: 0.0, payload_ptr: s.ptr, payload_len: s.len }}),\n\
                     \x20           Result.Err(code) => Result.Err(code),\n\
                     \x20       }},",
                    case.carrot_name
                );
            }
            Some(_) => {}
        }
    }
    out.push_str("    }\n}\n");
}

fn cabi_field_ty_and_zero(ty: &WitType) -> (String, String) {
    match ty {
        WitType::Unit => ("u8".to_string(), "0".to_string()),
        WitType::Bool => ("u8".to_string(), "0".to_string()),
        WitType::U8
        | WitType::U16
        | WitType::U32
        | WitType::U64
        | WitType::S8
        | WitType::S16
        | WitType::S32
        | WitType::S64 => (ty.carrot_type_name(), "0".to_string()),
        WitType::F32 | WitType::F64 => (ty.carrot_type_name(), "0.0".to_string()),
        WitType::String => {
            ("CabiSlice".to_string(), "CabiSlice { ptr: unsafe { CPtr<u8>.null() }, len: 0 }".to_string())
        }
        WitType::Variant { carrot_name, .. } => (cabi_variant_struct_name(carrot_name), cabi_variant_zero(carrot_name)),
        WitType::Result { .. } => unreachable!("nested result is rejected"),
    }
}

fn emit_lower_expr(ty: &WitType, value_expr: &str, ok_target: &str) -> String {
    match ty {
        WitType::Unit => format!("let {ok_target}: u8 = 0"),
        WitType::Bool => format!("let {ok_target}: u8 = if {value_expr} {{ 1 }} else {{ 0 }}"),
        WitType::U8
        | WitType::U16
        | WitType::U32
        | WitType::U64
        | WitType::S8
        | WitType::S16
        | WitType::S32
        | WitType::S64
        | WitType::F32
        | WitType::F64 => {
            format!("let {ok_target} = {value_expr}")
        }
        WitType::String => format!(
            "let {ok_target} = match cabi_lower_string({value_expr}) {{\n\
             \x20       Result.Ok(s) => s,\n\
             \x20       Result.Err(code) => return code,\n\
             \x20   }}"
        ),
        WitType::Variant { carrot_name, .. } => {
            let lower = carrot_name.to_ascii_lowercase();
            format!(
                "let {ok_target} = match cabi_lower_{lower}({value_expr}) {{\n\
                 \x20       Result.Ok(v) => v,\n\
                 \x20       Result.Err(code) => return code,\n\
                 \x20   }}"
            )
        }
        WitType::Result { .. } => unreachable!("nested result is rejected"),
    }
}

fn emit_free_stmt(ty: &WitType, field_expr: &str) -> Option<String> {
    match ty {
        WitType::String => Some(format!("cabi_free_slice({field_expr})")),
        WitType::Variant { carrot_name, .. } => {
            Some(format!("cabi_free_{}({field_expr})", carrot_name.to_ascii_lowercase()))
        }
        _ => None,
    }
}

fn render_function_adapter(func: &WitFunction, out: &mut String) {
    let fname = &func.carrot_name;
    let ret_struct = format!("CabiRet_{fname}");

    // 1. Return struct
    let _ = writeln!(out, "\nstruct {ret_struct}: C, Copy {{");
    match &func.result {
        WitType::Result { ok, err } => {
            let (ok_ty, _) = cabi_field_ty_and_zero(ok);
            let (err_ty, _) = cabi_field_ty_and_zero(err);
            out.push_str("    is_err: u8,\n");
            let _ = writeln!(out, "    ok_val: {ok_ty},");
            let _ = writeln!(out, "    err_val: {err_ty},");
        }
        other => {
            let (val_ty, _) = cabi_field_ty_and_zero(other);
            let _ = writeln!(out, "    value: {val_ty},");
        }
    }
    out.push_str("}\n\n");

    // 2. Signature of `cabi_export_<fname>`
    let mut c_params: Vec<String> = Vec::new();
    for p in &func.params {
        match &p.ty {
            WitType::String => {
                c_params.push(format!("{}_ptr: CPtr<u8>", p.carrot_name));
                c_params.push(format!("{}_len: usize", p.carrot_name));
            }
            WitType::Variant { carrot_name, .. } => {
                c_params.push(format!("{}: {}", p.carrot_name, cabi_variant_struct_name(carrot_name)));
            }
            other => {
                let scalar = other.carrot_scalar_type().expect("supported param scalar");
                c_params.push(format!("{}: {scalar}", p.carrot_name));
            }
        }
    }
    c_params.push(format!("ret_ptr: CPtr<{ret_struct}>"));
    let _ = writeln!(out, "c fn cabi_export_{fname}({}): i32 {{", c_params.join(", "));

    // Helper closure to release unlifted parameters from `start_idx` onward if an error occurs before lifting them.
    let cleanup_from = |start_idx: usize, indent: &str| -> String {
        let mut s = String::new();
        for p in func.params.iter().skip(start_idx) {
            match &p.ty {
                WitType::String => {
                    let _ = writeln!(
                        s,
                        "{indent}cabi_free_slice(CabiSlice {{ ptr: {}_ptr, len: {}_len }})",
                        p.carrot_name, p.carrot_name
                    );
                }
                WitType::Variant { carrot_name, .. } => {
                    let _ = writeln!(s, "{indent}cabi_free_{}({})", carrot_name.to_ascii_lowercase(), p.carrot_name);
                }
                _ => {}
            }
        }
        s
    };

    // Null ret_ptr check (with full cleanup of all caller-owned transfer buffers)
    out.push_str("    if unsafe { ret_ptr.is_null() } {\n");
    out.push_str(&cleanup_from(0, "        "));
    out.push_str("        return CABI_ERR_NULL_PTR\n    }\n");

    // Lift each parameter in order; on error, free any remaining unlifted parameters
    let mut call_args = Vec::new();
    for (idx, p) in func.params.iter().enumerate() {
        let lifted = format!("arg_{}", p.carrot_name);
        match &p.ty {
            WitType::Bool => {
                let _ = writeln!(out, "    let {lifted}: bool = {} != 0", p.carrot_name);
            }
            WitType::String => {
                let _ = writeln!(
                    out,
                    "    let {lifted} = match cabi_lift_string({}_ptr, {}_len) {{\n\
                     \x20       Result.Ok(v) => v,\n\
                     \x20       Result.Err(code) => {{\n\
                     {}\
                     \x20           return code\n\
                     \x20       }}\n\
                     \x20   }}",
                    p.carrot_name,
                    p.carrot_name,
                    cleanup_from(idx + 1, "            ")
                );
            }
            WitType::Variant { carrot_name, .. } => {
                let lower = carrot_name.to_ascii_lowercase();
                let _ = writeln!(
                    out,
                    "    let {lifted} = match cabi_lift_{lower}({}) {{\n\
                     \x20       Result.Ok(v) => v,\n\
                     \x20       Result.Err(code) => {{\n\
                     {}\
                     \x20           return code\n\
                     \x20       }}\n\
                     \x20   }}",
                    p.carrot_name,
                    cleanup_from(idx + 1, "            ")
                );
            }
            _ => {
                let _ = writeln!(out, "    let {lifted} = {}", p.carrot_name);
            }
        }
        call_args.push(lifted);
    }

    // Call Carrot function and lower result
    match &func.result {
        WitType::Unit => {
            let _ = writeln!(out, "    {fname}({})", call_args.join(", "));
            let _ = writeln!(out, "    unsafe {{ *ret_ptr = {ret_struct} {{ value: 0 }} }}");
        }
        WitType::Result { ok, err } => {
            let (_, ok_zero) = cabi_field_ty_and_zero(ok);
            let (_, err_zero) = cabi_field_ty_and_zero(err);
            let _ = writeln!(out, "    match {fname}({}) {{", call_args.join(", "));
            out.push_str("        Result.Ok(ok_v) => {\n");
            let _ = writeln!(out, "            {}", emit_lower_expr(ok, "ok_v", "lowered_ok"));
            let _ = writeln!(
                out,
                "            unsafe {{ *ret_ptr = {ret_struct} {{ is_err: 0, ok_val: lowered_ok, err_val: {err_zero} }} }}"
            );
            out.push_str("        }\n");
            out.push_str("        Result.Err(err_v) => {\n");
            let _ = writeln!(out, "            {}", emit_lower_expr(err, "err_v", "lowered_err"));
            let _ = writeln!(
                out,
                "            unsafe {{ *ret_ptr = {ret_struct} {{ is_err: 1, ok_val: {ok_zero}, err_val: lowered_err }} }}"
            );
            out.push_str("        }\n");
            out.push_str("    }\n");
        }
        other => {
            let _ = writeln!(out, "    let res = {fname}({})", call_args.join(", "));
            let _ = writeln!(out, "    {}", emit_lower_expr(other, "res", "lowered"));
            let _ = writeln!(out, "    unsafe {{ *ret_ptr = {ret_struct} {{ value: lowered }} }}");
        }
    }
    out.push_str("    CABI_OK\n}\n\n");

    // 3. Post-return cleanup `cabi_post_<fname>`
    let _ = writeln!(out, "c fn cabi_post_{fname}(ret_ptr: CPtr<{ret_struct}>) {{");
    out.push_str("    if unsafe { ret_ptr.is_null() } {\n        return\n    }\n");
    out.push_str("    let ret = unsafe { *ret_ptr }\n");
    match &func.result {
        WitType::Result { ok, err } => {
            let (_, ok_zero) = cabi_field_ty_and_zero(ok);
            let (_, err_zero) = cabi_field_ty_and_zero(err);
            let ok_free = emit_free_stmt(ok, "ret.ok_val");
            let err_free = emit_free_stmt(err, "ret.err_val");
            if ok_free.is_none() && err_free.is_none() {
                out.push_str("    let _ = ret\n");
            } else {
                out.push_str("    if ret.is_err == 0 {\n");
                if let Some(stmt) = ok_free {
                    let _ = writeln!(out, "        {stmt}");
                }
                out.push_str("    } else {\n");
                if let Some(stmt) = err_free {
                    let _ = writeln!(out, "        {stmt}");
                }
                out.push_str("    }\n");
                let _ = writeln!(
                    out,
                    "    unsafe {{ *ret_ptr = {ret_struct} {{ is_err: ret.is_err, ok_val: {ok_zero}, err_val: {err_zero} }} }}"
                );
            }
        }
        other => {
            if let Some(stmt) = emit_free_stmt(other, "ret.value") {
                let (_, zero) = cabi_field_ty_and_zero(other);
                let _ = writeln!(out, "    {stmt}");
                let _ = writeln!(out, "    unsafe {{ *ret_ptr = {ret_struct} {{ value: {zero} }} }}");
            } else {
                out.push_str("    let _ = ret\n");
            }
        }
    }
    out.push_str("}\n");
}

/// Converts a Carrot identifier (`PascalCase` or `snake_case`) into valid WIT `kebab-case`.
pub(crate) fn to_kebab_case(name: &str) -> String {
    let mut out = String::new();
    let mut prev_lower_or_digit = false;
    for ch in name.chars() {
        if ch == '_' || ch == '-' {
            if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
            prev_lower_or_digit = false;
        } else if ch.is_ascii_uppercase() {
            if prev_lower_or_digit && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = false;
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    out.trim_matches('-').to_string()
}

/// Validates a WIT package string (`namespace:name` or `namespace:name@x.y.z`).
pub(crate) fn validate_wit_package(pkg: &str) -> Result<(), String> {
    let (ns, rest) = pkg.split_once(':').ok_or_else(|| {
        format!("invalid `--wit-package` `{pkg}` (expected `<namespace>:<name>[@<semver>]`, e.g. `carrot:demo@0.1.0`)")
    })?;
    let (name, version) = match rest.split_once('@') {
        Some((n, v)) => (n, Some(v)),
        None => (rest, None),
    };
    let is_kebab = |s: &str| {
        !s.is_empty()
            && s.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
            && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !s.ends_with('-')
            && !s.contains("--")
    };
    if !is_kebab(ns) || !is_kebab(name) {
        return Err(format!(
            "invalid `--wit-package` `{pkg}`: namespace and package name must be lowercase kebab-case identifiers"
        ));
    }
    if let Some(ver) = version {
        let parts: Vec<&str> = ver.split('.').collect();
        if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
            return Err(format!("invalid `--wit-package` version `{ver}` (expected `MAJOR.MINOR.PATCH`)"));
        }
    }
    Ok(())
}

pub(crate) fn run(
    target_path: &Path,
    out_wit: &Path,
    adapter_out: Option<&Path>,
    wit_package: Option<&str>,
    wit_module: Option<&str>,
    diagnostics: &DiagnosticOptions,
) -> ExitCode {
    if let Some(pkg) = wit_package
        && let Err(msg) = validate_wit_package(pkg)
    {
        return crate::cli::usage_error("bindgen", &msg);
    }

    let options = CompileOptions {
        profile: crate::profile::Profile::dev(),
        debug: false,
        profile_alloc: false,
        profile_cpu: false,
        strip: false,
        lto: false,
        pgo_generate: false,
        pgo_use: None,
        emit_ir: None,
        emit: None,
        check_only: false,
        entry_append: None,
        incremental: false,
        link_libs: &[],
        mode: EntryMode::Test,
        diagnostics,
        const_steps: None,
        instantiation_depth: None,
        emit_deps: None,
        run_build_scripts: true,
        locked: false,
        features: Default::default(),
        offline: false,
        report_clean: false,
        jobs: crate::jobs_or_default(None),
        sanitize: Default::default(),
        fuzz_target: None,
        verbose: false,
        status: None,
    };
    let front = match front_end(target_path, &options, &SourceOverrides::new()) {
        Ok(front) => front,
        Err(code) => return code,
    };
    let render = render_options(diagnostics, std::io::stderr().is_terminal());
    if front.diags.has_errors() {
        eprint!("{}", front.diags.render_with(&front.sources, &render).text);
        eprintln!("error: could not check {} (fix the errors before generating WIT)", target_path.display());
        return ExitCode::from(1);
    }
    let Some(program) = front.program.as_ref() else {
        eprintln!("error: could not check {}", target_path.display());
        return ExitCode::from(1);
    };

    let stem =
        target_path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty() && *s != ".").unwrap_or("component");
    let kebab_stem = {
        let k = to_kebab_case(stem);
        if k.is_empty() { "component".to_string() } else { k }
    };
    let package = wit_package.map_or_else(|| format!("carrot:{kebab_stem}@0.1.0"), str::to_string);
    let interface_name = kebab_stem.clone();
    let world_name = format!("{kebab_stem}-world");
    let source_module = wit_module.map_or_else(|| stem.replace('-', "_"), str::to_string);

    let mut diags = Diagnostics::default();
    let world = build_world(&front, program, package, world_name, interface_name, &mut diags);
    if diags.has_errors() {
        eprint!("{}", diags.render_with(&front.sources, &render).text);
        let total = diags.iter().count();
        let plural = if total == 1 { "" } else { "s" };
        eprintln!("error: could not generate WIT for {} ({total} error{plural})", target_path.display());
        return ExitCode::from(1);
    }
    if world.functions.is_empty() {
        eprintln!("error: {} exports no public concrete functions eligible for WIT generation", target_path.display());
        return ExitCode::from(1);
    }

    if let Err(code) = crate::bindgen::write_file(&out_wit.display().to_string(), &world.render_wit()) {
        return code;
    }
    if let Some(adapter_path) = adapter_out
        && let Err(code) =
            crate::bindgen::write_file(&adapter_path.display().to_string(), &world.render_adapter(&source_module))
    {
        return code;
    }
    crate::forget_on_exit(front);
    ExitCode::SUCCESS
}

fn entry_files(front: &FrontEnd) -> Vec<FileId> {
    let mut files = Vec::new();
    let mut first = 0usize;
    for (index, package) in front.loaded.packages.iter().enumerate() {
        if index == front.loaded.entry_package {
            let generated = package.dir.as_ref().map(|dir| carrot_query::workspace::target_dir(dir));
            for (offset, module) in package.modules.iter().enumerate() {
                let outside = generated.as_ref().is_some_and(|dir| module.file.starts_with(dir));
                if module.text.is_none() && !outside {
                    files.push(FileId((first + offset) as u32));
                }
            }
        }
        first += package.modules.len();
    }
    files
}

fn build_world(
    front: &FrontEnd,
    program: &Program,
    package: String,
    world_name: String,
    interface_name: String,
    diags: &mut Diagnostics,
) -> WitWorld {
    let mut collector = WitCollector::new(program);
    let mut functions = Vec::new();
    let mut seen_wit_fns: HashSet<String> = HashSet::new();

    for file in entry_files(front) {
        let ast = &front.parsed[file.0 as usize].1;
        for item in &ast.items {
            let ast::Item::Fn(decl) = item else { continue };
            if decl.is_priv || decl.name.name == "main" {
                continue;
            }
            let span = decl.name.span;
            if decl.is_unsafe {
                diags.error(
                    Code::EXPORT_HEADER,
                    span,
                    format!(
                        "cannot export `unsafe fn {}` to WIT: Component Model exports must be safe",
                        decl.name.name
                    ),
                );
                continue;
            }
            if !decl.generics.is_empty() {
                diags.error(
                    Code::EXPORT_HEADER,
                    span,
                    format!(
                        "cannot export generic function `{}` to WIT: concrete signatures are required",
                        decl.name.name
                    ),
                );
                continue;
            }
            let suffix = format!(".{}", decl.name.name);
            let Some(func) = program
                .functions
                .iter()
                .find(|f| f.span.file == file && (f.span == decl.span || f.span == span))
                .or_else(|| {
                    program
                        .functions
                        .iter()
                        .find(|f| f.span.file == file && (f.name == decl.name.name || f.name.ends_with(&suffix)))
                })
            else {
                continue;
            };
            let wit_name = to_kebab_case(&decl.name.name);
            if !seen_wit_fns.insert(wit_name.clone()) {
                diags.error(
                    Code::EXPORT_HEADER,
                    span,
                    format!("two exported WIT functions collide on kebab-case name `{wit_name}`"),
                );
                continue;
            }
            match collector.function(&decl.name.name, wit_name, func, span) {
                Ok(wit_fn) => functions.push(wit_fn),
                Err((err_span, message)) => {
                    diags.error(
                        Code::EXPORT_HEADER,
                        err_span,
                        format!("cannot export `{}` to WIT: {message}", decl.name.name),
                    );
                }
            }
        }
    }

    functions.sort_by(|a, b| a.wit_name.cmp(&b.wit_name));
    let variants: Vec<WitVariant> = collector.variants.into_values().collect();
    WitWorld { package, world_name, interface_name, variants, functions }
}

struct WitCollector<'a> {
    program: &'a Program,
    variants: BTreeMap<String, WitVariant>,
    visiting_enums: HashSet<usize>,
}

impl<'a> WitCollector<'a> {
    fn new(program: &'a Program) -> Self {
        Self { program, variants: BTreeMap::new(), visiting_enums: HashSet::new() }
    }

    fn function(
        &mut self,
        carrot_name: &str,
        wit_name: String,
        func: &carrot_tir::Function,
        span: Span,
    ) -> Result<WitFunction, (Span, String)> {
        let mut params = Vec::new();
        for id in &func.params {
            let local = &func.locals[id.0];
            let ty =
                self.convert(&local.ty, false).map_err(|why| (span, format!("parameter `{}`: {why}", local.name)))?;
            if matches!(ty, WitType::Unit | WitType::Result { .. }) {
                return Err((
                    span,
                    format!(
                        "parameter `{}` has type `{}` which is only supported as a return type in the constrained WIT subset",
                        local.name, local.ty
                    ),
                ));
            }
            params.push(WitParam { carrot_name: local.name.clone(), wit_name: to_kebab_case(&local.name), ty });
        }
        let result = self.convert(&func.ret, true).map_err(|why| (span, format!("return type: {why}")))?;
        Ok(WitFunction { carrot_name: carrot_name.to_string(), wit_name, params, result })
    }

    fn convert(&mut self, ty: &Ty, allow_result_and_unit: bool) -> Result<WitType, String> {
        match ty {
            Ty::Unit if allow_result_and_unit => Ok(WitType::Unit),
            Ty::Unit => Err("unit `()` is not supported as a value payload in the constrained WIT subset".to_string()),
            Ty::Bool => Ok(WitType::Bool),
            Ty::Int(IntTy::U8) => Ok(WitType::U8),
            Ty::Int(IntTy::U16) => Ok(WitType::U16),
            Ty::Int(IntTy::U32) => Ok(WitType::U32),
            Ty::Int(IntTy::U64) => Ok(WitType::U64),
            Ty::Int(IntTy::I8) => Ok(WitType::S8),
            Ty::Int(IntTy::I16) => Ok(WitType::S16),
            Ty::Int(IntTy::I32) => Ok(WitType::S32),
            Ty::Int(IntTy::I64) => Ok(WitType::S64),
            Ty::Int(IntTy::Usize | IntTy::Isize) => Err(format!(
                "`{ty}` is pointer-width-dependent; use fixed-width integers (`u32`/`u64`/`i32`/`i64`) for portable WIT"
            )),
            Ty::Int(IntTy::I128 | IntTy::U128) => {
                Err(format!("`{ty}` is not supported in WIT; use 64-bit or narrower integers"))
            }
            Ty::Float(FloatTy::F32) => Ok(WitType::F32),
            Ty::Float(FloatTy::F64) => Ok(WitType::F64),
            Ty::String => Ok(WitType::String),
            Ty::Str | Ty::Slice(_) | Ty::Ref { .. } => Err(format!(
                "borrowed reference or view `{ty}` cannot cross the WIT Canonical ABI boundary; pass owned values such as `String`"
            )),
            Ty::CPtr(_) => Err(format!("raw C pointer `{ty}` is excluded from the constrained WIT subset")),
            Ty::Fn { .. } | Ty::Any(_) => {
                Err(format!("higher-order or dynamic type `{ty}` is excluded from the constrained WIT subset"))
            }
            Ty::Heap(_, _) => Err(format!("heap pointer `{ty}` is excluded from the constrained WIT subset")),
            Ty::Struct(adt) => {
                if is_excluded_platform_type(&adt.name) {
                    return Err(format!(
                        "`{}` belongs to host/platform capabilities (threads, HTTP, networking, or browser) explicitly excluded from the constrained WIT subset",
                        adt.name
                    ));
                }
                Err(format!(
                    "struct `{}` is outside the constrained WIT subset (supported: scalars, `String`, `Result<T, E>`, and tagged enum `variant`)",
                    adt.name
                ))
            }
            Ty::Enum(adt) => {
                let def = &self.program.enums[adt.id];
                if def.lang == Some(LangItem::Result) {
                    if !allow_result_and_unit {
                        return Err("nested `Result` is not supported in the constrained WIT subset".to_string());
                    }
                    return self.convert_result(def);
                }
                if is_excluded_platform_type(&adt.name) {
                    return Err(format!(
                        "`{}` belongs to host/platform capabilities explicitly excluded from the constrained WIT subset",
                        adt.name
                    ));
                }
                self.convert_variant(adt.id, &adt.name)
            }
            other => Err(format!(
                "`{other}` is outside the constrained WIT subset (supported: scalars, `String`, `Result<T, E>`, and tagged enum `variant`)"
            )),
        }
    }

    fn convert_result(&mut self, def: &EnumDef) -> Result<WitType, String> {
        let ok_ty = def.variants.first().and_then(|v| v.fields.first()).map(|f| &f.ty);
        let err_ty = def.variants.get(1).and_then(|v| v.fields.first()).map(|f| &f.ty);
        let ok = match ok_ty {
            None | Some(Ty::Unit) => WitType::Unit,
            Some(t) => self.convert(t, false)?,
        };
        let err = match err_ty {
            None | Some(Ty::Unit) => WitType::Unit,
            Some(t) => self.convert(t, false)?,
        };
        Ok(WitType::Result { ok: Box::new(ok), err: Box::new(err) })
    }

    fn convert_variant(&mut self, id: usize, display: &str) -> Result<WitType, String> {
        if display.contains('<') {
            return Err(format!("generic enum `{display}` is not supported in the constrained WIT subset"));
        }
        let carrot_name = display.rsplit('.').next().unwrap_or(display).to_string();
        let wit_name = to_kebab_case(&carrot_name);
        if self.variants.contains_key(&wit_name) {
            return Ok(WitType::Variant { carrot_name, wit_name });
        }
        if !self.visiting_enums.insert(id) {
            return Err(format!("recursive enum `{carrot_name}` is not supported in the constrained WIT subset"));
        }
        let def = &self.program.enums[id];
        if def.variants.is_empty() {
            self.visiting_enums.remove(&id);
            return Err(format!("empty enum `{carrot_name}` cannot be represented as a WIT `variant`"));
        }
        let mut cases = Vec::new();
        for v in &def.variants {
            if v.fields.len() > 1 {
                self.visiting_enums.remove(&id);
                return Err(format!(
                    "enum variant `{}.{}` has {} fields; the constrained WIT `variant` subset supports unit or single-payload variants",
                    carrot_name,
                    v.name,
                    v.fields.len()
                ));
            }
            let payload = match v.fields.first() {
                None => None,
                Some(field) => {
                    let pty = self
                        .convert(&field.ty, false)
                        .map_err(|why| format!("variant `{}.{}` payload: {why}", carrot_name, v.name))?;
                    if matches!(pty, WitType::Variant { .. } | WitType::Result { .. }) {
                        self.visiting_enums.remove(&id);
                        return Err(format!(
                            "variant `{}.{}` payload `{}` cannot nest another variant or result in the constrained WIT subset",
                            carrot_name, v.name, field.ty
                        ));
                    }
                    Some(pty)
                }
            };
            cases.push(WitVariantCase { carrot_name: v.name.clone(), wit_name: to_kebab_case(&v.name), payload });
        }
        self.visiting_enums.remove(&id);
        self.variants.insert(
            wit_name.clone(),
            WitVariant { carrot_name: carrot_name.clone(), wit_name: wit_name.clone(), cases },
        );
        Ok(WitType::Variant { carrot_name, wit_name })
    }
}

fn is_excluded_platform_type(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("thread.")
        || lower.contains("task.")
        || lower.contains("channel.")
        || lower.contains("net.")
        || lower.contains("http.")
        || lower.contains("browser.")
        || lower.contains("joinhandle")
        || lower.contains("tcplistener")
        || lower.contains("tcpstream")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_world() -> WitWorld {
        WitWorld {
            package: "carrot:demo@0.1.0".to_string(),
            world_name: "demo-world".to_string(),
            interface_name: "demo".to_string(),
            variants: vec![WitVariant {
                carrot_name: "Payload".to_string(),
                wit_name: "payload".to_string(),
                cases: vec![
                    WitVariantCase { carrot_name: "Empty".to_string(), wit_name: "empty".to_string(), payload: None },
                    WitVariantCase {
                        carrot_name: "Number".to_string(),
                        wit_name: "number".to_string(),
                        payload: Some(WitType::S32),
                    },
                    WitVariantCase {
                        carrot_name: "Text".to_string(),
                        wit_name: "text".to_string(),
                        payload: Some(WitType::String),
                    },
                ],
            }],
            functions: vec![
                WitFunction {
                    carrot_name: "add_numbers".to_string(),
                    wit_name: "add-numbers".to_string(),
                    params: vec![
                        WitParam { carrot_name: "a".to_string(), wit_name: "a".to_string(), ty: WitType::S32 },
                        WitParam { carrot_name: "b".to_string(), wit_name: "b".to_string(), ty: WitType::S32 },
                    ],
                    result: WitType::S32,
                },
                WitFunction {
                    carrot_name: "describe".to_string(),
                    wit_name: "describe".to_string(),
                    params: vec![WitParam {
                        carrot_name: "item".to_string(),
                        wit_name: "item".to_string(),
                        ty: WitType::Variant { carrot_name: "Payload".to_string(), wit_name: "payload".to_string() },
                    }],
                    result: WitType::Result { ok: Box::new(WitType::String), err: Box::new(WitType::String) },
                },
            ],
        }
    }

    #[test]
    fn renders_valid_deterministic_wit() {
        let world = sample_world();
        let wit = world.render_wit();
        assert_eq!(wit, world.render_wit());
        assert!(wit.contains("package carrot:demo@0.1.0;\n"), "{wit}");
        assert!(wit.contains("interface demo {\n"), "{wit}");
        assert!(wit.contains("  variant payload {\n    empty,\n    number(s32),\n    text(string),\n  }\n"), "{wit}");
        assert!(wit.contains("  add-numbers: func(a: s32, b: s32) -> s32;\n"), "{wit}");
        assert!(wit.contains("  describe: func(item: payload) -> result<string, string>;\n"), "{wit}");
        assert!(wit.contains("world demo-world {\n  export demo;\n}\n"), "{wit}");
    }

    #[test]
    fn renders_canonical_abi_adapter_with_realloc_and_cleanup() {
        let adapter = sample_world().render_adapter("demo");
        assert!(adapter.contains("use demo.{Payload, add_numbers, describe}"), "{adapter}");
        assert!(adapter.contains("c fn cabi_realloc("), "{adapter}");
        assert!(adapter.contains("c fn cabi_dealloc("), "{adapter}");
        assert!(adapter.contains("fn cabi_lift_string("), "{adapter}");
        assert!(adapter.contains("fn cabi_lower_string("), "{adapter}");
        assert!(adapter.contains("fn cabi_lift_payload("), "{adapter}");
        assert!(adapter.contains("fn cabi_lower_payload("), "{adapter}");
        assert!(adapter.contains("c fn cabi_export_add_numbers("), "{adapter}");
        assert!(adapter.contains("c fn cabi_export_describe("), "{adapter}");
        assert!(adapter.contains("c fn cabi_post_describe("), "{adapter}");
    }

    #[test]
    fn kebab_case_and_package_validation() {
        assert_eq!(to_kebab_case("MyVariantName"), "my-variant-name");
        assert_eq!(to_kebab_case("add_numbers"), "add-numbers");
        assert!(validate_wit_package("carrot:demo@0.1.0").is_ok());
        assert!(validate_wit_package("my-org:my-pkg").is_ok());
        assert!(validate_wit_package("Bad:Pkg").is_err());
        assert!(validate_wit_package("missing_colon").is_err());
        assert!(validate_wit_package("carrot:demo@1.2").is_err());
    }
}
