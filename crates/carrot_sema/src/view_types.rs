//! Determine which declared types carry views *before* signatures, substitutions and
//! snapshots freeze their `AdtRef`s. Type bodies may name later declarations or form
//! mutually recursive graphs through indirection. Each declaration/edge is visited once.
use crate::globals::{Globals, TypeName};
use crate::session::Sema;
use carrot_syntax::ast::{EnumDecl, Type, TypeKind, VariantKind};
use carrot_tir::{FxHashMap, FxHashSet};

/// A dependency edge means "if the type at this name contains a view, so does the holder".
#[derive(Default)]
struct Graph {
    from: FxHashMap<TypeName, Vec<TypeName>>,
    live: FxHashSet<TypeName>,
    pending: Vec<TypeName>,
}

impl Graph {
    fn mark(&mut self, n: TypeName) {
        if self.live.insert(n) {
            self.pending.push(n);
        }
    }

    fn fields(&mut self, g: &Globals, module: usize, n: TypeName, decl: &EnumDecl) {
        for v in &decl.variants {
            match &v.kind {
                VariantKind::Unit => {}
                VariantKind::Tuple(ts) => ts.iter().for_each(|t| self.ty(g, module, n, t)),
                VariantKind::Struct(fs) => fs.iter().for_each(|f| self.ty(g, module, n, &f.ty)),
            }
        }
    }

    fn ty(&mut self, g: &Globals, module: usize, n: TypeName, t: &Type) {
        match &t.kind {
            TypeKind::Ref { .. } | TypeKind::Slice(_) => self.mark(n),
            TypeKind::Array(t, _) => self.ty(g, module, n, t),
            TypeKind::Tuple(ts) => ts.iter().for_each(|t| self.ty(g, module, n, t)),
            TypeKind::Path(parts) => {
                let Some((last, prefix)) = parts.split_last() else { return };
                let name = last.name.name.as_str();
                if prefix.is_empty() && name == "str" {
                    self.mark(n);
                    return;
                }
                // A raw pointer's pointee is not part of its value. A C function signature's
                // parameter/result types likewise say nothing about ownership of the pointer.
                if prefix.is_empty() && name == "CPtr" {
                    return;
                }
                for arg in &last.args {
                    self.ty(g, module, n, arg);
                }
                let target = if prefix.is_empty() {
                    Some(module)
                } else {
                    g.resolve_module_path(module, &prefix.iter().map(|p| p.name.name.clone()).collect::<Vec<_>>())
                };
                if let Some(dep) = target.and_then(|m| g.type_name(m, name)) {
                    self.from.entry(dep).or_default().push(n);
                    // Imported library declarations need not be rewalked.
                    if match dep {
                        TypeName::Struct(i) => g.struct_refs[i].second_class,
                        TypeName::Enum(i) => g.enum_refs[i].second_class,
                        TypeName::Alias(i) => g.aliases[i].is_second_class(),
                        TypeName::GenericAdt(i) => g.generic_adts[i].contains_views,
                        TypeName::GenericAlias(_) => false,
                    } {
                        self.mark(dep);
                    }
                }
            }
            // Written closure types lack captures. Constants, boxed existentials and declaration
            // parameters carry no borrowed value; the ordinary resolver validates their uses.
            _ => {}
        }
    }
}

impl Sema<'_> {
    pub(crate) fn classify_view_types(&mut self) {
        let mut graph = Graph::default();
        for (i, s) in self.src.structs.iter().enumerate().skip(self.start.strukt) {
            if let Some(s) = s {
                for f in &s.decl.fields {
                    graph.ty(&self.globals, s.module, TypeName::Struct(i), &f.ty);
                }
            }
        }
        for (i, e) in self.src.enums.iter().enumerate().skip(self.start.enumeration) {
            graph.fields(&self.globals, e.module, TypeName::Enum(i), e.decl);
        }
        for (i, a) in self.alias_decls.iter().enumerate().skip(self.start.alias) {
            graph.ty(&self.globals, a.module, TypeName::Alias(i), &a.decl.ty);
        }
        for (i, a) in self.globals.generic_aliases.iter().enumerate() {
            graph.ty(&self.globals, a.module, TypeName::GenericAlias(i), &a.decl.ty);
        }
        for (i, g) in self.globals.generic_adts.iter().enumerate().skip(self.start.generic_adt) {
            let n = TypeName::GenericAdt(i);
            if g.is_enum {
                graph.fields(&self.globals, g.module, n, self.tpl.enums[g.decl]);
            } else {
                for f in &self.tpl.structs[g.decl].fields {
                    graph.ty(&self.globals, g.module, n, &f.ty);
                }
            }
        }
        while let Some(dep) = graph.pending.pop() {
            if let Some(users) = graph.from.remove(&dep) {
                for n in users {
                    graph.mark(n);
                }
            }
        }
        for n in graph.live {
            match n {
                TypeName::Struct(i) => self.globals.struct_refs[i].second_class = true,
                TypeName::Enum(i) => self.globals.enum_refs[i].second_class = true,
                TypeName::GenericAdt(i) => self.globals.generic_adts[i].contains_views = true,
                TypeName::Alias(_) | TypeName::GenericAlias(_) => {}
            }
        }
    }
}
