//! Evidence for reusing a passing test (issue #2028). This is an allow-list over *typed* code,
//! not a search for suspicious function names. Unknown expressions, host services, indirect
//! calls and types with unproven destruction conservatively mean "execute".

use carrot_ctlib::codec::{Encode, Encoder};
use carrot_diag::{SourceMap, Span};
use carrot_sha256::Sha256;
use carrot_tir::visit::{Visit, walk_expr};
use carrot_tir::{Builtin, Expr, ExprKind as K, Function, LangItem, Program, TestEntry, Ty};
use std::collections::{BTreeMap, BTreeSet};

/// The corresponding test's source and transitive typed-definition fingerprint, or `None` if
/// skipping execution could hide host effects. Native-link policy must also be checked by the driver.
pub fn pure_test_cones(program: &Program, sources: &SourceMap) -> Vec<Option<String>> {
    if program.tests.is_empty() {
        return Vec::new();
    }
    if !program.test_hooks.is_empty()
        || program.consts.iter().skip(program.bundled_consts).any(|c| c.kind != carrot_tir::ConstKind::Const)
    {
        return vec![None; program.tests.len()];
    }
    let mut verified = BTreeMap::new();
    program.tests.iter().map(|test| evidence(program, sources, test, &mut verified)).collect()
}

#[derive(Default)]
struct Edges {
    calls: BTreeSet<usize>,
    consts: BTreeSet<usize>,
}

/// A standard Result.Ok(()) test epilogue may use Result, but arbitrary user destructor code,
/// even on an apparently empty block or at the end of a parameter's scope, must never be skipped.
fn simple_ty(p: &Program, ty: &Ty) -> bool {
    match ty {
        Ty::Unit | Ty::Never | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str | Ty::String => true,
        Ty::Array(elem, _) | Ty::Slice(elem) | Ty::Ref { inner: elem, .. } => simple_ty(p, elem),
        Ty::Tuple(fields) => fields.iter().all(|t| simple_ty(p, t)),
        Ty::Enum(a) => p.enums.get(a.id).is_some_and(|e| {
            (e.lang == Some(LangItem::Result)
                && (a.name.as_ref() == "std.option.Result<(), std.anyerror.AnyError>"
                    || a.name.as_ref() == "std.option.Result<(), std.assert.AssertError>")
                || e.name == "std.assert.AssertError")
                && e.drop_method.is_none()
        }),
        Ty::Struct(a) => p.structs.get(a.id).is_some_and(|s| {
            matches!(s.name.as_str(), "std.fmt.Formatter" | "std.anyerror.AnyError") && s.drop_method.is_none()
        }),
        Ty::Any(a) => a.name.as_ref() == "std.anyerror.Error",
        _ => false,
    }
}

struct Inspect<'a> {
    p: &'a Program,
    valid: bool,
    edges: Edges,
}

impl Visit for Inspect<'_> {
    fn expr(&mut self, e: &Expr) {
        if !self.valid {
            return;
        }
        self.valid = simple_ty(self.p, &e.ty);
        match &e.kind {
            K::Call(f, _, _) => {
                self.edges.calls.insert(f.0);
            }
            K::Const(id) => {
                self.edges.consts.insert(id.0);
            }
            K::Unit
            | K::Bool(_)
            | K::Int(_)
            | K::Float(_)
            | K::Char(_)
            | K::Str(_)
            | K::Bytes(_)
            | K::Local(_)
            | K::Block(_)
            | K::If(..)
            | K::While(..)
            | K::Loop(_)
            | K::ForRange { .. }
            | K::Break { .. }
            | K::Continue(_)
            | K::Return(_)
            | K::Assign(..)
            | K::Binary(..)
            | K::CompoundAssign(..)
            | K::Unary(..)
            | K::Match(..)
            | K::StringAsStr(_)
            | K::Cast(_)
            | K::Array(_)
            | K::ArrayRepeat(..)
            | K::Tuple(_)
            | K::Index(..)
            | K::Field(..)
            | K::Builtin(Builtin::Assertion(_), _) => {}
            // Only the standard compiler assertion error types (simple_ty above) can own errors.
            K::Variant(_, _) if matches!(e.ty, Ty::Enum(_)) => {}
            K::BoxAny { value, .. } if matches!(&value.ty, Ty::Enum(a) if a.name.as_ref() == "std.assert.AssertError") =>
                {}
            _ => self.valid = false,
        }
        if self.valid {
            walk_expr(self, e);
        }
    }
}

type Hash = [u8; 32];
type Proven = BTreeMap<usize, Option<(Hash, Edges)>>;

fn digest(span: Span, write: impl FnOnce(&mut Encoder)) -> Hash {
    let (b, _) = Encoder::new(span.file).anchored(span, write);
    let mut hash = Sha256::new();
    hash.update(&b);
    hash.finish()
}

fn inspect(p: &Program, sources: &SourceMap, f: &Function) -> Option<(Hash, Edges)> {
    // Power-assert lowering calls the embedded formatter on failure, and wraps a standard
    // AssertError in AnyError. These exact non-generic library routines only construct values;
    // they do not call user code. A replaced std, a user homonym, or a new routine is not trusted.
    let standard = match f.name.as_str() {
        "std.assert.test_assert" => Some("<std>/assert.ct"),
        // Debug attaches a source frame; optimized builds select the equivalent untraced value
        // constructor. Neither calls into the user error. Both are pinned to the embedded std.
        "std.anyerror.error_at" | "std.anyerror.error_plain" => Some("<std>/anyerror.ct"),
        "std.fmt.Formatter.new"
        | "std.fmt.Formatter.finish"
        | "std.fmt.Formatter.write_str"
        | "std.fmt.fmt_i64"
        | "std.fmt.fmt_u64" => Some("<std>/fmt.ct"),
        _ => None,
    };
    if let Some(path) = standard {
        let file = sources.get(f.span.file);
        // A Db restored from CTINCR owns its source text rather than borrowing STD_CTLIB.
        // Compare bytes, not pointer identity, in that case.
        let original = crate::package::std_library().modules().find(|module| module.file() == path);
        if file.path == path && original.is_some_and(|module| module.source() == &*file.text) {
            return Some((
                digest(f.span, |e| {
                    f.name.encode(e);
                    f.body.encode(e);
                }),
                Edges::default(),
            ));
        }
        return None;
    }
    if !f.body_checked || f.symbolic || !simple_ty(p, &f.ret) || f.locals.iter().any(|l| !simple_ty(p, &l.ty)) {
        return None;
    }
    if f.span.file != f.body.close.file {
        return None;
    }
    let src = &sources.get(f.span.file).text;
    let src = src.get(f.span.lo as usize..f.body.close.hi as usize)?;
    if src.contains("unsafe") {
        return None;
    }
    let mut v = Inspect { p, valid: true, edges: Edges::default() };
    v.block(&f.body);
    v.valid.then(|| {
        (
            digest(f.span, |e| {
                src.encode(e);
                f.name.encode(e);
                f.params.encode(e);
                f.ret.encode(e);
                f.locals.encode(e);
                f.body.encode(e);
            }),
            v.edges,
        )
    })
}

fn evidence(p: &Program, sources: &SourceMap, test: &TestEntry, verified: &mut Proven) -> Option<String> {
    let wrapper = p.functions.get(test.func.0)?;
    let body = p.functions.get(test.body.0)?;
    // Only the ordinary compiler-synthesized error printer is exempt from the effect check.
    // Property, fixture, before/after-each, replay and custom wrappers remain executable.
    if test.body == test.func || body.name.strip_suffix("_body") != Some(wrapper.name.as_str()) {
        return None;
    }
    if !wrapper.body.stmts.is_empty() {
        return None;
    }
    // A match scrutinee is evaluated once into a temporary. Expanded wrappers instead have
    // top-level setup/teardown statements, even when they have no fixture parameters or case suffix.
    let K::Block(block) = &wrapper.body.tail.as_ref()?.kind else { return None };
    let [carrot_tir::Stmt::Let(carrot_tir::Pat::Binding(id, _), initializer, None)] = block.stmts.as_slice() else {
        return None;
    };
    let K::Match(scrutinee, _) = &block.tail.as_ref()?.kind else { return None };
    if !matches!(&initializer.kind, K::Call(f, args, _) if *f == test.body && args.is_empty())
        || !matches!(&scrutinee.kind, K::Local(local) if local == id)
    {
        return None;
    }
    let mut hasher = Sha256::new();
    let mut todo = vec![test.body.0];
    let mut seen = BTreeSet::new();
    while let Some(i) = todo.pop() {
        if !seen.insert(i) {
            continue;
        }
        if seen.len() > 256 {
            return None;
        }
        let (hash, edges) = verified.entry(i).or_insert_with(|| inspect(p, sources, p.functions.get(i)?)).as_ref()?;
        hasher.update(hash);
        todo.extend(edges.calls.iter().copied());
        for &idx in &edges.consts {
            let c = p.consts.get(idx)?;
            if c.kind != carrot_tir::ConstKind::Const || !simple_ty(p, &c.value.ty) {
                return None;
            }
            let mut proof = Inspect { p, valid: true, edges: Edges::default() };
            proof.expr(&c.value);
            // Evaluated scalar/aggregate literals have no further unresolved implementation edges.
            if !proof.valid || !proof.edges.calls.is_empty() || !proof.edges.consts.is_empty() {
                return None;
            }
            hasher.update(&digest(c.span, |e| {
                c.name.encode(e);
                c.value.encode(e);
            }));
        }
    }
    // The test runner calls this generated wrapper, including on failure. Changes to its
    // generated code must invalidate older passes even when the user's test text is identical.
    hasher.update(&digest(wrapper.span, |e| wrapper.body.encode(e)));
    Some(hasher.finish_hex())
}
