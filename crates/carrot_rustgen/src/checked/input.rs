//! Composite parameters use the mirror of the result carrier. An owned Rust
//! string is moved out of the temporary tree, a borrowed str stays there until
//! its call returns, and a nested handle transfers through a type-checked Box.
use super::*;

pub(super) enum Input {
    Record(record::Record),
    Unit,
    Scalar(String),
    Text(bool),
    Enum(String, String, Vec<(String, i128)>),
    Handle(String, String),
    List(Box<Input>),
    Array(Box<Input>, usize),
    Tuple(Vec<Input>),
    Opt(Box<Input>),
    Res(Box<Input>, Box<Input>),
}
impl Input {
    fn ct(&self) -> String {
        match self {
            Self::Record(r) => r.name.clone(),
            Self::Unit => "()".into(),
            Self::Scalar(s) => s.clone(),
            Self::Text(true) => "String".into(),
            Self::Text(false) => "str".into(),
            Self::Enum(n, ..) => format!("{n}Value"),
            Self::Handle(n, _) => format!("{n}Owned"),
            Self::List(t) => format!("List<{}>", t.ct()),
            Self::Array(t, n) => format!("[{}; {n}]", t.ct()),
            Self::Tuple(ts) => format!("({})", ts.iter().map(Self::ct).collect::<Vec<_>>().join(", ")),
            Self::Opt(t) => format!("Option<{}>", t.ct()),
            Self::Res(t, e) => format!("Result<{}, {}>", t.ct(), e.ct()),
        }
    }
    pub(super) fn unpack(&self, v: &str) -> String {
        let v = format!("({v})");
        match self {
            Self::Record(r) => r.unpack(&v),
            Self::Unit => "()".into(),
            Self::Scalar(p) if p == "bool" => format!("{v}.bits() != 0"),
            Self::Scalar(p) if p.starts_with('f') => format!("{v}.real() as {p}"),
            Self::Scalar(p) if p == "char" => {
                format!("::core::char::from_u32({v}.bits() as u32).expect(\"invalid Unicode scalar\")")
            }
            Self::Scalar(p) => format!("{v}.bits() as {p}"),
            Self::Text(true) => format!("std::mem::take({v}.text())"),
            Self::Text(false) => format!("{v}.text().as_str()"),
            Self::Handle(_, rt) => format!("{v}.consume::<{rt}>()"),
            Self::Enum(_, rt, variants) => {
                let arms =
                    variants.iter().map(|(n, i)| format!("{} => {rt}::{n}", *i as u64)).collect::<Vec<_>>().join(", ");
                format!("match {v}.bits() {{ {arms}, _ => unreachable!(\"invalid checked enum\") }}")
            }
            Self::List(t) => format!("{v}.sequence().iter_mut().map(|x| {}).collect::<Vec<_>>()", t.unpack("x")),
            Self::Array(t, n) => format!(
                "{v}.sequence().iter_mut().map(|x| {}).collect::<Vec<_>>().try_into().ok().expect(\"expected {n} array elements\")",
                t.unpack("x")
            ),
            Self::Tuple(ts) => {
                let args = ts
                    .iter()
                    .map(|t| t.unpack("i.next().expect(\"missing tuple field\")"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{{ let mut i={v}.sequence().iter_mut(); ({args}) }}")
            }
            Self::Opt(t) => format!("{{let (tag,x)={v}.arm();if tag {{Some({})}} else {{None}}}}", t.unpack("x")),
            Self::Res(t, e) => {
                format!("{{let (tag,x)={v}.arm();if tag {{Ok({})}} else {{Err({})}}}}", t.unpack("x"), e.unpack("x"))
            }
        }
    }
    pub(super) fn pack(&self, value: &str, p: &str, depth: usize) -> String {
        let v = format!("({value})");
        let s = format!("carrot_sequence_{depth}");
        let x = format!("carrot_item_{depth}");
        match self {
            Self::Record(r) => r.pack(&v, p, depth),
            Self::Unit => format!("{p}_rv_make_bits(0)"),
            Self::Scalar(k) if k == "bool" => format!("{p}_rv_make_bits(if {v} {{ 1 }} else {{ 0 }})"),
            Self::Scalar(k) if k.starts_with('f') => format!("{p}_rv_make_real({v} as f64)"),
            Self::Scalar(_) => format!("{p}_rv_make_bits({v} as u64)"),
            Self::Text(_) => format!("{p}_rv_make_text(carrot_rust_text_ptr({v}), {v}.len())"),
            Self::Enum(..) => format!("{p}_rv_make_bits({v}.bits)"),
            Self::Handle(n, _) => {
                let name = snake(n);
                format!(
                    "{{ let mut {x} = {v}\nlet carrot_transferred = {p}_rv_own_{name}({x}.ptr)\n{x}.ptr = CPtr<{n}>.null()\ncarrot_transferred }}"
                )
            }
            Self::List(t) => {
                let el = t.pack(&x, p, depth + 1);
                format!(
                    "{{ let {s} = {p}_rv_make_seq({v}.len())\nfor {x} in {v}.into_iter() {{ {p}_rv_push({s}, {el}) }}\n{s} }}"
                )
            }
            Self::Array(t, n) => {
                // Carrot's array into_iter consumes the array safely, including non-Copy handles.
                let el = t.pack(&x, p, depth + 1);
                format!(
                    "{{ let {s} = {p}_rv_make_seq({n})\nfor {x} in {v}.into_iter() {{ {p}_rv_push({s}, {el}) }}\n{s} }}"
                )
            }
            Self::Tuple(ts) => {
                let mut text = format!("{{ let {s} = {p}_rv_make_seq({})\n", ts.len());
                for (i, t) in ts.iter().enumerate() {
                    writeln!(text, "{p}_rv_push({s}, {})", t.pack(&format!("{v}.{i}"), p, depth + 1)).unwrap();
                }
                format!("{text}{s} }}")
            }
            Self::Opt(t) => format!(
                "match {v} {{ Option.Some({x}) => {p}_rv_arm(1, {}), Option.None => {p}_rv_arm(0, CPtr<CarrotRustValue>.null()) }}",
                t.pack(&x, p, depth + 1)
            ),
            Self::Res(t, e) => format!(
                "match {v} {{ Result.Ok({x}) => {p}_rv_arm(1, {}), Result.Err({x}) => {p}_rv_arm(0, {}) }}",
                t.pack(&x, p, depth + 1),
                e.pack(&x, p, depth + 1)
            ),
        }
    }
}
impl Builder<'_> {
    fn in_shape(&self, ty: &Ty, api: &Api, ids: &HashMap<u32, usize>, depth: usize) -> Option<Input> {
        if depth > 16 {
            return None;
        }
        let nested = |t: &Ty| self.in_shape(t, api, ids, depth + 1);
        match ty {
            Ty::Prim(s) if s == "char" || self.prim_layout(s).is_some() => Some(Input::Scalar(s.clone())),
            Ty::Tuple(es) if es.is_empty() => Some(Input::Unit),
            Ty::Tuple(es) if es.len() >= 2 && es.len() <= 16 => {
                Some(Input::Tuple(es.iter().map(nested).collect::<Option<_>>()?))
            }
            Ty::Ref { mutable: false, inner } if matches!(&**inner,Ty::Prim(s) if s=="str") => Some(Input::Text(false)),
            Ty::Array(t, n) => Some(Input::Array(Box::new(nested(t)?), n.parse().ok()?)),
            Ty::Path { args, .. } if self.standard_shape(ty).is_some() => {
                match (self.standard_shape(ty)?, args.as_slice()) {
                    ("String", []) => Some(Input::Text(true)),
                    ("Vec", [t]) => Some(Input::List(Box::new(nested(t)?))),
                    ("Option", [t]) => Some(Input::Opt(Box::new(nested(t)?))),
                    ("Result", [t, e]) => Some(Input::Res(Box::new(nested(t)?), Box::new(nested(e)?))),
                    _ => None,
                }
            }
            Ty::Path { id: Some(id), .. } => {
                let d = &api.types[*ids.get(id)?];
                match &d.class {
                    Class::Value { .. } => Some(Input::Record(api.checked.records.get(&d.id)?.clone())),
                    Class::Handle => Some(Input::Handle(d.name.clone(), d.rust_path.clone())),
                    Class::Enum { variants, .. } => {
                        Some(Input::Enum(d.name.clone(), d.rust_path.clone(), variants.clone()))
                    }
                }
            }
            _ => None,
        }
    }
    /// The caller's handles are separate Rust allocations, never a fake contiguous [T].
    /// Construct a temporary slice of independent Rust values for the call, but only
    /// when a real standard Clone implementation authorizes copying each opaque value.
    pub(super) fn borrowed_sequence_arg(&self, n: &str, el: &Ty, api: &Api, ids: &HashMap<u32, usize>) -> Option<Arg> {
        let p = api.checked.prefix.clone();
        let shape = self.in_shape(el, api, ids, 0)?;
        let ct = shape.ct();
        let elt = match &shape {
            Input::Text(true) => {
                format!("{p}_rv_make_text(carrot_rust_text_ptr({n}[carrot_i].as_str()), {n}[carrot_i].len())")
            }
            Input::Handle(name, _) if api.checked.cloneable.contains(name) => {
                format!("{p}_rv_clone_{}({n}[carrot_i].ptr)", snake(name))
            }
            Input::Enum(..) | Input::Scalar(_) => shape.pack(&format!("{n}[carrot_i]"), &p, 0),
            _ => return None,
        };
        let build = Input::List(Box::new(shape)).unpack(&format!("unsafe {{ &mut *{n} }}"));
        let mut a = arg(
            n,
            &format!("[{ct}]"),
            "*mut CarrotRustValue",
            "CPtr<CarrotRustValue>",
            format!("carrot_{n}_param.root"),
            format!("&{build}"),
        );
        a.ct_prelude = format!(
            "let carrot_{n}_param = CarrotRustReturn {{ root: {p}_rv_make_seq({n}.len()) }}\n{{ let mut carrot_i: usize = 0\nwhile carrot_i < {n}.len() {{ {p}_rv_push(carrot_{n}_param.root, {elt})\ncarrot_i = carrot_i+1 }} }}\n"
        );
        Some(a)
    }
    pub(super) fn composite_arg(&self, ty: &Ty, api: &Api, ids: &HashMap<u32, usize>, n: &str) -> Option<Arg> {
        let shape = self.in_shape(ty, api, ids, 0)?;
        let p = api.checked.prefix.clone();
        let mut a = arg(
            n,
            &shape.ct(),
            "*mut CarrotRustValue",
            "CPtr<CarrotRustValue>",
            format!("carrot_{n}_param.root"),
            shape.unpack(&format!("unsafe {{ &mut *{n} }}")),
        );
        a.ct_prelude = format!(
            "let carrot_{n}_param = CarrotRustReturn {{ root: {} }}\n",
            shape.pack(if n == "this" { "self" } else { n }, &p, 0)
        );
        Some(a)
    }
}
