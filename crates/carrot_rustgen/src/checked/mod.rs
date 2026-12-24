//! Safe, typed façade generated alongside low-level declarations. Rust and Carrot
//! construct their own native values: the generated code never reinterprets a
//! Rust Vec, String, tuple, or Result as its Carrot counterpart.
use super::*;
use crate::render::rust_docs;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
mod input;
mod record;
mod shape;
use shape::{Decode, Shape};

#[derive(Default)]
pub(crate) struct Checked {
    pub cloneable: BTreeSet<String>,
    /// Only destinations registered while emitting an actual Box destructor may release a safe owner.
    pub drops: BTreeMap<u32, String>,
    pub prefix: String,
    pub declarations: Vec<String>,
    records: BTreeMap<u32, record::Record>,
    pub rust: Vec<String>,
    pub functions: Vec<String>,
    pub blocks: BTreeMap<String, Vec<String>>,
    pub emitted: BTreeSet<(String, String)>,
}
/// Feed checked type names and variant factories back into the same source maps as raw functions.
/// Specializations have synthetic rustdoc IDs, so inherit their registered type origin, not a guessed file.
pub(super) fn document_types(api: &mut Api, krate: &Krate) {
    let source = api.origins.iter().map(|(n, loc)| (n.as_str(), loc)).collect::<HashMap<_, _>>();
    let mut aliases = Vec::new();
    for def in &api.types {
        let n = &def.name;
        let mut alias = |name| {
            if let Some(&loc) = source.get(n.as_str()) {
                aliases.push((name, loc.clone()));
            }
        };
        match &def.class {
            Class::Handle if api.checked.drops.contains_key(&def.id) => {
                alias(format!("{n}Owned"));
                alias(format!("{n}Ref"));
            }
            Class::Value { fields, .. } => {
                for f in fields {
                    if let Some(loc) = &f.location {
                        let name = carrot_name(&f.rust_name);
                        aliases.push((format!("{n}.{name}"), loc.clone()));
                        if let Some(record) = api.checked.records.get(&def.id) {
                            aliases.push((format!("{}.{name}", record.name), loc.clone()));
                        }
                    }
                }
            }
            Class::Enum { variants, .. } => {
                alias(format!("{n}Value"));
                let Some(Item { kind: Kind::Enum { variants: ids, .. }, .. }) = krate.item(def.id) else { continue };
                for (id, (name, _)) in ids.iter().zip(variants) {
                    let Some(item) = krate.item(*id).filter(|i| i.name.as_ref() == Some(name)) else { continue };
                    let key = format!("{n}Value.{}", carrot_name(name));
                    if let Some(text) = &item.docs {
                        api.variant_docs.insert(key.clone(), text.clone());
                    }
                    if let Some(loc) = item.location() {
                        aliases.push((key, loc));
                    }
                }
            }
            _ => {}
        }
    }
    api.origins.extend(aliases);
}

impl Checked {
    pub(crate) fn carrot(&self, api: &Api) -> String {
        if self.rust.is_empty() && api.types.is_empty() {
            return String::new();
        }
        let p = self.prefix.clone();
        let mut s = String::from(
            "\n// Checked Rust bindings: the owning and borrowed types deliberately have different names.\n",
        );
        if !self.rust.is_empty() {
            s.push_str(&include_str!("runtime.ct.txt").replace("__PREFIX__", &p));
        }
        for d in &api.types {
            match &d.class {
                Class::Handle => {
                    let n = &d.name;
                    let Some(free) = self.drops.get(&d.id) else { continue };
                    rust_docs(&mut s, "", d.docs.as_deref());
                    writeln!(s,"struct {n}Owned {{\n    priv ptr: CPtr<{n}>,\n}}\n{n}Owned : Drop {{\n    fn drop(&mut self) {{ unsafe {{ {free}(self.ptr) }} }}\n}}").unwrap();
                    rust_docs(&mut s, "", d.docs.as_deref());
                    writeln!(s, "struct {n}Ref {{\n    priv ptr: CPtr<{n}>,\n}}").unwrap();
                }
                Class::Enum { variants, .. } => {
                    let n = &d.name;
                    rust_docs(&mut s, "", d.docs.as_deref());
                    writeln!(s, "struct {n}Value : Copy, Clone, Eq {{\n    priv bits: u64,\n}}\n{n}Value {{").unwrap();
                    for (name, value) in variants {
                        rust_docs(
                            &mut s,
                            "    ",
                            api.variant_docs.get(&format!("{n}Value.{}", carrot_name(name))).map(String::as_str),
                        );
                        // Use the canonical unsigned representation even for a signed discriminant.
                        writeln!(
                            s,
                            "    fn {}(): {n}Value {{ {n}Value {{ bits: {} }} }}",
                            carrot_name(name),
                            *value as u64
                        )
                        .unwrap();
                    }
                    s.push_str("}\n");
                }
                _ => {}
            }
        }
        for d in &api.types {
            if let Class::Value { fields, .. } = &d.class
                && let Some(record) = self.records.get(&d.id)
            {
                rust_docs(&mut s, "", d.docs.as_deref());
                s.push_str(&record.decl(fields));
            }
        }
        // A data-only crate has real typed declarations but no value bridge to link.
        if self.rust.is_empty() {
            return s;
        }
        s.push_str("c {\n");
        for d in &api.types {
            if matches!(d.class, Class::Handle) {
                writeln!(s, "    priv fn {p}_rv_own_{}(ptr: CPtr<{}>): CPtr<CarrotRustValue>", snake(&d.name), d.name)
                    .unwrap();
                if self.cloneable.contains(&d.name) {
                    writeln!(
                        s,
                        "    priv fn {p}_rv_clone_{}(ptr: CPtr<{}>): CPtr<CarrotRustValue>",
                        snake(&d.name),
                        d.name
                    )
                    .unwrap();
                }
            }
        }
        for decl in &self.declarations {
            writeln!(s, "    {decl}").unwrap();
        }
        s.push_str("}\n");
        for f in &self.functions {
            writeln!(s, "{f}").unwrap();
        }
        for (ty, methods) in &self.blocks {
            if ty.strip_suffix("Ref").is_some_and(|n| {
                api.types.iter().any(|d| d.name == n && matches!(d.class, Class::Handle))
                    && !api.static_handles.contains_key(n)
            }) {
                continue;
            }
            writeln!(s, "{ty} {{").unwrap();
            for m in methods {
                writeln!(s, "{m}").unwrap();
            }
            s.push_str("}\n");
        }
        s
    }
    pub(crate) fn shim(&self, api: &Api) -> String {
        let p = &self.prefix;
        if self.rust.is_empty() {
            return String::new();
        }
        let mut s = include_str!("runtime.rs.txt").replace("__PREFIX__", p);
        s.push('\n');
        for d in &api.types {
            if matches!(d.class, Class::Handle) {
                writeln!(s,"#[unsafe(no_mangle)]\nunsafe extern \"C\" fn {p}_rv_own_{}(ptr:*mut {}) -> *mut CarrotRustValue {{assert!(!ptr.is_null()); CarrotRustValue::Owned(unsafe {{ Box::from_raw(ptr) }}).boxed() }}",snake(&d.name),d.rust_path).unwrap();
                if self.cloneable.contains(&d.name) {
                    writeln!(s,"#[unsafe(no_mangle)]\nunsafe extern \"C\" fn {p}_rv_clone_{}(ptr:*const {}) -> *mut CarrotRustValue {{assert!(!ptr.is_null()); CarrotRustValue::Owned(Box::new(unsafe {{ (&*ptr).clone() }})).boxed() }}",snake(&d.name),d.rust_path).unwrap();
                }
            }
        }
        s.push_str(&self.rust.join("\n"));
        s
    }
}

struct Arg {
    decl: String,
    abi: Vec<(String, String, String)>, // name, Rust, Carrot
    ct_prelude: String,
    rs_prelude: String,
    rs_writeback: String,
    ct_writeback: String,
    ct_call: Vec<String>,
    rs_call: String,
}
fn arg(n: &str, ct: &str, r: &str, abi: &str, from: String, to: String) -> Arg {
    Arg {
        decl: format!("{n}: {ct}"),
        abi: vec![(n.to_string(), r.to_string(), abi.to_string())],
        ct_prelude: String::new(),
        rs_prelude: String::new(),
        rs_writeback: String::new(),
        ct_writeback: String::new(),
        ct_call: vec![from],
        rs_call: to,
    }
}
impl Builder<'_> {
    /// A similarly named item from a foreign dependency may have completely different ownership.
    pub(super) fn standard_shape(&self, ty: &Ty) -> Option<&str> {
        let Ty::Path { id, path, .. } = ty else { return None };
        if let Some(id) = id {
            return self.krate.standard_types.get(id).map(String::as_str);
        }
        match path.as_str() {
            "String" | "::std::string::String" => Some("String"),
            "::core::ops::Range" => Some("Range"),
            "::core::ops::RangeInclusive" => Some("RangeInclusive"),
            _ => None,
        }
    }
    /// The normal helper names are stable, but an upstream free function may itself be
    /// called rv_bits or typed_init. Keep those two real exports distinct before writing
    /// either language, including explicit extern symbol names and concrete specializations.
    pub(super) fn checked_namespace(
        &self,
        api: &mut Api,
        found: &[Found],
        instances: &[Instantiation],
        asynchronous: &[AsyncBinding],
    ) {
        let p = snake(&api.crate_name);
        let mut names = Vec::new();
        for f in found {
            let path = f.path.iter().chain(std::iter::once(&f.name)).cloned().collect::<Vec<_>>().join("_");
            names.push(path.clone());
            names.push(format!("{p}_{path}"));
            if let Some(it) = self.krate.item(f.id)
                && let Some(n) = &it.attrs.export_name
            {
                names.push(n.clone());
            }
        }
        for a in instances.iter().map(|x| &x.alias).chain(asynchronous.iter().map(|x| &x.alias)) {
            names.push(a.clone());
            names.push(format!("{p}_{a}"));
        }
        let collides = |n: &str| {
            names.iter().any(|name| name.starts_with(&format!("{n}_rv_")) || name.starts_with(&format!("{n}_typed_")))
        };
        let ambiguous_type = api.types.iter().any(|d| {
            let name = snake(&d.name);
            ["rv", "typed"].iter().any(|s| name == *s || name.starts_with(&format!("{s}_")))
        });
        api.checked.prefix = if !ambiguous_type && !collides(&p) {
            p
        } else {
            // Different first byte from the ordinary <crate>_ namespace: a method added
            // after this pass can never occupy a private helper in this namespace.
            let initial = if p.starts_with('z') { "q" } else { "z" };
            (0u32..).map(|i| format!("{initial}_rust_{p}_{i}")).find(|n| !collides(n)).unwrap()
        };
    }
    pub(super) fn checked_traits(&self, api: &mut Api) {
        for d in &api.types {
            if !matches!(d.class, Class::Handle) {
                continue;
            }
            if let Some(Kind::Struct { impls, .. } | Kind::Enum { impls, .. }) = self.krate.item(d.id).map(|i| &i.kind)
                && impls.iter().any(|id| matches!(self.krate.item(*id).map(|i| &i.kind), Some(Kind::Impl(b))
                    if b.positive_concrete && !b.generic && b.for_id == Some(d.id) && b.trait_id.and_then(|id| self.krate.external_traits.get(&id)).is_some_and(|p| p == "core::clone::Clone")))
            { api.checked.cloneable.insert(d.name.clone()); }
        }
    }
    fn checked_arg(&self, ty: &Ty, api: &Api, ids: &HashMap<u32, usize>, name: &str) -> Option<Arg> {
        let n = name;
        let def = |id: Option<u32>| ids.get(&id?).map(|i| &api.types[*i]);
        if let Ty::Path { args, .. } = ty
            && self.standard_shape(ty) == Some("Option")
            && args.len() == 1
        {
            let inner = &args[0];
            // All payloads of this bridge fit a null/length pair or primitive and a separate
            // presence flag. None never invents or dereferences a Rust pointer.
            let tmp = format!("carrot_{n}_some");
            let mut a = self.checked_arg(inner, api, ids, &tmp)?;
            if !a.ct_prelude.is_empty() || !a.rs_prelude.is_empty() {
                return None;
            }
            let innerty = a.decl.strip_prefix(&format!("{tmp}: "))?.to_string();
            let none_value = |t: &str| if t.starts_with("CPtr<") { format!("{t}.null()") } else { "0".into() };
            a.ct_call = a
                .ct_call
                .iter()
                .zip(&a.abi)
                .map(|(expr, (_, _, t))| {
                    format!("match {n} {{ Option.Some({tmp}) => {expr}, Option.None => {} }}", none_value(t))
                })
                .collect();
            a.ct_call.insert(0, format!("if {n}.is_some() {{ 1 }} else {{ 0 }}"));
            a.abi.insert(0, (format!("{n}_present"), "u8".into(), "u8".into()));
            a.rs_call = format!("if {n}_present != 0 {{ Some({}) }} else {{ None }}", a.rs_call);
            a.decl = format!("{n}: Option<{innerty}>");
            return Some(a);
        }
        if let Some((scalar, inclusive)) = self.range_input(ty) {
            let ty = if inclusive { "RangeInclusive" } else { "Range" };
            let mut a = arg(
                n,
                &format!("{ty}<{scalar}>"),
                scalar,
                scalar,
                format!("{n}.start"),
                format!("{n}..{}{n}_end", if inclusive { "=" } else { "" }),
            );
            a.abi.push((format!("{n}_end"), scalar.into(), scalar.into()));
            a.ct_call.push(format!("{n}.end"));
            return Some(a);
        }
        match ty {
            Ty::Prim(p) if p == "bool" => {
                Some(arg(n, "bool", "u8", "u8", format!("if {n} {{ 1 }} else {{ 0 }}"), format!("{n} != 0")))
            }
            Ty::Prim(p) if p == "char" => Some(arg(
                n,
                "char",
                "u32",
                "u32",
                format!("{n} as u32"),
                format!("::core::char::from_u32({n}).expect(\"invalid Unicode scalar\")"),
            )),
            Ty::Prim(p) if self.prim_layout(p).is_some() => Some(arg(n, p, p, p, n.into(), n.into())),
            Ty::Path { .. } if self.standard_shape(ty) == Some("String") => Some(text_arg(n, true)),
            Ty::Ref { mutable: false, inner } if matches!(&**inner,Ty::Prim(p) if p=="str") => Some(text_arg(n, false)),
            Ty::Ref { mutable, inner } if matches!(&**inner, Ty::Array(..)) => {
                let Ty::Array(element, length) = &**inner else { unreachable!() };
                let len = length.parse::<usize>().ok()?;
                let ct = slice_element(element)?;
                let rust = rust_pod(element)?;
                let borrow = if *mutable { "mut " } else { "" };
                let ptr = if len == 0 {
                    "CPtr<CVoid>.null()".into()
                } else {
                    format!("&{borrow}{n}[0] as CPtr<{ct}> as CPtr<CVoid>")
                };
                let rs = if len == 0 {
                    format!("&{borrow}[]")
                } else {
                    format!("unsafe {{ &{borrow}*{n}.cast::<[{rust}; {len}]>() }}")
                };
                // Fixed arrays have their length in the Rust and Carrot types. Only
                // primitive POD arrays share a layout; no enum/reference reconstruction.
                Some(arg(
                    n,
                    &format!("&{borrow}[{ct}; {len}]"),
                    if *mutable { "*mut ()" } else { "*const ()" },
                    "CPtr<CVoid>",
                    ptr,
                    rs,
                ))
            }
            Ty::Ref { mutable, inner } if matches!(&**inner, Ty::Slice(_)) => {
                let Ty::Slice(el) = &**inner else { unreachable!() };
                if slice_element(el).is_none() {
                    if *mutable {
                        return None;
                    }
                    return self.borrowed_sequence_arg(n, el, api, ids);
                }
                let et = slice_element(el)?;
                let r = rust_pod(el)?;
                let rty = if *mutable { format!("&mut List<{et}>") } else { format!("[{et}]") };
                let ptr = format!(
                    "if {n}.len() == 0 {{ CPtr<CVoid>.null() }} else {{ &{}{}[0] as CPtr<{et}> as CPtr<CVoid> }}",
                    if *mutable { "mut " } else { "" },
                    n
                );
                let mut a = arg(
                    n,
                    &rty,
                    if *mutable { "*mut ()" } else { "*const ()" },
                    "CPtr<CVoid>",
                    ptr,
                    format!(
                        "if {n}_len == 0 {{ &{}[] }} else {{ unsafe {{ ::core::slice::from_raw_parts{}({n}.cast::<{r}>(), {n}_len) }} }}",
                        if *mutable { "mut " } else { "" },
                        if *mutable { "_mut" } else { "" }
                    ),
                );
                a.abi.push((format!("{n}_len"), "usize".into(), "usize".into()));
                a.ct_call.push(format!("{n}.len()"));
                Some(a)
            }
            Ty::Ref { mutable, inner } => {
                let Ty::Path { id, .. } = &**inner else { return None };
                let d = def(*id)?;
                if let Some(r) = api.checked.records.get(&d.id) {
                    return Some(r.borrowed_arg(n, &api.checked.prefix, *mutable));
                }
                if let Class::Enum { variants, .. } = &d.class {
                    // Rust enum layout is never the wire layout. Borrow a validated, call-scoped Rust
                    // value, then write the new tag back through the exclusive Carrot borrow.
                    let nt = &d.name;
                    let rt = &d.rust_path;
                    let arms = variants
                        .iter()
                        .map(|(v, k)| format!("{} => {rt}::{v},", *k as u64))
                        .collect::<Vec<_>>()
                        .join(" ");
                    let local = format!("carrot_{n}_tag");
                    let mut a = arg(
                        n,
                        &format!("&{}{nt}Value", if *mutable { "mut " } else { "" }),
                        if *mutable { "*mut u64" } else { "u64" },
                        if *mutable { "CPtr<u64>" } else { "u64" },
                        if *mutable { format!("&mut {n}.bits as CPtr<u64>") } else { format!("{n}.bits") },
                        format!("&{}{local}", if *mutable { "mut " } else { "" }),
                    );
                    let tag = if *mutable {
                        format!("unsafe {{ *{n}.as_ref().expect(\"null checked enum pointer\") }}")
                    } else {
                        n.to_owned()
                    };
                    a.rs_prelude = format!(
                        "let {}{local} = match {tag} {{ {arms} _ => unreachable!(\"invalid checked enum\") }};\n",
                        if *mutable { "mut " } else { "" }
                    );
                    if *mutable {
                        let enc = variants
                            .iter()
                            .map(|(v, k)| format!("{rt}::{v} => {}u64,", *k as u64))
                            .collect::<Vec<_>>()
                            .join(" ");
                        a.rs_writeback = format!(
                            "unsafe {{ *{n} = match {local} {{ {enc} #[allow(unreachable_patterns)] _ => panic!(\"unrecognized enum variant\") }}; }}\n"
                        );
                    }
                    return Some(a);
                }
                if !matches!(d.class, Class::Handle) {
                    return None;
                }
                let nt = &d.name;
                let rt = &d.rust_path;
                Some(arg(
                    n,
                    &format!("&{}{nt}Owned", if *mutable { "mut " } else { "" }),
                    &format!("*{} {rt}", if *mutable { "mut" } else { "const" }),
                    &format!("CPtr<{nt}>"),
                    format!("{n}.ptr"),
                    format!("unsafe {{ &{}*{n} }}", if *mutable { "mut " } else { "" }),
                ))
            }
            Ty::Path { id, .. } => {
                let d = def(*id)?;
                let nt = &d.name;
                let rt = &d.rust_path;
                match &d.class {
                    Class::Handle => {
                        let mut a = arg(
                            n,
                            &format!("{nt}Owned"),
                            &format!("*mut {rt}"),
                            &format!("CPtr<{nt}>"),
                            format!("carrot_{n}_ptr"),
                            format!("*unsafe {{ Box::from_raw({n}) }}"),
                        );
                        a.ct_prelude = format!(
                            "let mut carrot_{n}_owner = {n}\nlet carrot_{n}_ptr = carrot_{n}_owner.ptr\ncarrot_{n}_owner.ptr = CPtr<{nt}>.null()\n"
                        );
                        Some(a)
                    }
                    Class::Enum { variants, .. } => {
                        let arms = variants
                            .iter()
                            .map(|(v, k)| format!("{} => {rt}::{v},", *k as u64))
                            .collect::<Vec<_>>()
                            .join(" ");
                        Some(arg(
                            n,
                            &format!("{nt}Value"),
                            "u64",
                            "u64",
                            format!("{n}.bits"),
                            format!("match {n} {{ {arms} _ => unreachable!(\"invalid checked enum\") }}"),
                        ))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn checked_function(
        &mut self,
        api: &mut Api,
        item: &Item,
        func: &Func,
        symbol: &str,
        self_ty: Option<&Ty>,
        path: &str,
        ids: &HashMap<u32, usize>,
        static_result: bool,
    ) -> bool {
        if func.is_unsafe || func.variadic || func.is_async || func.generic {
            return false;
        }
        let crate_prefix = snake(&api.crate_name);
        let prefix = api.checked.prefix.clone();
        let Some(short) = symbol.strip_prefix(&format!("{crate_prefix}_")) else { return false };
        let owner = self_ty.and_then(|t| match self.recognized_handle(t) {
            Ty::Path { id: Some(i), .. } => ids.get(&i).copied(),
            _ => None,
        });
        let mut args = Vec::new();
        for (i, (name, t)) in func.inputs.iter().enumerate() {
            let name = if name == "self" { "this".into() } else { format!("arg_{i}_{}", param_name(name, i, &[])) };
            let t = self.recognized_handle(&substitute_self(t, self_ty));
            let Some(a) = self.checked_arg(&t, api, ids, &name).or_else(|| self.composite_arg(&t, api, ids, &name))
            else {
                return false;
            };
            args.push((a, name));
        }
        let t = func
            .output
            .as_ref()
            .map(|x| self.recognized_handle(&substitute_self(x, self_ty)))
            .unwrap_or(Ty::Tuple(Vec::new()));
        let Some(shape) = self.output_shape(&t, api, ids, static_result, 0) else { return false };
        if shape.expansion_cost() > 4096 {
            self.notes.push(format!("checked `{symbol}` exceeds the fixed-array expansion budget"));
            return false;
        }
        let receiver = func.inputs.first().is_some_and(|(n, _)| n == "self");
        let (block, mut mname, mut static_copy) = if let Some(i) = owner {
            let d = &api.types[i];
            let Some(m) = short.strip_prefix(&format!("{}_", snake(&d.name))) else { return false };
            let b = match d.class {
                Class::Enum { .. } => format!("{}Value", d.name),
                Class::Value { .. } if api.checked.records.contains_key(&d.id) => {
                    api.checked.records[&d.id].name.clone()
                }
                Class::Handle if receiver => format!("{}Owned", d.name),
                Class::Handle => d.name.clone(),
                _ => return false,
            };
            (
                b,
                m.to_string(),
                matches!(d.class, Class::Handle)
                    && receiver
                    && matches!(func.inputs.first().map(|t| &t.1), Some(Ty::Ref { mutable: false, .. })),
            )
        } else {
            (String::new(), short.to_string(), false)
        };
        if !block.is_empty()
            && !receiver
            && ["name", "size", "align", "fields", "variants", "methods", "kind", "path", "params", "len"]
                .contains(&mname.as_str())
        {
            mname.push_str("_rust");
        }
        if !is_carrot_ident(&mname) || !api.checked.emitted.insert((block.clone(), mname.clone())) {
            return false;
        }
        let cfn = format!("{prefix}_typed_{short}");
        let mut ct_args = Vec::new();
        let mut ct_prelude = String::new();
        let mut cparams = Vec::new();
        let mut ct_call = Vec::new();
        let mut rparams = Vec::new();
        let mut rcall = Vec::new();
        let mut public_names = Vec::new();
        let (mut rs_pre, mut rs_post, mut ct_post) = (String::new(), String::new(), String::new());
        for (i, (a, n)) in args.into_iter().enumerate() {
            rs_pre.push_str(&a.rs_prelude);
            rs_post.push_str(&a.rs_writeback);
            let mut writeback = a.ct_writeback;
            let mut decl = a.decl;
            let mut pre = a.ct_prelude;
            let mut pass = a.ct_call;
            if i == 0 && receiver {
                let t = &func.inputs[0].1;
                decl = match &t {
                    Ty::Ref { mutable: true, .. } => "&mut self",
                    Ty::Ref { .. } => "&self",
                    _ => "self",
                }
                .into();
                pre = pre.replace("= this\n", "= self\n");
                for v in &mut pass {
                    *v = v.replace("this.", "self.");
                }
            } else {
                // Preserve upstream public parameter names, while the ABI keeps deliberately unique locals.
                let mut friendly = param_name(&func.inputs[i].0, i, &public_names);
                if friendly.starts_with("carrot_") || friendly.starts_with("arg_") {
                    friendly = unique_name(&format!("value_{friendly}"), &public_names);
                }
                decl = decl.replacen(&format!("{n}:"), &format!("{friendly}:"), 1);
                pre = rename_ident(&pre, &n, &friendly);
                writeback = rename_ident(&writeback, &n, &friendly);
                for expr in &mut pass {
                    *expr = rename_ident(expr, &n, &friendly);
                }
                public_names.push(friendly);
            }
            ct_post.push_str(&writeback);
            ct_args.push(decl);
            ct_prelude.push_str(&pre);
            ct_call.extend(pass);
            rcall.push(a.rs_call);
            for (p, r, c) in a.abi {
                rparams.push(format!("{p}: {r}"));
                cparams.push(format!("{p}: {c}"));
            }
        }
        let rt = shape.ty();
        let rcall = format!("{path}({})", rcall.join(", "));
        let (rret, cret, rbody, ctbody) = match &shape {
            Shape::Unit => {
                (String::new(), String::new(), format!("{rcall};"), format!("{cfn}({})", ct_call.join(", ")))
            }
            Shape::Scalar(p) if p == "char" => (
                " -> u32".into(),
                ": u32".into(),
                format!("{rcall} as u32"),
                format!("{cfn}({}) as char", ct_call.join(", ")),
            ),
            Shape::Scalar(p) if p != "bool" => {
                (format!(" -> {p}"), format!(": {p}"), rcall, format!("{cfn}({})", ct_call.join(", ")))
            }
            Shape::Scalar(_) => (
                " -> u8".into(),
                ": u8".into(),
                format!("u8::from({rcall})"),
                format!("{cfn}({}) != 0", ct_call.join(", ")),
            ),
            _ => {
                let mut cx = Decode::default();
                let result = shape.decode(&mut cx, "carrot_return.root", &prefix);
                let body = format!(
                    "let carrot_return = CarrotRustReturn {{ root: {cfn}({}) }}\n{}{result}",
                    ct_call.join(", "),
                    cx.code
                );
                (
                    " -> *mut CarrotRustValue".into(),
                    ": CPtr<CarrotRustValue>".into(),
                    format!("let carrot_value = {rcall};\n({}).boxed()", shape.encode("carrot_value", false)),
                    body,
                )
            }
        };
        let rbody = if rs_post.is_empty() {
            format!("{rs_pre}{rbody}")
        } else {
            format!("{rs_pre}let carrot_call_result={{ {rbody} }};\n{rs_post}carrot_call_result")
        };
        let ctbody = if ct_post.is_empty() {
            ctbody
        } else {
            format!("let carrot_call_result = {{ {ctbody} }}\n{ct_post}carrot_call_result")
        };
        let mut docs = String::new();
        rust_docs(&mut docs, "", item.docs.as_deref());
        let f = format!(
            "{docs}fn {mname}({}): {rt} {{\n    unsafe {{\n{ct_prelude}{ctbody}\n    }}\n}}",
            ct_args.join(", ")
        );
        api.checked.declarations.push(format!("priv fn {cfn}({}){cret}", cparams.join(", ")));
        api.checked.rust.push(format!(
            "#[unsafe(no_mangle)]\nunsafe extern \"C\" fn {cfn}({}){rret} {{\n{rbody}\n}}",
            rparams.join(", ")
        ));
        if let Some(l) = item.location() {
            api.origins.push((if block.is_empty() { mname.clone() } else { format!("{block}.{mname}") }, l));
        }
        if block.is_empty() {
            api.checked.functions.push(f);
        } else {
            if static_copy && let Some(i) = owner {
                let b = format!("{}Ref", api.types[i].name);
                static_copy = api.checked.emitted.insert((b.clone(), mname.clone()));
                if static_copy {
                    if let Some(l) = item.location() {
                        api.origins.push((format!("{b}.{mname}"), l));
                    }
                    api.checked.blocks.entry(b).or_default().push(f.clone());
                }
            }
            api.checked.blocks.entry(block).or_default().push(f);
        }
        true
    }
}
/// Replace a generated parameter token, not a local that contains its name.
fn rename_ident(text: &str, from: &str, to: &str) -> String {
    let mut renamed = String::new();
    let mut word = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c);
        } else {
            renamed.push_str(if word == from { to } else { &word });
            renamed.push(c);
            word.clear();
        }
    }
    renamed.push_str(if word == from { to } else { &word });
    renamed
}
fn text_arg(n: &str, owned: bool) -> Arg {
    let ct = "str";
    let ptr = format!("carrot_rust_text_ptr({n})");
    let mut a = arg(
        n,
        ct,
        "*const u8",
        "CPtr<u8>",
        ptr,
        format!(
            "(if {n}_len == 0 {{ \"\" }} else {{ ::core::str::from_utf8(unsafe {{ ::core::slice::from_raw_parts({n}, {n}_len) }}).expect(\"invalid UTF-8\") }}){}",
            if owned { ".to_owned()" } else { "" }
        ),
    );
    a.abi.push((format!("{n}_len"), "usize".into(), "usize".into()));
    a.ct_call.push(format!("{n}.len()"));
    a
}
fn slice_element(t: &Ty) -> Option<String> {
    match t {
        Ty::Prim(s)
            if matches!(
                s.as_str(),
                "u8" | "i8" | "u16" | "i16" | "u32" | "i32" | "u64" | "i64" | "f32" | "f64" | "usize" | "isize"
            ) =>
        {
            Some(s.clone())
        }
        Ty::Array(i, n) => Some(format!("[{}; {}]", slice_element(i)?, n.parse::<usize>().ok()?)),
        _ => None,
    }
}
fn rust_pod(t: &Ty) -> Option<String> {
    match t {
        Ty::Array(i, n) => Some(format!("[{}; {}]", rust_pod(i)?, n.parse::<usize>().ok()?)),
        t => slice_element(t),
    }
}
