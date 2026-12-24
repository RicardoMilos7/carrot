//! An ordinary Carrot value for an exhaustive public Rust record. Build and inspect both
//! native values by field name: an arbitrary Carrot integer never becomes a Rust enum or bool,
//! and pointer, lifetime, invariant-bearing private and Drop fields never enter this path.
use super::{input::Input, shape::Decode, shape::Shape, *};

#[derive(Clone, Debug)]
pub(super) struct Record {
    pub name: String,
    path: String,
    fields: Vec<(String, Leaf)>,
}
#[derive(Clone, Debug)]
enum Leaf {
    Number(String),
    Tag(String, String, Vec<(String, i128)>),
    Array(Box<Leaf>, usize),
    Record(Box<Record>),
}
impl Leaf {
    fn shape(&self) -> Shape {
        match self {
            Self::Number(n) => Shape::Scalar(n.clone()),
            Self::Tag(n, p, vs) => Shape::Enum(n.clone(), p.clone(), vs.clone()),
            Self::Array(e, n) => Shape::Array(Box::new(e.shape()), *n),
            Self::Record(r) => Shape::Record((**r).clone()),
        }
    }
    fn input(&self) -> Input {
        match self {
            Self::Number(n) => Input::Scalar(n.clone()),
            Self::Tag(n, p, vs) => Input::Enum(n.clone(), p.clone(), vs.clone()),
            Self::Array(e, n) => Input::Array(Box::new(e.input()), *n),
            Self::Record(r) => Input::Record((**r).clone()),
        }
    }
}

impl Record {
    pub fn expansion_cost(&self) -> usize {
        self.fields.iter().map(|(_, t)| t.shape().expansion_cost()).fold(1, usize::saturating_add)
    }
    pub fn decl(&self, native: &[Field]) -> String {
        let mut out = format!("struct {} : Copy, Clone {{\n", self.name);
        // register_checked_records preserves the original struct's public field order.
        for ((f, t), field) in self.fields.iter().zip(native) {
            rust_docs(&mut out, "    ", field.docs.as_deref());
            writeln!(out, "    {}: {},", carrot_name(f), t.shape().ty()).unwrap();
        }
        out.push_str("}\n");
        out
    }
    pub fn encode(&self, v: &str) -> String {
        let fields = self
            .fields
            .iter()
            .map(|(f, t)| t.shape().encode(&format!("&({v}).r#{f}"), true))
            .collect::<Vec<_>>()
            .join(", ");
        format!("CarrotRustValue::Seq(vec![{fields}])")
    }
    pub fn decode(&self, cx: &mut Decode, v: &str, p: &str) -> String {
        let fields = self
            .fields
            .iter()
            .enumerate()
            .map(|(i, (f, t))| {
                format!("{}: {}", carrot_name(f), t.shape().decode(cx, &format!("{p}_rv_child({v}, {i})"), p))
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("{} {{ {fields} }}", self.name)
    }
    pub fn unpack(&self, v: &str) -> String {
        let fields = self
            .fields
            .iter()
            .map(|(f, t)| format!("r#{f}: {}", t.input().unpack("i.next().expect(\"missing Rust record field\")")))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{{ let mut i=({v}).sequence().iter_mut(); {} {{ {fields} }} }}", self.path)
    }
    pub fn pack(&self, v: &str, p: &str, depth: usize) -> String {
        let s = format!("carrot_record_{depth}");
        let mut text = format!("{{ let {s} = {p}_rv_make_seq({})\n", self.fields.len());
        for (f, t) in &self.fields {
            writeln!(text, "{p}_rv_push({s}, {})", t.input().pack(&format!("({v}).{}", carrot_name(f)), p, depth + 1))
                .unwrap();
        }
        format!("{text}{s} }}")
    }
    pub fn borrowed_arg(&self, n: &str, p: &str, mutable: bool) -> Arg {
        let value = if n == "this" { "self" } else { n };
        let root = format!("carrot_{n}_param.root");
        let mut a = arg(
            n,
            &format!("&{}{}", if mutable { "mut " } else { "" }, self.name),
            "*mut CarrotRustValue",
            "CPtr<CarrotRustValue>",
            root.clone(),
            format!("&{}carrot_{n}_record", if mutable { "mut " } else { "" }),
        );
        a.ct_prelude = format!("let carrot_{n}_param = CarrotRustReturn {{ root: {} }}\n", self.pack(value, p, 0));
        a.rs_prelude = format!(
            "let {}carrot_{n}_record = {};\n",
            if mutable { "mut " } else { "" },
            self.unpack(&format!("unsafe {{ &mut *{n} }}"))
        );
        if mutable {
            a.rs_writeback = format!("unsafe {{ *{n} = {} }};\n", self.encode(&format!("carrot_{n}_record")));
            let mut cx = Decode::default();
            let val = self.decode(&mut cx, &root, p);
            a.ct_writeback = format!("{{\n{}*{value} = {val}\n}}\n", cx.code);
        }
        a
    }
}
impl Builder<'_> {
    pub(in crate::api) fn register_checked_records(&self, api: &mut Api, ids: &HashMap<u32, usize>) {
        let mut reserved = api.types.iter().map(|d| d.name.clone()).collect::<BTreeSet<_>>();
        for d in &api.types {
            match &d.class {
                Class::Enum { .. } => {
                    reserved.insert(format!("{}Value", d.name));
                }
                Class::Handle => {
                    for suffix in ["Ref", "Owned", "StaticRef"] {
                        reserved.insert(format!("{}{suffix}", d.name));
                    }
                }
                _ => {}
            }
        }
        let mut names = HashMap::new();
        let mut sorted: Vec<_> = api.types.iter().filter(|d| matches!(d.class, Class::Value { .. })).collect();
        sorted.sort_by_key(|d| &d.name);
        for d in sorted {
            let stem = format!("{}Value", d.name);
            let name = (0usize..)
                .map(|i| if i == 0 { stem.clone() } else { format!("{stem}{i}") })
                .find(|n| reserved.insert(n.clone()))
                .unwrap();
            names.insert(d.id, name);
        }
        let mut all = BTreeMap::new();
        let mut ids_in_order = names.keys().copied().collect::<Vec<_>>();
        ids_in_order.sort_unstable();
        for id in &ids_in_order {
            if let Some(record) = self.checked_record(api, ids, &names, *id, &mut 256, 0) {
                if let Some(loc) = self.krate.item(*id).and_then(Item::location) {
                    api.origins.push((record.name.clone(), loc));
                }
                all.insert(*id, record);
            }
        }
        api.checked.records = all;
    }
    fn checked_record(
        &self,
        api: &Api,
        ids: &HashMap<u32, usize>,
        names: &HashMap<u32, String>,
        id: u32,
        budget: &mut usize,
        depth: usize,
    ) -> Option<Record> {
        if depth > 16 || self.krate.item(id)?.attrs.non_exhaustive {
            return None;
        }
        let d = &api.types[*ids.get(&id)?];
        let Class::Value { fields, .. } = &d.class else { return None };
        if fields.is_empty() {
            return None;
        }
        let mut names_seen = BTreeSet::new();
        let fields = fields
            .iter()
            .map(|f| {
                let n = carrot_name(&f.rust_name);
                if !is_carrot_ident(&n) || !names_seen.insert(n) {
                    return None;
                }
                Some((f.rust_name.clone(), self.checked_record_leaf(api, ids, names, &f.ty, budget, depth + 1)?))
            })
            .collect::<Option<_>>()?;
        Some(Record { name: names.get(&id)?.clone(), path: d.rust_path.clone(), fields })
    }
    fn checked_record_leaf(
        &self,
        api: &Api,
        ids: &HashMap<u32, usize>,
        names: &HashMap<u32, String>,
        ty: &Ty,
        budget: &mut usize,
        depth: usize,
    ) -> Option<Leaf> {
        if depth > 16 {
            return None;
        }
        *budget = budget.checked_sub(1)?;
        match ty {
            Ty::Prim(n) if self.prim_layout(n).is_some() => Some(Leaf::Number(n.clone())),
            Ty::Array(e, n) => {
                let n = n.parse::<usize>().ok()?;
                if !(1..=128).contains(&n) {
                    return None;
                }
                let mut per = (*budget + 1) / n;
                let start = per;
                let el = self.checked_record_leaf(api, ids, names, e, &mut per, depth + 1)?;
                *budget = budget.checked_sub(n * (start - per))?;
                Some(Leaf::Array(Box::new(el), n))
            }
            Ty::Path { id: Some(id), args, .. } if args.is_empty() => {
                let d = &api.types[*ids.get(id)?];
                match &d.class {
                    Class::Value { .. } => {
                        Some(Leaf::Record(Box::new(self.checked_record(api, ids, names, *id, budget, depth + 1)?)))
                    }
                    Class::Enum { variants, .. } => {
                        Some(Leaf::Tag(d.name.clone(), d.rust_path.clone(), variants.clone()))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}
