//! A caller can explicitly compose an upstream borrowed result with an upstream observer,
//! without keeping a Rust loan whose origin Carrot cannot check. No extra getters are run
//! implicitly; the generated name spells every call in the chain.
use super::*;

struct Projection<'a> {
    method: &'a Item,
    func: &'a Func,
    tail: Option<Box<Projection<'a>>>,
}
impl Projection<'_> {
    fn append_names(&self, out: &mut Vec<String>) {
        out.push(snake(self.method.name.as_deref().unwrap_or_default()));
        if let Some(tail) = &self.tail {
            tail.append_names(out);
        }
    }
    fn append_inputs(&self, func: &mut Func, n: usize) {
        for (i, (name, t)) in self.func.inputs.iter().enumerate().skip(1) {
            func.inputs.push((format!("then{n}_{}", param_name(name, i, &[])), t.clone()));
        }
        if let Some(tail) = &self.tail {
            tail.append_inputs(func, n + 1)
        }
    }
}
impl<'a> Builder<'a> {
    #[allow(clippy::too_many_arguments)] // Mirrors checked_function, including the original call and source identity.
    pub(super) fn project_borrowed_result(
        &mut self,
        api: &mut Api,
        item: &Item,
        func: &Func,
        symbol: &str,
        self_ty: Option<&Ty>,
        path: &str,
        ids: &HashMap<u32, usize>,
    ) {
        if func.is_unsafe || func.generic || func.is_async || func.variadic {
            return;
        }
        let Some(output) = func.output.as_ref().map(|t| substitute_self(t, self_ty)) else { return };
        let Some((borrowed, _)) = self.borrowed_record(&output) else { return };
        let projections = self.projections(borrowed, 0);
        for projection in projections.into_iter().take(64) {
            let mut names = vec![symbol.to_string()];
            projection.append_names(&mut names);
            let name = names.join("_then_");
            let mut f = func.clone();
            projection.append_inputs(&mut f, 0);
            let mut input = func.inputs.len();
            let args = (0..input).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ");
            let expression = format!("{path}({args})");
            let Some((body, result, _)) = self.project_expression(&projection, &output, &expression, &mut input, 0)
            else {
                continue;
            };
            f.output = Some(result);
            f.static_result = false;
            f.abi_c = false;
            let params = (0..f.inputs.len()).map(|i| format!("a{i}")).collect::<Vec<_>>().join(", ");
            let rust_path = format!("(|{params}| {body})");
            let doc = std::iter::once(item.name.as_deref().unwrap_or("function"))
                .chain(names.iter().skip(1).map(String::as_str))
                .collect::<Vec<_>>()
                .join(" → ");
            let docs = format!(
                "Calls Rust `{doc}` in a single loan scope. Any borrowed text is copied; absent Option values skip the remaining calls.\n\n{}",
                item.docs.as_deref().unwrap_or_default()
            );
            let source = Item {
                id: item.id,
                name: item.name.clone(),
                public: item.public,
                attrs: item.attrs.clone(),
                docs: Some(docs),
                file: item.file.clone(),
                line: item.line,
                column: item.column,
                kind: Kind::Function(f.clone()),
            };
            self.checked_function(api, &source, &f, &name, self_ty, &rust_path, ids, false);
        }
    }

    /// The only unbound result admitted here is a public lifetime-parameterized, sized nominal
    /// value. Calling a safe observer on a real Rust value does not manufacture any reference.
    fn borrowed_record(&self, ty: &Ty) -> Option<(&'a Item, bool)> {
        let (ty, optional) = if self.standard_shape(ty) == Some("Option") {
            let Ty::Path { args, .. } = ty else { return None };
            (args.first()?, true)
        } else {
            (ty, false)
        };
        let ty = if let Ty::Ref { inner, .. } = ty { inner.as_ref() } else { ty };
        let Ty::Path { id: Some(id), args, .. } = ty else { return None };
        if !args.is_empty() {
            return None;
        }
        let item = self.krate.item(*id)?;
        if !item.public
            || !self.known_sized(item)
            || !matches!(item.kind, Kind::Struct { generic: false, borrowed: true, .. })
        {
            return None;
        }
        Some((item, optional))
    }

    fn projections(&self, item: &'a Item, depth: usize) -> Vec<Projection<'a>> {
        let Kind::Struct { impls, .. } = &item.kind else { return vec![] };
        let mut methods = BTreeMap::new();
        for id in impls {
            let Some(Kind::Impl(block)) = self.krate.item(*id).map(|i| &i.kind) else { continue };
            if !block.inherent || block.generic || block.for_id != Some(item.id) {
                continue;
            }
            for id in &block.items {
                let Some(i) = self.krate.item(*id) else { continue };
                let (Some(name), Kind::Function(f)) = (&i.name, &i.kind) else { continue };
                if !i.public
                    || !is_carrot_ident(name)
                    || f.generic
                    || f.is_async
                    || f.variadic
                    || f.is_unsafe
                    || !f.inputs.first().is_some_and(|(n, t)| {
                        n == "self" && matches!(t, Ty::Ref { mutable: false, .. } | Ty::Generic(_))
                    })
                    || f.inputs.len() > 8
                {
                    continue;
                }
                let Some(t) = &f.output else { continue };
                methods.insert(name, (i, f, t));
            }
        }
        let mut out = Vec::new();
        for (_, (method, func, ty)) in methods {
            if self.leaf(ty, "text").is_some() {
                out.push(Projection { method, func, tail: None });
            } else if depth == 0
                && let Some((next, _)) = self.borrowed_record(ty)
            {
                out.extend(self.projections(next, depth + 1).into_iter().map(|p| Projection {
                    method,
                    func,
                    tail: Some(Box::new(p)),
                }));
            }
            if out.len() >= 64 {
                break;
            }
        }
        out
    }

    // Only scalars and owned or immediately copied strings. Rust's Option constructors stay
    // inside the original borrow scope before the usual checked marshaling begins.
    fn leaf(&self, ty: &Ty, value: &str) -> Option<(String, Ty, bool)> {
        if matches!(ty,Ty::Prim(p) if self.prim_layout(p).is_some()) || self.standard_shape(ty) == Some("String") {
            return Some((value.into(), ty.clone(), false));
        }
        if matches!(ty,Ty::Ref{mutable:false,inner} if matches!(inner.as_ref(),Ty::Prim(p) if p=="str")) {
            return Some((format!("({value}).to_owned()"), ty.clone(), false));
        }
        if let Ty::Ref { mutable: false, inner } = ty
            && matches!(inner.as_ref(),Ty::Prim(p) if self.prim_layout(p).is_some())
        {
            return Some((format!("*({value})"), inner.as_ref().clone(), false));
        }
        if self.standard_shape(ty) == Some("Option")
            && let Ty::Path { args, id, path } = ty
            && args.len() == 1
        {
            let (body, t, false) = self.leaf(&args[0], "last_leaf")? else { return None };
            return Some((
                format!("({value}).map(|last_leaf| {body})"),
                Ty::Path { args: vec![t], id: *id, path: path.clone() },
                true,
            ));
        }
        None
    }
    fn project_expression(
        &self,
        p: &Projection<'_>,
        input_ty: &Ty,
        expression: &str,
        next: &mut usize,
        level: usize,
    ) -> Option<(String, Ty, bool)> {
        let (_, input_optional) = self.borrowed_record(input_ty)?;
        let params = (0..p.func.inputs.len() - 1)
            .map(|_| {
                let s = format!("a{next}");
                *next += 1;
                s
            })
            .collect::<Vec<_>>()
            .join(", ");
        let method = p.method.name.as_deref()?;
        let temp = format!("borrowed{level}");
        let expr = format!("{temp}.r#{method}({params})");
        let out = p.func.output.as_ref()?;
        let (result, ty, result_optional) = if let Some(tail) = &p.tail {
            self.project_expression(tail, out, &expr, next, level + 1)?
        } else {
            self.leaf(out, &expr)?
        };
        if input_optional {
            let method = if result_optional { "and_then" } else { "map" };
            let ty = if result_optional {
                ty
            } else {
                let Ty::Path { path, id, .. } = input_ty else { return None };
                Ty::Path { path: path.clone(), id: *id, args: vec![ty] }
            };
            Some((format!("({expression}).{method}(|{temp}| {result})"), ty, true))
        } else {
            Some((format!("{{ let {temp}={expression}; {result} }}"), ty, result_optional))
        }
    }
}
