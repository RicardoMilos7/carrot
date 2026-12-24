//! Type-directed conversion of a Rust result into a private, shim-owned tree. No
//! assumption is made about the layout of Vec, Result, String, a tuple or an enum.
use super::super::*;
use std::fmt::Write as _;

#[derive(Clone, Debug)]
pub(super) enum Shape {
    Record(super::record::Record),
    Unit,
    Scalar(String),
    Text,
    ErrorText,
    Enum(String, String, Vec<(String, i128)>),
    Handle(String),
    Static(String),
    Borrow(Box<Shape>),
    Cow(Box<Shape>),
    Seq(Box<Shape>),
    Array(Box<Shape>, usize),
    Tuple(Vec<Shape>),
    Option(Box<Shape>),
    Result(Box<Shape>, Box<Shape>),
}

impl Shape {
    pub fn ty(&self) -> String {
        match self {
            Self::Record(r) => r.name.clone(),
            Self::Unit => "()".into(),
            Self::Scalar(p) => p.clone(),
            Self::Text | Self::ErrorText => "String".into(),
            Self::Enum(n, ..) => format!("{n}Value"),
            Self::Handle(n) => format!("{n}Owned"),
            Self::Static(n) => format!("{n}Ref"),
            Self::Borrow(e) | Self::Cow(e) => e.ty(),
            Self::Seq(e) => format!("List<{}>", e.ty()),
            Self::Array(e, n) => format!("[{}; {n}]", e.ty()),
            Self::Tuple(es) => format!("({})", es.iter().map(Self::ty).collect::<Vec<_>>().join(", ")),
            Self::Option(e) => format!("Option<{}>", e.ty()),
            Self::Result(t, e) => format!("Result<{}, {}>", t.ty(), e.ty()),
        }
    }

    /// The expression `v` has the Rust source type. For a returned borrowed collection its
    /// leaves are still references: copy numeric/enum/text values, never convert a borrow to ownership.
    pub fn encode(&self, v: &str, borrowed: bool) -> String {
        let v = format!("({v})");
        let scalar = if borrowed { format!("*{v}") } else { v.clone() };
        let r = "CarrotRustValue";
        match self {
            Self::Record(r) => r.encode(&v),
            Self::Unit => format!("{{ let () = {scalar}; {r}::Unit }}"),
            Self::Scalar(p) if p == "f32" || p == "f64" => format!("{r}::Real({scalar} as f64)"),
            Self::Scalar(_) => format!("{r}::Bits({scalar} as u64)"),
            Self::ErrorText => format!("{r}::Text((&CarrotRustErrorText(&{v})).message())"),
            Self::Text => format!("{r}::Text({v}.to_string())"),
            Self::Enum(_, path, variants) => {
                let arms = variants
                    .iter()
                    .map(|(n, i)| format!("{path}::{n} => ({i}i128) as u64"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(
                    "{r}::Bits(match {v} {{ {arms}, #[allow(unreachable_patterns)] _ => panic!(\"unrecognized enum variant\") }})"
                )
            }
            Self::Handle(_) if borrowed => format!("{r}::Owned(Box::new((*{v}).clone()))"),
            Self::Handle(_) => format!("{r}::Owned(Box::new({v}))"),
            Self::Static(_) => format!("{r}::Static({v} as *const _ as *const ())"),
            Self::Borrow(e) => e.encode(&v, true),
            Self::Cow(e) => e.encode(&format!("{v}.into_owned()"), false),
            Self::Seq(e) | Self::Array(e, _) => {
                let op = if borrowed { "iter" } else { "into_iter" };
                format!("{r}::Seq({v}.{op}().map(|x| {}).collect())", e.encode("x", borrowed))
            }
            Self::Tuple(es) => {
                // A tuple may contain independent borrowed slices; encode each component by its own shape.
                let xs = es
                    .iter()
                    .enumerate()
                    .map(|(i, e)| e.encode(&format!("{}{v}.{i}", if borrowed { "&" } else { "" }), borrowed))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{r}::Seq(vec![{xs}])")
            }
            Self::Option(e) => format!(
                "match {v} {{ Some(x) => {r}::Arm(true, Box::new({})), None => {r}::Arm(false, Box::new({r}::Unit)) }}",
                e.encode("x", borrowed)
            ),
            Self::Result(t, e) => format!(
                "match {v} {{ Ok(x) => {r}::Arm(true, Box::new({})), Err(x) => {r}::Arm(false, Box::new({})) }}",
                t.encode("x", borrowed),
                e.encode("x", borrowed)
            ),
        }
    }

    pub fn decode(&self, cx: &mut Decode, value: &str, prefix: &str) -> String {
        let v = cx.local("node", value);
        let child = |i: &str| format!("{prefix}_rv_child({v}, {i})");
        match self {
            Self::Record(r) => r.decode(cx, &v, prefix),
            Self::Borrow(e) | Self::Cow(e) => e.decode(cx, &v, prefix),
            Self::Unit => "()".into(),
            Self::Scalar(p) if p == "bool" => format!("{prefix}_rv_bits({v}) != 0"),
            Self::Scalar(p) if p == "f32" || p == "f64" => format!("{prefix}_rv_real({v}) as {p}"),
            Self::Scalar(p) if p == "char" => format!("{prefix}_rv_bits({v}) as u32 as char"),
            Self::Scalar(p) => format!("{prefix}_rv_bits({v}) as {p}"),
            Self::Text | Self::ErrorText => {
                format!("String.from_utf8_lossy(__slice_raw({prefix}_rv_data({v}), {prefix}_rv_len({v})))")
            }
            Self::Enum(n, _, _) => format!("{n}Value {{ bits: {prefix}_rv_bits({v}) }}"),
            Self::Handle(n) => format!("{n}Owned {{ ptr: {prefix}_rv_take({v}) as CPtr<{n}> }}"),
            Self::Static(n) => format!("{n}Ref {{ ptr: {prefix}_rv_static({v}) as CPtr<{n}> }}"),
            Self::Tuple(es) => {
                let es = es
                    .iter()
                    .enumerate()
                    .map(|(i, e)| e.decode(cx, &child(&i.to_string()), prefix))
                    .collect::<Vec<_>>();
                format!("({})", es.join(", "))
            }
            Self::Array(e, n) => {
                let es = (0..*n).map(|i| e.decode(cx, &child(&i.to_string()), prefix)).collect::<Vec<_>>();
                format!("[{}]", es.join(", "))
            }
            Self::Seq(e) => {
                let len = cx.local("len", &format!("{prefix}_rv_len({v})"));
                let list = cx.var("list");
                let i = cx.var("i");
                writeln!(
                    cx.code,
                    "let mut {list} = List<{}>.with_capacity({len})\nlet mut {i}: usize = 0\nwhile {i} < {len} {{",
                    e.ty()
                )
                .unwrap();
                let item = e.decode(cx, &child(&i), prefix);
                writeln!(cx.code, "{list}.push({item})\n{i} = {i} + 1\n}}").unwrap();
                list
            }
            Self::Option(e) => {
                let yes = cx.block(|s| format!("Option.Some({})", e.decode(s, &child("0"), prefix)));
                format!("if {prefix}_rv_tag({v}) != 0 {{ {yes} }} else {{ Option.None }}")
            }
            Self::Result(t, e) => {
                let yes = cx.block(|s| format!("Result.Ok({})", t.decode(s, &child("0"), prefix)));
                let no = cx.block(|s| format!("Result.Err({})", e.decode(s, &child("0"), prefix)));
                format!("if {prefix}_rv_tag({v}) != 0 {{ {yes} }} else {{ {no} }}")
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Decode {
    pub code: String,
    n: usize,
}
impl Decode {
    fn var(&mut self, label: &str) -> String {
        self.n += 1;
        format!("carrot_{label}_{}", self.n)
    }
    fn local(&mut self, label: &str, expr: &str) -> String {
        let n = self.var(label);
        writeln!(self.code, "let {n} = {expr}").unwrap();
        n
    }
    fn block(&mut self, f: impl FnOnce(&mut Self) -> String) -> String {
        let previous = std::mem::take(&mut self.code);
        let expr = f(self);
        let inner = std::mem::replace(&mut self.code, previous);
        format!("{inner}{expr}")
    }
}

impl Builder<'_> {
    pub(super) fn output_shape(
        &self,
        ty: &Ty,
        api: &Api,
        by_id: &HashMap<u32, usize>,
        static_ref: bool,
        depth: usize,
    ) -> Option<Shape> {
        if depth > 16 {
            return None;
        }
        let nested = |t: &Ty| self.output_shape(t, api, by_id, false, depth + 1);
        let known = |id: &Option<u32>| by_id.get(&id.as_ref().copied()?).map(|i| &api.types[*i]);
        match ty {
            Ty::Prim(p) if p == "char" || self.prim_layout(p).is_some() => Some(Shape::Scalar(p.clone())),
            Ty::Tuple(es) if es.is_empty() => Some(Shape::Unit),
            Ty::Tuple(es) if es.len() >= 2 && es.len() <= 16 => {
                Some(Shape::Tuple(es.iter().map(nested).collect::<Option<_>>()?))
            }
            Ty::Ref { inner, .. } => match &**inner {
                Ty::Prim(p) if p == "str" => Some(Shape::Text),
                Ty::Slice(e) => {
                    let element = nested(e)?;
                    element
                        .copyable_from_borrow(&api.checked)
                        .then_some(Shape::Borrow(Box::new(Shape::Seq(Box::new(element)))))
                }
                Ty::Path { id: Some(id), .. } if api.checked.records.contains_key(id) => {
                    Some(Shape::Borrow(Box::new(nested(inner)?)))
                }
                Ty::Path { id, .. } if static_ref && matches!(known(id)?.class, Class::Handle) => {
                    Some(Shape::Static(known(id)?.name.clone()))
                }
                _ => {
                    let contents = nested(inner)?;
                    contents.copyable_from_borrow(&api.checked).then_some(Shape::Borrow(Box::new(contents)))
                }
            },
            Ty::Array(e, n) => {
                let n = n.parse::<usize>().ok()?;
                (n > 0 && n <= 128).then_some(Shape::Array(Box::new(nested(e)?), n))
            }
            Ty::Path { args, .. } if self.standard_shape(ty).is_some() => {
                match (self.standard_shape(ty)?, args.as_slice()) {
                    ("String", []) => Some(Shape::Text),
                    ("Cow", [Ty::Prim(s)]) if s == "str" => Some(Shape::Cow(Box::new(Shape::Text))),
                    ("Cow", [t]) => {
                        let shape = nested(t)?;
                        // Blanket ToOwned via Clone guarantees the owned type is T. Other ToOwned
                        // implementations may have an unrelated associated type; do not infer them.
                        matches!(&shape,Shape::Handle(n) if api.checked.cloneable.contains(n))
                            .then_some(Shape::Cow(Box::new(shape)))
                    }
                    ("Vec", [e]) => Some(Shape::Seq(Box::new(nested(e)?))),
                    ("Option", [e]) => Some(Shape::Option(Box::new(nested(e)?))),
                    ("Result", [t, e]) => {
                        Some(Shape::Result(Box::new(nested(t)?), Box::new(nested(e).unwrap_or(Shape::ErrorText))))
                    }
                    _ => None,
                }
            }
            Ty::Path { id, .. } => {
                let d = known(id)?;
                match &d.class {
                    Class::Value { .. } => Some(Shape::Record(api.checked.records.get(&d.id)?.clone())),
                    Class::Handle => Some(Shape::Handle(d.name.clone())),
                    Class::Enum { variants, .. } => {
                        Some(Shape::Enum(d.name.clone(), d.rust_path.clone(), variants.clone()))
                    }
                }
            }
            _ => None,
        }
    }
}

impl Shape {
    /// Only these fields can be reconstructed as independent Carrot results. A Rust
    /// borrow is never turned into an owning handle for the borrowed allocation.
    fn copyable_from_borrow(&self, checked: &super::Checked) -> bool {
        match self {
            Self::Unit | Self::Text | Self::ErrorText | Self::Scalar(_) | Self::Enum(..) | Self::Record(_) => true,
            Self::Handle(n) => checked.cloneable.contains(n),
            Self::Array(e, _) | Self::Seq(e) | Self::Option(e) => e.copyable_from_borrow(checked),
            Self::Result(t, e) => t.copyable_from_borrow(checked) && e.copyable_from_borrow(checked),
            Self::Tuple(es) => es.iter().all(|e| e.copyable_from_borrow(checked)),
            Self::Static(_) | Self::Borrow(_) | Self::Cow(_) => false,
        }
    }

    /// The fixed-array syntax emits one expression per element. Bound the total, not just
    /// each dimension: [[T; 128]; 128] must not produce an unbounded generated module.
    pub fn expansion_cost(&self) -> usize {
        match self {
            Self::Array(t, n) => t.expansion_cost().saturating_mul(*n).saturating_add(1),
            Self::Borrow(t) | Self::Cow(t) | Self::Seq(t) | Self::Option(t) => t.expansion_cost().saturating_add(1),
            Self::Result(t, e) => t.expansion_cost().saturating_add(e.expansion_cost()).saturating_add(1),
            Self::Tuple(es) => es.iter().map(Shape::expansion_cost).fold(1, usize::saturating_add),
            Self::Record(r) => r.expansion_cost(),
            _ => 1,
        }
    }
}
