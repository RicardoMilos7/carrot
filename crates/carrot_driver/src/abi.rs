//! Target-specific ABI inventory and compatibility diffing for native library exports (`spec/bindgen.md`, BG14,
//! issue #1848).
//!
//! A generated C header documents declarations, not target ABI preservation. This module extracts a deterministic,
//! target-tagged JSON inventory (`schema_version: 1`) of a package's exported `c fn` symbols, reachable `: C`
//! records (with exact target sizes, alignments, packing, and field offsets), enums, and constants, and compares two
//! inventories for the same target to classify compatible additions vs breaking ABI changes. Cross-target
//! comparisons are rejected as a hard error.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

use carrot_bindgen::export::is_c_identifier;
use carrot_diag::{Code, Diagnostics, FileId};
use carrot_lsp::json::Json;
use carrot_syntax::ast;
use carrot_tir::target::Target;
use carrot_tir::{ExprKind, FloatTy, IntTy, Program, Ty};

use crate::{CompileOptions, DiagnosticOptions, EntryMode, FrontEnd, SourceOverrides, front_end, render_options};

pub const ABI_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiffFormat {
    Human,
    Json,
}

/// Complete, deterministic ABI inventory for one target triple.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiReport {
    pub schema_version: u32,
    pub target: String,
    pub pointer_width: u32,
    pub endianness: String,
    pub functions: Vec<AbiFunction>,
    pub records: Vec<AbiRecord>,
    pub enums: Vec<AbiEnum>,
    pub constants: Vec<AbiConstant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiFunction {
    pub name: String,
    pub calling_convention: String,
    pub variadic: bool,
    pub params: Vec<AbiParam>,
    pub return_type: AbiType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiParam {
    pub name: String,
    pub ty: AbiType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiRecord {
    pub name: String,
    pub kind: String, // "struct" | "union"
    pub opaque: bool,
    pub packed: Option<u64>,
    pub size: u64,
    pub align: u64,
    pub fields: Vec<AbiField>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiField {
    pub name: String,
    pub ty: AbiType,
    pub offset: u64,
    pub size: u64,
    pub align: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiEnum {
    pub name: String,
    pub repr_width: u32,
    pub repr_signed: bool,
    pub variants: Vec<AbiEnumVariant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiEnumVariant {
    pub name: String,
    pub discriminant: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiConstant {
    pub name: String,
    pub ty: AbiType,
    pub value: String,
}

/// Target-resolved ABI type representation carrying exact widths and signedness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AbiType {
    Void,
    Bool { width: u32 },
    Int { width: u32, signed: bool, carrot: String },
    Float { width: u32, carrot: String },
    Pointer { width: u32, pointee: Box<AbiType> },
    Array { element: Box<AbiType>, len: u64 },
    Struct { name: String },
    Union { name: String },
    Enum { name: String },
    FnPtr { calling_convention: String, variadic: bool, params: Vec<AbiType>, return_type: Box<AbiType> },
}

impl AbiType {
    pub(crate) fn describe(&self) -> String {
        match self {
            AbiType::Void => "void".to_string(),
            AbiType::Bool { width } => format!("bool({width}-bit)"),
            AbiType::Int { width, signed, carrot } => {
                format!("{}({}{width})", carrot, if *signed { "i" } else { "u" })
            }
            AbiType::Float { width, carrot } => format!("{carrot}(f{width})"),
            AbiType::Pointer { width, pointee } => format!("*({width}-bit) {}", pointee.describe()),
            AbiType::Array { element, len } => format!("[{}; {len}]", element.describe()),
            AbiType::Struct { name } => format!("struct {name}"),
            AbiType::Union { name } => format!("union {name}"),
            AbiType::Enum { name } => format!("enum {name}"),
            AbiType::FnPtr { calling_convention, variadic, params, return_type } => {
                let mut parts: Vec<String> = params.iter().map(AbiType::describe).collect();
                if *variadic {
                    parts.push("...".to_string());
                }
                format!("extern \"{calling_convention}\" fn({}) -> {}", parts.join(", "), return_type.describe())
            }
        }
    }

    fn to_json(&self) -> Json {
        match self {
            AbiType::Void => Json::obj().with("kind", "void"),
            AbiType::Bool { width } => Json::obj().with("kind", "bool").with("width", f64::from(*width)),
            AbiType::Int { width, signed, carrot } => Json::obj()
                .with("kind", "int")
                .with("width", f64::from(*width))
                .with("signed", *signed)
                .with("carrot", carrot.as_str()),
            AbiType::Float { width, carrot } => {
                Json::obj().with("kind", "float").with("width", f64::from(*width)).with("carrot", carrot.as_str())
            }
            AbiType::Pointer { width, pointee } => {
                Json::obj().with("kind", "pointer").with("width", f64::from(*width)).with("pointee", pointee.to_json())
            }
            AbiType::Array { element, len } => {
                Json::obj().with("kind", "array").with("element", element.to_json()).with("len", *len as f64)
            }
            AbiType::Struct { name } => Json::obj().with("kind", "struct").with("name", name.as_str()),
            AbiType::Union { name } => Json::obj().with("kind", "union").with("name", name.as_str()),
            AbiType::Enum { name } => Json::obj().with("kind", "enum").with("name", name.as_str()),
            AbiType::FnPtr { calling_convention, variadic, params, return_type } => Json::obj()
                .with("kind", "fn_ptr")
                .with("calling_convention", calling_convention.as_str())
                .with("variadic", *variadic)
                .with("params", Json::Arr(params.iter().map(AbiType::to_json).collect()))
                .with("return_type", return_type.to_json()),
        }
    }

    fn from_json(json: &Json) -> Result<AbiType, String> {
        let kind = json.get("kind").as_str().ok_or("ABI type is missing string field `kind`")?;
        match kind {
            "void" => Ok(AbiType::Void),
            "bool" => Ok(AbiType::Bool { width: json.get("width").as_u32().ok_or("bool type missing `width`")? }),
            "int" => Ok(AbiType::Int {
                width: json.get("width").as_u32().ok_or("int type missing `width`")?,
                signed: json.get("signed").as_bool().ok_or("int type missing `signed`")?,
                carrot: json.get("carrot").as_str().ok_or("int type missing `carrot`")?.to_string(),
            }),
            "float" => Ok(AbiType::Float {
                width: json.get("width").as_u32().ok_or("float type missing `width`")?,
                carrot: json.get("carrot").as_str().ok_or("float type missing `carrot`")?.to_string(),
            }),
            "pointer" => Ok(AbiType::Pointer {
                width: json.get("width").as_u32().ok_or("pointer type missing `width`")?,
                pointee: Box::new(AbiType::from_json(json.get("pointee"))?),
            }),
            "array" => Ok(AbiType::Array {
                element: Box::new(AbiType::from_json(json.get("element"))?),
                len: json_u64(json.get("len"), "array `len`")?,
            }),
            "struct" => {
                Ok(AbiType::Struct { name: json.get("name").as_str().ok_or("struct type missing `name`")?.to_string() })
            }
            "union" => {
                Ok(AbiType::Union { name: json.get("name").as_str().ok_or("union type missing `name`")?.to_string() })
            }
            "enum" => {
                Ok(AbiType::Enum { name: json.get("name").as_str().ok_or("enum type missing `name`")?.to_string() })
            }
            "fn_ptr" => {
                let calling_convention =
                    json.get("calling_convention").as_str().ok_or("fn_ptr missing `calling_convention`")?.to_string();
                let variadic = json.get("variadic").as_bool().ok_or("fn_ptr missing `variadic`")?;
                let params =
                    json.get("params").as_array().iter().map(AbiType::from_json).collect::<Result<Vec<_>, _>>()?;
                let return_type = Box::new(AbiType::from_json(json.get("return_type"))?);
                Ok(AbiType::FnPtr { calling_convention, variadic, params, return_type })
            }
            other => Err(format!("unknown ABI type kind `{other}`")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiChange {
    pub kind: String,
    pub symbol: String,
    pub detail: String,
}

impl AbiChange {
    fn to_json(&self) -> Json {
        Json::obj()
            .with("kind", self.kind.as_str())
            .with("symbol", self.symbol.as_str())
            .with("detail", self.detail.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AbiDiff {
    pub target: String,
    pub compatible_additions: Vec<AbiChange>,
    pub breaking_changes: Vec<AbiChange>,
}

impl AbiDiff {
    pub(crate) fn is_compatible(&self) -> bool {
        self.breaking_changes.is_empty()
    }

    pub(crate) fn to_json(&self) -> Json {
        Json::obj()
            .with("schema_version", f64::from(ABI_SCHEMA_VERSION))
            .with("target", self.target.as_str())
            .with("compatible", self.is_compatible())
            .with("breaking_changes", Json::Arr(self.breaking_changes.iter().map(AbiChange::to_json).collect()))
            .with("compatible_additions", Json::Arr(self.compatible_additions.iter().map(AbiChange::to_json).collect()))
    }

    pub(crate) fn render_human(&self) -> String {
        let mut out = String::new();
        let verdict = if self.is_compatible() { "COMPATIBLE" } else { "BREAKING" };
        let _ = writeln!(out, "ABI compatibility report for target `{}`: {verdict}", self.target);
        let _ = writeln!(
            out,
            "  breaking changes: {}, compatible additions: {}",
            self.breaking_changes.len(),
            self.compatible_additions.len()
        );
        if !self.breaking_changes.is_empty() {
            out.push_str("\nBreaking changes:\n");
            for change in &self.breaking_changes {
                let _ = writeln!(out, "  [{}] {}: {}", change.kind, change.symbol, change.detail);
            }
        }
        if !self.compatible_additions.is_empty() {
            out.push_str("\nCompatible additions:\n");
            for change in &self.compatible_additions {
                let _ = writeln!(out, "  [{}] {}: {}", change.kind, change.symbol, change.detail);
            }
        }
        out
    }
}

impl AbiReport {
    pub(crate) fn to_json(&self) -> Json {
        Json::obj()
            .with("schema_version", f64::from(self.schema_version))
            .with("target", self.target.as_str())
            .with("pointer_width", f64::from(self.pointer_width))
            .with("endianness", self.endianness.as_str())
            .with(
                "functions",
                Json::Arr(
                    self.functions
                        .iter()
                        .map(|f| {
                            Json::obj()
                                .with("name", f.name.as_str())
                                .with("calling_convention", f.calling_convention.as_str())
                                .with("variadic", f.variadic)
                                .with(
                                    "params",
                                    Json::Arr(
                                        f.params
                                            .iter()
                                            .map(|p| {
                                                Json::obj().with("name", p.name.as_str()).with("type", p.ty.to_json())
                                            })
                                            .collect(),
                                    ),
                                )
                                .with("return_type", f.return_type.to_json())
                        })
                        .collect(),
                ),
            )
            .with(
                "records",
                Json::Arr(
                    self.records
                        .iter()
                        .map(|r| {
                            let packed = match r.packed {
                                Some(n) => Json::Num(n as f64),
                                None => Json::Null,
                            };
                            Json::obj()
                                .with("name", r.name.as_str())
                                .with("kind", r.kind.as_str())
                                .with("opaque", r.opaque)
                                .with("packed", packed)
                                .with("size", r.size as f64)
                                .with("align", r.align as f64)
                                .with(
                                    "fields",
                                    Json::Arr(
                                        r.fields
                                            .iter()
                                            .map(|f| {
                                                Json::obj()
                                                    .with("name", f.name.as_str())
                                                    .with("type", f.ty.to_json())
                                                    .with("offset", f.offset as f64)
                                                    .with("size", f.size as f64)
                                                    .with("align", f.align as f64)
                                            })
                                            .collect(),
                                    ),
                                )
                        })
                        .collect(),
                ),
            )
            .with(
                "enums",
                Json::Arr(
                    self.enums
                        .iter()
                        .map(|e| {
                            Json::obj()
                                .with("name", e.name.as_str())
                                .with(
                                    "repr",
                                    Json::obj().with("width", f64::from(e.repr_width)).with("signed", e.repr_signed),
                                )
                                .with(
                                    "variants",
                                    Json::Arr(
                                        e.variants
                                            .iter()
                                            .map(|v| {
                                                Json::obj()
                                                    .with("name", v.name.as_str())
                                                    .with("discriminant", v.discriminant as f64)
                                            })
                                            .collect(),
                                    ),
                                )
                        })
                        .collect(),
                ),
            )
            .with(
                "constants",
                Json::Arr(
                    self.constants
                        .iter()
                        .map(|c| {
                            Json::obj()
                                .with("name", c.name.as_str())
                                .with("type", c.ty.to_json())
                                .with("value", c.value.as_str())
                        })
                        .collect(),
                ),
            )
    }

    pub(crate) fn from_json(json: &Json) -> Result<AbiReport, String> {
        let version = json.get("schema_version").as_u32().ok_or("ABI report is missing integer `schema_version`")?;
        if version != ABI_SCHEMA_VERSION {
            return Err(format!("unsupported ABI report `schema_version` {version} (expected {ABI_SCHEMA_VERSION})"));
        }
        let target = json.get("target").as_str().ok_or("ABI report is missing string `target`")?.to_string();
        if target.is_empty() {
            return Err("ABI report `target` must not be empty".to_string());
        }
        let pointer_width =
            json.get("pointer_width").as_u32().ok_or("ABI report is missing integer `pointer_width`")?;
        let endianness =
            json.get("endianness").as_str().ok_or("ABI report is missing string `endianness`")?.to_string();

        let mut functions = Vec::new();
        for f in json.get("functions").as_array() {
            let name = f.get("name").as_str().ok_or("ABI function missing `name`")?.to_string();
            let calling_convention =
                f.get("calling_convention").as_str().ok_or("ABI function missing `calling_convention`")?.to_string();
            let variadic = f.get("variadic").as_bool().ok_or("ABI function missing `variadic`")?;
            let mut params = Vec::new();
            for p in f.get("params").as_array() {
                let pname = p.get("name").as_str().ok_or("ABI parameter missing `name`")?.to_string();
                let ty = AbiType::from_json(p.get("type"))?;
                params.push(AbiParam { name: pname, ty });
            }
            let return_type = AbiType::from_json(f.get("return_type"))?;
            functions.push(AbiFunction { name, calling_convention, variadic, params, return_type });
        }

        let mut records = Vec::new();
        for r in json.get("records").as_array() {
            let name = r.get("name").as_str().ok_or("ABI record missing `name`")?.to_string();
            let kind = r.get("kind").as_str().ok_or("ABI record missing `kind`")?.to_string();
            let opaque = r.get("opaque").as_bool().ok_or("ABI record missing `opaque`")?;
            let packed =
                if r.get("packed").is_null() { None } else { Some(json_u64(r.get("packed"), "record `packed`")?) };
            let size = json_u64(r.get("size"), "record `size`")?;
            let align = json_u64(r.get("align"), "record `align`")?;
            let mut fields = Vec::new();
            for fld in r.get("fields").as_array() {
                let fname = fld.get("name").as_str().ok_or("ABI field missing `name`")?.to_string();
                let ty = AbiType::from_json(fld.get("type"))?;
                let offset = json_u64(fld.get("offset"), "field `offset`")?;
                let fsize = json_u64(fld.get("size"), "field `size`")?;
                let falign = json_u64(fld.get("align"), "field `align`")?;
                fields.push(AbiField { name: fname, ty, offset, size: fsize, align: falign });
            }
            records.push(AbiRecord { name, kind, opaque, packed, size, align, fields });
        }

        let mut enums = Vec::new();
        for e in json.get("enums").as_array() {
            let name = e.get("name").as_str().ok_or("ABI enum missing `name`")?.to_string();
            let repr = e.get("repr");
            let repr_width = repr.get("width").as_u32().ok_or("ABI enum `repr` missing `width`")?;
            let repr_signed = repr.get("signed").as_bool().ok_or("ABI enum `repr` missing `signed`")?;
            let mut variants = Vec::new();
            for v in e.get("variants").as_array() {
                let vname = v.get("name").as_str().ok_or("ABI enum variant missing `name`")?.to_string();
                let discriminant =
                    v.get("discriminant").as_i64().ok_or("ABI enum variant missing integer `discriminant`")?;
                variants.push(AbiEnumVariant { name: vname, discriminant });
            }
            enums.push(AbiEnum { name, repr_width, repr_signed, variants });
        }

        let mut constants = Vec::new();
        for c in json.get("constants").as_array() {
            let name = c.get("name").as_str().ok_or("ABI constant missing `name`")?.to_string();
            let ty = AbiType::from_json(c.get("type"))?;
            let value = c.get("value").as_str().ok_or("ABI constant missing `value`")?.to_string();
            constants.push(AbiConstant { name, ty, value });
        }

        Ok(AbiReport {
            schema_version: version,
            target,
            pointer_width,
            endianness,
            functions,
            records,
            enums,
            constants,
        })
    }
}

fn json_u64(json: &Json, label: &str) -> Result<u64, String> {
    json.as_f64()
        .filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n <= u64::MAX as f64)
        .map(|n| n as u64)
        .ok_or_else(|| format!("expected non-negative integer for {label}"))
}

/// Compares two ABI reports for the **same** target triple. Cross-target comparisons fail immediately with an error.
pub(crate) fn diff_reports(old: &AbiReport, new: &AbiReport) -> Result<AbiDiff, String> {
    if old.target != new.target {
        return Err(format!(
            "cannot compare ABI reports across different targets: `{}` vs `{}` (ABI compatibility is target-specific)",
            old.target, new.target
        ));
    }
    if old.pointer_width != new.pointer_width || old.endianness != new.endianness {
        return Err(format!(
            "ABI report target architecture metadata disagrees for `{}`: ({}-bit {}) vs ({}-bit {})",
            old.target, old.pointer_width, old.endianness, new.pointer_width, new.endianness
        ));
    }

    let mut breaking = Vec::new();
    let mut additions = Vec::new();

    // 1. Functions
    let old_fns: BTreeMap<&str, &AbiFunction> = old.functions.iter().map(|f| (f.name.as_str(), f)).collect();
    let new_fns: BTreeMap<&str, &AbiFunction> = new.functions.iter().map(|f| (f.name.as_str(), f)).collect();
    for (name, old_f) in &old_fns {
        let Some(new_f) = new_fns.get(name) else {
            breaking.push(AbiChange {
                kind: "symbol_removed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("exported C function `{name}` was removed"),
            });
            continue;
        };
        if old_f.calling_convention != new_f.calling_convention {
            breaking.push(AbiChange {
                kind: "calling_convention_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!(
                    "calling convention changed from `{}` to `{}`",
                    old_f.calling_convention, new_f.calling_convention
                ),
            });
        }
        if old_f.variadic != new_f.variadic {
            breaking.push(AbiChange {
                kind: "variadic_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("variadic changed from `{}` to `{}`", old_f.variadic, new_f.variadic),
            });
        }
        if old_f.params.len() != new_f.params.len() {
            breaking.push(AbiChange {
                kind: "param_count_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("parameter count changed from {} to {}", old_f.params.len(), new_f.params.len()),
            });
        } else {
            for (idx, (op, np)) in old_f.params.iter().zip(new_f.params.iter()).enumerate() {
                if op.ty != np.ty {
                    breaking.push(AbiChange {
                        kind: "param_type_changed".to_string(),
                        symbol: format!("{name}@param{idx}"),
                        detail: format!(
                            "parameter {idx} (`{}`) type changed from `{}` to `{}`",
                            np.name,
                            op.ty.describe(),
                            np.ty.describe()
                        ),
                    });
                }
            }
        }
        if old_f.return_type != new_f.return_type {
            breaking.push(AbiChange {
                kind: "return_type_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!(
                    "return type changed from `{}` to `{}`",
                    old_f.return_type.describe(),
                    new_f.return_type.describe()
                ),
            });
        }
    }
    for name in new_fns.keys() {
        if !old_fns.contains_key(name) {
            additions.push(AbiChange {
                kind: "symbol_added".to_string(),
                symbol: (*name).to_string(),
                detail: format!("new exported C function `{name}`"),
            });
        }
    }

    // 2. Records (`: C` structs / unions / opaque declarations)
    let old_recs: BTreeMap<&str, &AbiRecord> = old.records.iter().map(|r| (r.name.as_str(), r)).collect();
    let new_recs: BTreeMap<&str, &AbiRecord> = new.records.iter().map(|r| (r.name.as_str(), r)).collect();
    for (name, old_r) in &old_recs {
        let Some(new_r) = new_recs.get(name) else {
            breaking.push(AbiChange {
                kind: "record_removed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("exported {} `{name}` was removed", old_r.kind),
            });
            continue;
        };
        if old_r.kind != new_r.kind {
            breaking.push(AbiChange {
                kind: "record_kind_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("record kind changed from `{}` to `{}`", old_r.kind, new_r.kind),
            });
        }
        if old_r.opaque != new_r.opaque {
            breaking.push(AbiChange {
                kind: "record_opacity_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("record opacity changed from `{}` to `{}`", old_r.opaque, new_r.opaque),
            });
        }
        if old_r.packed != new_r.packed {
            breaking.push(AbiChange {
                kind: "record_packed_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!(
                    "packing changed from `{}` to `{}`",
                    format_packed(old_r.packed),
                    format_packed(new_r.packed)
                ),
            });
        }
        if !old_r.opaque && !new_r.opaque {
            if old_r.size != new_r.size {
                breaking.push(AbiChange {
                    kind: "record_size_changed".to_string(),
                    symbol: (*name).to_string(),
                    detail: format!("size changed from {} bytes to {} bytes", old_r.size, new_r.size),
                });
            }
            if old_r.align != new_r.align {
                breaking.push(AbiChange {
                    kind: "record_align_changed".to_string(),
                    symbol: (*name).to_string(),
                    detail: format!("alignment changed from {} bytes to {} bytes", old_r.align, new_r.align),
                });
            }
            diff_record_fields(name, &old_r.fields, &new_r.fields, &mut breaking);
        }
    }
    for (name, new_r) in &new_recs {
        if !old_recs.contains_key(name) {
            additions.push(AbiChange {
                kind: "record_added".to_string(),
                symbol: (*name).to_string(),
                detail: format!(
                    "new exported {} `{name}` (size {} bytes, align {} bytes)",
                    new_r.kind, new_r.size, new_r.align
                ),
            });
        }
    }

    // 3. Enums
    let old_enums: BTreeMap<&str, &AbiEnum> = old.enums.iter().map(|e| (e.name.as_str(), e)).collect();
    let new_enums: BTreeMap<&str, &AbiEnum> = new.enums.iter().map(|e| (e.name.as_str(), e)).collect();
    for (name, old_e) in &old_enums {
        let Some(new_e) = new_enums.get(name) else {
            breaking.push(AbiChange {
                kind: "enum_removed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("exported enum `{name}` was removed"),
            });
            continue;
        };
        if old_e.repr_width != new_e.repr_width || old_e.repr_signed != new_e.repr_signed {
            breaking.push(AbiChange {
                kind: "enum_repr_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!(
                    "enum repr changed from {}{} to {}{}",
                    if old_e.repr_signed { "i" } else { "u" },
                    old_e.repr_width,
                    if new_e.repr_signed { "i" } else { "u" },
                    new_e.repr_width
                ),
            });
        }
        let old_vars: BTreeMap<&str, i64> = old_e.variants.iter().map(|v| (v.name.as_str(), v.discriminant)).collect();
        let new_vars: BTreeMap<&str, i64> = new_e.variants.iter().map(|v| (v.name.as_str(), v.discriminant)).collect();
        for (vname, &odisc) in &old_vars {
            match new_vars.get(vname) {
                None => breaking.push(AbiChange {
                    kind: "enum_variant_removed".to_string(),
                    symbol: format!("{name}.{vname}"),
                    detail: format!("variant `{vname}` (discriminant {odisc}) was removed"),
                }),
                Some(&ndisc) if ndisc != odisc => breaking.push(AbiChange {
                    kind: "enum_discriminant_changed".to_string(),
                    symbol: format!("{name}.{vname}"),
                    detail: format!("variant `{vname}` discriminant changed from {odisc} to {ndisc}"),
                }),
                Some(_) => {}
            }
        }
        for (vname, &ndisc) in &new_vars {
            if !old_vars.contains_key(vname) {
                additions.push(AbiChange {
                    kind: "enum_variant_added".to_string(),
                    symbol: format!("{name}.{vname}"),
                    detail: format!("new variant `{vname}` with discriminant {ndisc}"),
                });
            }
        }
    }
    for name in new_enums.keys() {
        if !old_enums.contains_key(name) {
            additions.push(AbiChange {
                kind: "enum_added".to_string(),
                symbol: (*name).to_string(),
                detail: format!("new exported enum `{name}`"),
            });
        }
    }

    // 4. Constants
    let old_consts: BTreeMap<&str, &AbiConstant> = old.constants.iter().map(|c| (c.name.as_str(), c)).collect();
    let new_consts: BTreeMap<&str, &AbiConstant> = new.constants.iter().map(|c| (c.name.as_str(), c)).collect();
    for (name, old_c) in &old_consts {
        match new_consts.get(name) {
            None => breaking.push(AbiChange {
                kind: "constant_removed".to_string(),
                symbol: (*name).to_string(),
                detail: format!("exported constant `{name}` was removed"),
            }),
            Some(new_c) if new_c.ty != old_c.ty || new_c.value != old_c.value => breaking.push(AbiChange {
                kind: "constant_changed".to_string(),
                symbol: (*name).to_string(),
                detail: format!(
                    "constant `{name}` changed from `{} = {}` to `{} = {}`",
                    old_c.ty.describe(),
                    old_c.value,
                    new_c.ty.describe(),
                    new_c.value
                ),
            }),
            Some(_) => {}
        }
    }
    for name in new_consts.keys() {
        if !old_consts.contains_key(name) {
            additions.push(AbiChange {
                kind: "constant_added".to_string(),
                symbol: (*name).to_string(),
                detail: format!("new exported constant `{name}`"),
            });
        }
    }

    Ok(AbiDiff { target: old.target.clone(), compatible_additions: additions, breaking_changes: breaking })
}

fn format_packed(packed: Option<u64>) -> String {
    match packed {
        Some(n) => format!("packed({n})"),
        None => "natural".to_string(),
    }
}

fn diff_record_fields(record: &str, old_fields: &[AbiField], new_fields: &[AbiField], breaking: &mut Vec<AbiChange>) {
    let old_by_name: BTreeMap<&str, &AbiField> = old_fields.iter().map(|f| (f.name.as_str(), f)).collect();
    let new_by_name: BTreeMap<&str, &AbiField> = new_fields.iter().map(|f| (f.name.as_str(), f)).collect();
    for old_f in old_fields {
        let Some(new_f) = new_by_name.get(old_f.name.as_str()) else {
            breaking.push(AbiChange {
                kind: "field_removed".to_string(),
                symbol: format!("{record}.{}", old_f.name),
                detail: format!(
                    "field `{}` (was at offset {}, size {}) was removed",
                    old_f.name, old_f.offset, old_f.size
                ),
            });
            continue;
        };
        if old_f.ty != new_f.ty {
            breaking.push(AbiChange {
                kind: "field_type_changed".to_string(),
                symbol: format!("{record}.{}", old_f.name),
                detail: format!(
                    "field `{}` type changed from `{}` to `{}`",
                    old_f.name,
                    old_f.ty.describe(),
                    new_f.ty.describe()
                ),
            });
        }
        if old_f.offset != new_f.offset {
            breaking.push(AbiChange {
                kind: "field_offset_changed".to_string(),
                symbol: format!("{record}.{}", old_f.name),
                detail: format!("field `{}` byte offset changed from {} to {}", old_f.name, old_f.offset, new_f.offset),
            });
        }
        if old_f.size != new_f.size {
            breaking.push(AbiChange {
                kind: "field_size_changed".to_string(),
                symbol: format!("{record}.{}", old_f.name),
                detail: format!(
                    "field `{}` size changed from {} bytes to {} bytes",
                    old_f.name, old_f.size, new_f.size
                ),
            });
        }
        if old_f.align != new_f.align {
            breaking.push(AbiChange {
                kind: "field_align_changed".to_string(),
                symbol: format!("{record}.{}", old_f.name),
                detail: format!(
                    "field `{}` alignment changed from {} bytes to {} bytes",
                    old_f.name, old_f.align, new_f.align
                ),
            });
        }
    }
    for new_f in new_fields {
        if !old_by_name.contains_key(new_f.name.as_str()) {
            breaking.push(AbiChange {
                kind: "field_added".to_string(),
                symbol: format!("{record}.{}", new_f.name),
                detail: format!(
                    "concrete `: C` record field `{}` was added at offset {} (size {}, align {})",
                    new_f.name, new_f.offset, new_f.size, new_f.align
                ),
            });
        }
    }
}

/// Restores `carrot_tir::target` on drop so `--abi-report --target ...` never leaks target state.
struct TargetGuard(Option<Target>);
impl Drop for TargetGuard {
    fn drop(&mut self) {
        carrot_tir::target::set(self.0);
    }
}

pub(crate) fn run_report(
    target_path: &Path,
    out: &Path,
    target_triple: Option<&str>,
    diagnostics: &DiagnosticOptions,
) -> ExitCode {
    let target = match target_triple {
        Some(triple) => match Target::parse(triple) {
            Ok(t) => t,
            Err(message) => {
                eprintln!("error: {message}");
                return ExitCode::from(2);
            }
        },
        None => Target::host(),
    };
    let prev = carrot_tir::target::explicit();
    carrot_tir::target::set(Some(target));
    let _guard = TargetGuard(prev);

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
        eprintln!("error: could not check {} (fix the errors before generating an ABI report)", target_path.display());
        return ExitCode::from(1);
    }
    let Some(program) = front.program.as_ref() else {
        eprintln!("error: could not check {}", target_path.display());
        return ExitCode::from(1);
    };
    let mut diags = Diagnostics::default();
    let report = build_report(&front, program, target, &mut diags);
    if diags.has_errors() {
        eprint!("{}", diags.render_with(&front.sources, &render).text);
        let total = diags.iter().count();
        let plural = if total == 1 { "" } else { "s" };
        eprintln!("error: could not build an ABI report for {} ({total} error{plural})", target_path.display());
        return ExitCode::from(1);
    }
    let text = format!("{}\n", report.to_json().to_pretty());
    let code = match crate::bindgen::write_file(&out.display().to_string(), &text) {
        Ok(()) => ExitCode::SUCCESS,
        Err(code) => code,
    };
    crate::forget_on_exit(front);
    code
}

pub(crate) fn run_diff(old_path: &Path, new_path: &Path, out: Option<&Path>, format: DiffFormat) -> ExitCode {
    let read_report = |path: &Path| -> Result<AbiReport, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let json =
            Json::parse_strict(&text).map_err(|e| format!("invalid JSON in ABI report `{}`: {e}", path.display()))?;
        AbiReport::from_json(&json).map_err(|e| format!("invalid ABI report `{}`: {e}", path.display()))
    };
    let old = match read_report(old_path) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let new = match read_report(new_path) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let diff = match diff_reports(&old, &new) {
        Ok(diff) => diff,
        Err(msg) => {
            eprintln!("error: {msg}");
            return ExitCode::from(2);
        }
    };
    let rendered = match format {
        DiffFormat::Human => diff.render_human(),
        DiffFormat::Json => format!("{}\n", diff.to_json().to_pretty()),
    };
    if let Some(out_path) = out {
        if let Err(code) = crate::bindgen::write_file(&out_path.display().to_string(), &rendered) {
            return code;
        }
    } else {
        print!("{rendered}");
    }
    if diff.is_compatible() { ExitCode::SUCCESS } else { ExitCode::from(1) }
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

fn build_report(front: &FrontEnd, program: &Program, target: Target, diags: &mut Diagnostics) -> AbiReport {
    let mut collector = AbiCollector::new(program, target);
    let mut functions = Vec::new();
    let mut function_names: HashSet<String> = HashSet::new();
    let mut export_files: Vec<FileId> = Vec::new();

    for file in entry_files(front) {
        let ast = &front.parsed[file.0 as usize].1;
        let mut exports_here = false;
        for item in &ast.items {
            let ast::Item::ExternFn(export) = item else { continue };
            let decl = &export.decl;
            if decl.is_priv {
                continue;
            }
            exports_here = true;
            let name = decl.name.name.clone();
            let span = decl.name.span;
            if !is_c_identifier(&name) {
                diags.error(Code::EXPORT_HEADER, span, format!("`{name}` is not a valid C ABI symbol name"));
                continue;
            }
            if !function_names.insert(name.clone()) {
                diags.error(Code::EXPORT_HEADER, span, format!("`{name}` is exported twice under the same C name"));
                continue;
            }
            let Some(function) = program.functions.iter().find(|f| f.exported && f.name == name) else { continue };
            match collector.function(function, decl.is_vararg) {
                Ok(abi_fn) => functions.push(abi_fn),
                Err(why) => {
                    diags.error(Code::EXPORT_HEADER, span, format!("cannot record `{name}` in ABI report: {why}"));
                }
            }
        }
        if exports_here {
            export_files.push(file);
        }
    }

    let mut constants = Vec::new();
    let mut constant_names: HashSet<String> = HashSet::new();
    for file in &export_files {
        let ast = &front.parsed[file.0 as usize].1;
        for item in &ast.items {
            match item {
                ast::Item::Const(decl) if !decl.is_priv => {
                    let Some(constant) = program.consts.iter().find(|c| c.span == decl.name.span) else { continue };
                    let Some((abi_ty, value)) = constant_entry(&constant.value.kind, &constant.value.ty, target) else {
                        continue;
                    };
                    let name = decl.name.name.clone();
                    if is_c_identifier(&name) && !function_names.contains(&name) && constant_names.insert(name.clone())
                    {
                        constants.push(AbiConstant { name, ty: abi_ty, value });
                    }
                }
                ast::Item::Enum(decl) if !decl.is_priv => {
                    let name = decl.name.name.as_str();
                    if let Some((id, def)) = program.enums.iter().enumerate().find(|(_, e)| {
                        e.name.rsplit('.').next() == Some(name) && e.variants.iter().all(|v| v.fields.is_empty())
                    }) {
                        let _ = collector.record_enum(id, &def.name);
                    }
                }
                _ => {}
            }
        }
    }

    functions.sort_by(|a, b| a.name.cmp(&b.name));
    collector.records.sort_by(|a, b| a.name.cmp(&b.name));
    collector.enums.sort_by(|a, b| a.name.cmp(&b.name));
    constants.sort_by(|a, b| a.name.cmp(&b.name));

    AbiReport {
        schema_version: ABI_SCHEMA_VERSION,
        target: target.triple().to_string(),
        pointer_width: target.pointer_width(),
        endianness: "little".to_string(),
        functions,
        records: collector.records,
        enums: collector.enums,
        constants,
    }
}

fn constant_entry(kind: &ExprKind, ty: &Ty, target: Target) -> Option<(AbiType, String)> {
    match (kind, ty) {
        (ExprKind::Int(_), Ty::Int(IntTy::I128 | IntTy::U128)) => None,
        (ExprKind::Int(v), Ty::Int(int)) => Some((int_abi_type(*int, target), v.to_string())),
        (ExprKind::Float(v), Ty::Float(f)) => {
            let (width, carrot) = match f {
                FloatTy::F32 => (32, "f32"),
                FloatTy::F64 => (64, "f64"),
            };
            Some((AbiType::Float { width, carrot: carrot.to_string() }, format!("{v:?}")))
        }
        (ExprKind::Bool(v), Ty::Bool) => Some((AbiType::Bool { width: 8 }, v.to_string())),
        _ => None,
    }
}

fn int_abi_type(int: IntTy, target: Target) -> AbiType {
    let width = match int {
        IntTy::I8 | IntTy::U8 => 8,
        IntTy::I16 | IntTy::U16 => 16,
        IntTy::I32 | IntTy::U32 => 32,
        IntTy::I64 | IntTy::U64 => 64,
        IntTy::I128 | IntTy::U128 => 128,
        IntTy::Isize | IntTy::Usize => target.pointer_width(),
    };
    AbiType::Int { width, signed: int.signed(), carrot: int.name().to_string() }
}

struct AbiCollector<'a> {
    program: &'a Program,
    target: Target,
    records: Vec<AbiRecord>,
    enums: Vec<AbiEnum>,
    records_by_id: HashMap<usize, String>,
    records_by_name: HashMap<String, usize>,
    enums_by_id: HashMap<usize, String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pos {
    Param,
    Return,
    Pointee,
    Field,
}

impl<'a> AbiCollector<'a> {
    fn new(program: &'a Program, target: Target) -> Self {
        Self {
            program,
            target,
            records: Vec::new(),
            enums: Vec::new(),
            records_by_id: HashMap::new(),
            records_by_name: HashMap::new(),
            enums_by_id: HashMap::new(),
        }
    }

    fn pointer_bytes(&self) -> u64 {
        u64::from(self.target.pointer_width() / 8)
    }

    fn function(&mut self, function: &carrot_tir::Function, variadic: bool) -> Result<AbiFunction, String> {
        let mut params = Vec::new();
        for id in &function.params {
            let local = &function.locals[id.0];
            let (ty, _) =
                self.convert(&local.ty, Pos::Param).map_err(|why| format!("parameter `{}`: {why}", local.name))?;
            params.push(AbiParam { name: local.name.clone(), ty });
        }
        let return_type = match &function.ret {
            Ty::Unit => AbiType::Void,
            other => self.convert(other, Pos::Return).map_err(|why| format!("return type: {why}"))?.0,
        };
        Ok(AbiFunction {
            name: function.name.clone(),
            calling_convention: "C".to_string(),
            variadic,
            params,
            return_type,
        })
    }

    /// Converts a Carrot `Ty` into `(AbiType, (size_bytes, align_bytes))` for `self.target`.
    fn convert(&mut self, ty: &Ty, pos: Pos) -> Result<(AbiType, (u64, u64)), String> {
        let ptr_bytes = self.pointer_bytes();
        let ptr_bits = self.target.pointer_width();
        match ty {
            Ty::Int(IntTy::I128 | IntTy::U128) => Err(format!("`{ty}` has no portable C ABI spelling")),
            Ty::Int(int) => {
                let abi = int_abi_type(*int, self.target);
                let bytes = match int {
                    IntTy::I8 | IntTy::U8 => 1,
                    IntTy::I16 | IntTy::U16 => 2,
                    IntTy::I32 | IntTy::U32 => 4,
                    IntTy::I64 | IntTy::U64 => 8,
                    IntTy::Isize | IntTy::Usize => ptr_bytes,
                    IntTy::I128 | IntTy::U128 => unreachable!(),
                };
                Ok((abi, (bytes, bytes)))
            }
            Ty::Float(FloatTy::F32) => Ok((AbiType::Float { width: 32, carrot: "f32".to_string() }, (4, 4))),
            Ty::Float(FloatTy::F64) => Ok((AbiType::Float { width: 64, carrot: "f64".to_string() }, (8, 8))),
            Ty::Bool if pos == Pos::Field => Ok((AbiType::Bool { width: 8 }, (1, 1))),
            Ty::CPtr(inner) => match inner.as_ref() {
                Ty::Fn { sig, .. } => {
                    let params = sig
                        .params
                        .iter()
                        .map(|p| self.convert(p, Pos::Param).map(|(t, _)| t))
                        .collect::<Result<Vec<_>, _>>()?;
                    let ret = if *sig.ret == Ty::Unit { AbiType::Void } else { self.convert(&sig.ret, Pos::Return)?.0 };
                    Ok((
                        AbiType::FnPtr {
                            calling_convention: "C".to_string(),
                            variadic: sig.variadic,
                            params,
                            return_type: Box::new(ret),
                        },
                        (ptr_bytes, ptr_bytes),
                    ))
                }
                Ty::Unit => {
                    Ok((AbiType::Pointer { width: ptr_bits, pointee: Box::new(AbiType::Void) }, (ptr_bytes, ptr_bytes)))
                }
                Ty::Struct(adt) => {
                    let (name, _) = self.declare_record(adt.id, &adt.name, false)?;
                    let pointee = if self.program.structs[adt.id].is_union {
                        AbiType::Union { name }
                    } else {
                        AbiType::Struct { name }
                    };
                    Ok((AbiType::Pointer { width: ptr_bits, pointee: Box::new(pointee) }, (ptr_bytes, ptr_bytes)))
                }
                other => {
                    let (pointee, _) = self.convert(other, Pos::Pointee)?;
                    Ok((AbiType::Pointer { width: ptr_bits, pointee: Box::new(pointee) }, (ptr_bytes, ptr_bytes)))
                }
            },
            Ty::Struct(adt) => {
                let (name, layout) = self.declare_record(adt.id, &adt.name, true)?;
                let abi = if self.program.structs[adt.id].is_union {
                    AbiType::Union { name }
                } else {
                    AbiType::Struct { name }
                };
                Ok((abi, layout))
            }
            Ty::Enum(adt) => {
                let name = self.record_enum(adt.id, &adt.name)?;
                Ok((AbiType::Enum { name }, (4, 4)))
            }
            Ty::Array(elem, len) if pos == Pos::Field => {
                let (elem_ty, (elem_size, elem_align)) = self.convert(elem, Pos::Field)?;
                Ok((AbiType::Array { element: Box::new(elem_ty), len: *len }, (elem_size * len, elem_align)))
            }
            other => Err(format!("`{other}` has no C ABI representation")),
        }
    }

    fn declare_record(&mut self, id: usize, display: &str, by_value: bool) -> Result<(String, (u64, u64)), String> {
        if let Some(name) = self.records_by_id.get(&id).cloned() {
            let layout = self.records.iter().find(|r| r.name == name).map_or((0, 1), |r| (r.size, r.align));
            return Ok((name, layout));
        }
        if display.contains('<') {
            return Err(format!("generic struct `{display}` has no C ABI layout"));
        }
        let name = display.rsplit('.').next().unwrap_or(display).to_string();
        if !is_c_identifier(&name) {
            return Err(format!("struct `{display}` is not a valid C identifier"));
        }
        if let Some(&owner) = self.records_by_name.get(&name)
            && owner != id
        {
            return Err(format!("two exported records share the C name `{name}`"));
        }
        self.records_by_id.insert(id, name.clone());
        self.records_by_name.insert(name.clone(), id);

        let def = &self.program.structs[id];
        let kind = if def.is_union { "union" } else { "struct" }.to_string();
        if !def.repr_c {
            if by_value {
                return Err(format!("struct `{name}` is passed by value but is not `: C`"));
            }
            self.records.push(AbiRecord {
                name: name.clone(),
                kind,
                opaque: true,
                packed: None,
                size: 0,
                align: 1,
                fields: Vec::new(),
            });
            return Ok((name, (0, 1)));
        }

        let pack_cap = def.packed.unwrap_or(u64::MAX);
        let mut fields = Vec::new();
        let mut cursor = 0u64;
        let mut max_align = 1u64;
        let mut max_size = 0u64;

        for field in &def.fields {
            if !is_c_identifier(&field.name) {
                return Err(format!("field `{}` of `{name}` is not a valid C identifier", field.name));
            }
            let (abi_ty, (f_size, natural_align)) = self
                .convert(&field.ty, Pos::Field)
                .map_err(|why| format!("field `{}` of `{name}`: {why}", field.name))?;
            let f_align = natural_align.max(1).min(pack_cap);
            max_align = max_align.max(f_align);
            let offset = if def.is_union {
                max_size = max_size.max(f_size);
                0
            } else {
                let off = cursor.next_multiple_of(f_align);
                cursor = off + f_size;
                off
            };
            fields.push(AbiField { name: field.name.clone(), ty: abi_ty, offset, size: f_size, align: f_align });
        }

        let total_size =
            if def.is_union { max_size.next_multiple_of(max_align) } else { cursor.next_multiple_of(max_align) };
        self.records.push(AbiRecord {
            name: name.clone(),
            kind,
            opaque: false,
            packed: def.packed,
            size: total_size,
            align: max_align,
            fields,
        });
        Ok((name, (total_size, max_align)))
    }

    fn record_enum(&mut self, id: usize, display: &str) -> Result<String, String> {
        if let Some(name) = self.enums_by_id.get(&id) {
            return Ok(name.clone());
        }
        let def = &self.program.enums[id];
        if !def.variants.iter().all(|v| v.fields.is_empty()) {
            return Err(format!("enum `{display}` carries payloads and has no C enum representation"));
        }
        let name = display.rsplit('.').next().unwrap_or(display).to_string();
        self.enums_by_id.insert(id, name.clone());
        let variants = def
            .variants
            .iter()
            .enumerate()
            .map(|(idx, v)| AbiEnumVariant { name: v.name.clone(), discriminant: idx as i64 })
            .collect();
        self.enums.push(AbiEnum { name: name.clone(), repr_width: 32, repr_signed: true, variants });
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report(target: &str) -> AbiReport {
        AbiReport {
            schema_version: ABI_SCHEMA_VERSION,
            target: target.to_string(),
            pointer_width: if target.starts_with("wasm32") { 32 } else { 64 },
            endianness: "little".to_string(),
            functions: vec![AbiFunction {
                name: "compute".to_string(),
                calling_convention: "C".to_string(),
                variadic: false,
                params: vec![AbiParam {
                    name: "x".to_string(),
                    ty: AbiType::Int { width: 32, signed: true, carrot: "i32".to_string() },
                }],
                return_type: AbiType::Int { width: 64, signed: true, carrot: "i64".to_string() },
            }],
            records: vec![AbiRecord {
                name: "Packet".to_string(),
                kind: "struct".to_string(),
                opaque: false,
                packed: None,
                size: 16,
                align: 8,
                fields: vec![
                    AbiField {
                        name: "tag".to_string(),
                        ty: AbiType::Int { width: 8, signed: false, carrot: "u8".to_string() },
                        offset: 0,
                        size: 1,
                        align: 1,
                    },
                    AbiField {
                        name: "value".to_string(),
                        ty: AbiType::Int { width: 64, signed: false, carrot: "u64".to_string() },
                        offset: 8,
                        size: 8,
                        align: 8,
                    },
                ],
            }],
            enums: vec![AbiEnum {
                name: "Status".to_string(),
                repr_width: 32,
                repr_signed: true,
                variants: vec![
                    AbiEnumVariant { name: "Ok".to_string(), discriminant: 0 },
                    AbiEnumVariant { name: "Busy".to_string(), discriminant: 1 },
                ],
            }],
            constants: Vec::new(),
        }
    }

    #[test]
    fn json_round_trip_is_exact_and_deterministic() {
        let report = sample_report("x86_64-unknown-linux-gnu");
        let text = report.to_json().to_pretty();
        let parsed = AbiReport::from_json(&Json::parse_strict(&text).unwrap()).unwrap();
        assert_eq!(parsed, report);
        assert_eq!(parsed.to_json().to_pretty(), text);
    }

    #[test]
    fn identical_reports_have_no_changes() {
        let old = sample_report("x86_64-unknown-linux-gnu");
        let diff = diff_reports(&old, &old).unwrap();
        assert!(diff.is_compatible());
        assert!(diff.compatible_additions.is_empty());
        assert!(diff.breaking_changes.is_empty());
    }

    #[test]
    fn cross_target_comparison_is_hard_error() {
        let win = sample_report("x86_64-pc-windows-msvc");
        let linux = sample_report("x86_64-unknown-linux-gnu");
        let err = diff_reports(&win, &linux).unwrap_err();
        assert!(err.contains("different targets"), "{err}");
        assert!(err.contains("x86_64-pc-windows-msvc"), "{err}");
        assert!(err.contains("x86_64-unknown-linux-gnu"), "{err}");
    }

    #[test]
    fn additive_exports_and_variants_are_compatible_additions() {
        let old = sample_report("x86_64-unknown-linux-gnu");
        let mut new = old.clone();
        new.functions.push(AbiFunction {
            name: "extra".to_string(),
            calling_convention: "C".to_string(),
            variadic: false,
            params: Vec::new(),
            return_type: AbiType::Void,
        });
        new.enums[0].variants.push(AbiEnumVariant { name: "Done".to_string(), discriminant: 2 });
        let diff = diff_reports(&old, &new).unwrap();
        assert!(diff.is_compatible());
        assert_eq!(diff.compatible_additions.len(), 2);
        assert!(diff.compatible_additions.iter().any(|c| c.kind == "symbol_added" && c.symbol == "extra"));
        assert!(diff.compatible_additions.iter().any(|c| c.kind == "enum_variant_added" && c.symbol == "Status.Done"));
    }

    #[test]
    fn packing_layout_width_and_removal_changes_are_breaking() {
        let old = sample_report("x86_64-unknown-linux-gnu");
        let mut new = old.clone();
        // Change packing -> changes size, align, field offset, field align
        new.records[0].packed = Some(1);
        new.records[0].size = 9;
        new.records[0].align = 1;
        new.records[0].fields[1].offset = 1;
        new.records[0].fields[1].align = 1;
        // Change integer width on parameter
        new.functions[0].params[0].ty = AbiType::Int { width: 64, signed: true, carrot: "i64".to_string() };
        let diff = diff_reports(&old, &new).unwrap();
        assert!(!diff.is_compatible());
        let kinds: Vec<&str> = diff.breaking_changes.iter().map(|c| c.kind.as_str()).collect();
        assert!(kinds.contains(&"record_packed_changed"), "{kinds:?}");
        assert!(kinds.contains(&"record_size_changed"), "{kinds:?}");
        assert!(kinds.contains(&"record_align_changed"), "{kinds:?}");
        assert!(kinds.contains(&"field_offset_changed"), "{kinds:?}");
        assert!(kinds.contains(&"param_type_changed"), "{kinds:?}");
    }
}
