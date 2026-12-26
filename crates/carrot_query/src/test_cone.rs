//! Evidence for reusing a passing test (issue #2028). This is an allow-list over *typed* code,
//! not a search for suspicious function names. The proof follows everything the test can run: the functions it
//! calls, the closures it creates, the methods behind each `any` it boxes, and the drop, clone, comparison and hash
//! methods of every type it touches. An operation that reads or changes anything outside the test's own memory, and
//! any construct not listed here, means "execute".

use carrot_ctlib::codec::{Encode, Encoder};
use carrot_diag::{FileId, SourceMap, Span};
use carrot_sha256::Sha256;
use carrot_tir::visit::{Visit, walk_expr};
use carrot_tir::{Block, Builtin, Derives, Expr, ExprKind as K, FuncId, Function, Program, TestEntry, Ty};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The most definitions one proof follows. A larger test runs.
const MAX_CONE: usize = 8192;

/// The part of a failed `assert_eq`'s message that reads the environment, to choose its colors. It has no other
/// effect, and the driver's key covers the environment of the test.
const FAILURE_DIFF: &str = "std.assert.structural_diff";

/// The anchor of a definition without a place of its own.
const NOWHERE: Span = Span { file: FileId(0), lo: 0, hi: 0 };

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
    let sources = Sources::new(sources);
    let mut verified = BTreeMap::new();
    program.tests.iter().map(|test| evidence(program, &sources, test, &mut verified)).collect()
}

/// One definition a test can reach, by its index in the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Node {
    Function(usize),
    Closure(usize),
    Const(usize),
    Struct(usize),
    Enum(usize),
    VTable(usize),
}

type Edges = BTreeSet<Node>;
type Hash = [u8; 32];
type Proven = BTreeMap<Node, Option<(Hash, Edges)>>;

/// The built-in functions that only compute, or only touch memory the test itself allocated. The atomics are here
/// because nothing in a proven cone can start a thread.
fn pure_builtin(builtin: Builtin) -> bool {
    use Builtin as B;
    matches!(
        builtin,
        B::Simd(_)
            | B::Panic
            | B::Unreachable
            | B::Assertion(_)
            | B::StringNew
            | B::StringFrom
            | B::StringWithCapacity
            | B::StringTryWithCapacity
            | B::HeapNew
            | B::HeapNewIn
            | B::ListNew
            | B::ListNewIn
            | B::ListWithCapacity
            | B::ListWithCapacityIn
            | B::ListTryWithCapacity
            | B::ListTryWithCapacityIn
            | B::MapNew
            | B::MapNewIn
            | B::MapWithCapacity
            | B::MapTryWithCapacity
            | B::RawAlloc
            | B::RawRealloc
            | B::RawDealloc
            | B::RawTryAlloc
            | B::RawTryRealloc
            | B::RawRead
            | B::RawWrite
            | B::SliceRaw
            | B::CPtrNull
            | B::IntParse(_)
            | B::IntStep
            | B::FloatStr
            | B::FloatFromBits(_)
            | B::HashKey
            | B::Swap
            | B::Replace
            | B::AsciiPrefix
            | B::JsonStringPrefix
            | B::Sha256Blocks
            | B::Crc32Blocks
            | B::Crc32cBlocks
            | B::ViewAsText
            | B::BytesIntoString
            | B::StringIntoBytes
            | B::TargetOs
            | B::TargetArch
            | B::TargetTriple
            | B::DebugAssertions
            | B::BuildProfile
            | B::BlackBox
            | B::Atomic(..)
    )
}

/// Collects what a definition reaches, and whether each of its operations is allowed.
struct Inspect<'a> {
    p: &'a Program,
    /// The code is `std`'s own, byte for byte: its raw memory operations keep the promises `unsafe` asks for.
    trusted: bool,
    valid: bool,
    edges: Edges,
    types: HashSet<Ty>,
}

impl<'a> Inspect<'a> {
    fn new(p: &'a Program, trusted: bool) -> Self {
        Inspect { p, trusted, valid: true, edges: Edges::new(), types: HashSet::new() }
    }

    fn reject(&mut self) {
        self.valid = false;
    }

    /// Follows a type to the definitions that decide how its values are dropped, copied, compared, and hashed.
    fn ty(&mut self, ty: &Ty) {
        if !self.valid || self.types.contains(ty) {
            return;
        }
        match ty {
            Ty::Unit | Ty::Never | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str | Ty::String => return,
            // What a box holds is followed where the box is made (`BoxAny`), so its drop is too.
            Ty::Any(_) | Ty::Const(_) => return,
            Ty::Array(inner, _) | Ty::Slice(inner) | Ty::Ref { inner, .. } => self.ty(inner),
            Ty::Heap(inner, alloc) => {
                self.ty(inner);
                if let Some(alloc) = alloc.allocator_ty() {
                    self.ty(alloc);
                }
            }
            Ty::CPtr(inner) if self.trusted => self.ty(inner),
            Ty::Tuple(fields) => fields.iter().for_each(|t| self.ty(t)),
            Ty::Struct(a) => {
                self.edges.insert(Node::Struct(a.id));
            }
            Ty::Enum(a) => {
                self.edges.insert(Node::Enum(a.id));
            }
            Ty::Fn { sig, .. } => {
                sig.params.iter().for_each(|t| self.ty(t));
                self.ty(&sig.ret);
            }
            _ => self.reject(),
        }
        for fns in self.p.allocator_fns.iter().filter(|fns| fns.ty == *ty) {
            self.edges.extend([fns.allocate, fns.reallocate, fns.deallocate].map(|f| Node::Function(f.0)));
        }
        self.types.insert(ty.clone());
    }

    /// The methods the generated drop, clone, comparison, and hash code of a type calls. One whose body was never
    /// checked is one nothing in the program calls.
    fn glue(&mut self, drop: Option<FuncId>, derives: &Derives) {
        let methods = [drop, derives.eq_method, derives.lt_method, derives.clone_method, derives.hash_method];
        for f in methods.into_iter().flatten() {
            if self.p.functions.get(f.0).is_none_or(|f| f.body_checked) {
                self.edges.insert(Node::Function(f.0));
            }
        }
    }

    fn body(&mut self, f: &Function) {
        self.ty(&f.ret);
        f.locals.iter().for_each(|l| self.ty(&l.ty));
        self.block(&f.body);
    }
}

impl Visit for Inspect<'_> {
    fn expr(&mut self, e: &Expr) {
        if !self.valid {
            return;
        }
        self.ty(&e.ty);
        match &e.kind {
            K::Call(f, _, _) => {
                self.edges.insert(Node::Function(f.0));
            }
            K::Const(id) => {
                self.edges.insert(Node::Const(id.0));
            }
            K::Closure { closure, .. } => {
                self.edges.insert(Node::Closure(*closure));
            }
            K::BoxAny { vtable, .. } | K::AnyView { vtable, .. } => {
                self.edges.insert(Node::VTable(*vtable));
            }
            K::AnyIs { target, .. } | K::AnyDowncast { target, .. } | K::AnyDowncastRef { target, .. } => {
                self.ty(target)
            }
            K::LayoutOf { ty, .. } => self.ty(ty),
            K::Builtin(builtin, _) if !pure_builtin(*builtin) => self.reject(),
            K::PtrDeref(_) if !self.trusted => self.reject(),
            // A static outlives the test's own memory, and C code can do anything.
            K::Static(_) | K::ExternCall(..) | K::CFunction { .. } => self.reject(),
            // A closure or an `any` a proven test calls was made in its cone, which is where it is inspected: a test
            // takes no argument, and no static is read.
            K::ClosureCall { .. } | K::AnyCall { .. } | K::AnyUpcast { .. } => {}
            // Every method works on its receiver and arguments; what it calls for them is in their types (`glue`).
            K::Method(..) | K::Builtin(..) | K::PtrDeref(_) => {}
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
            | K::ForRangeValue { .. }
            | K::ForArray { .. }
            | K::ForSlice { .. }
            | K::ForMap { .. }
            | K::Labeled(..)
            | K::Break { .. }
            | K::Continue(_)
            | K::Return(_)
            | K::Assign(..)
            | K::Binary(..)
            | K::CompoundAssign(..)
            | K::OpAssign(..)
            | K::Unary(..)
            | K::Match(..)
            | K::StringAsStr(_)
            | K::ClosureView(_)
            | K::Cast(_)
            | K::Range { .. }
            | K::Deref(_)
            | K::Ref { .. }
            | K::DerefRef(_)
            | K::Slice { .. }
            | K::Array(_)
            | K::ArrayRepeat(..)
            | K::Tuple(_)
            | K::Index(..)
            | K::Struct(_)
            | K::Variant(..)
            | K::Field(..)
            | K::ConstCond(_)
            | K::ConstAssert { .. } => {}
        }
        walk_expr(self, e);
    }
}

fn digest(span: Span, write: impl FnOnce(&mut Encoder)) -> Hash {
    let (b, _) = Encoder::by_content(span.file).anchored(span, write);
    let mut hash = Sha256::new();
    hash.update(&b);
    hash.finish()
}

/// The source files, and which of them are the standard library this compiler was built with.
struct Sources<'a> {
    map: &'a SourceMap,
    embedded: BTreeSet<FileId>,
}

impl<'a> Sources<'a> {
    fn new(map: &'a SourceMap) -> Self {
        // A `Db` restored from CTINCR owns its source text rather than borrowing STD_CTLIB, so the texts are
        // compared, not their addresses.
        let modules: BTreeMap<_, _> =
            crate::package::std_library().modules().map(|module| (module.file(), module)).collect();
        let embedded = map
            .iter()
            .filter(|(_, file)| modules.get(file.path.as_str()).is_some_and(|m| m.source() == &*file.text))
            .map(|(id, _)| id)
            .collect();
        Sources { map, embedded }
    }

    /// Whether `span` is in the standard library's own code.
    fn trusts(&self, span: Span) -> bool {
        self.embedded.contains(&span.file)
    }
}

/// Whether the text of a definition asks for `unsafe`, or cannot be found to say that it does not.
fn mentions_unsafe(sources: &Sources, span: Span, body: &Block) -> bool {
    span.file != body.close.file
        || sources
            .map
            .get(span.file)
            .text
            .get(span.lo as usize..body.close.hi as usize)
            .is_none_or(|src| src.contains("unsafe"))
}

/// Checks one definition, and gives the fingerprint of its content with the definitions it reaches.
fn inspect(p: &Program, sources: &Sources, node: Node) -> Option<(Hash, Edges)> {
    match node {
        Node::Function(i) => {
            let f = p.functions.get(i)?;
            let leaf = f.name == FAILURE_DIFF && sources.trusts(f.span);
            let edges = if leaf { Edges::new() } else { code(p, sources, f)? };
            Some((digest(f.span, |e| function(f, e)), edges))
        }
        Node::Closure(i) => {
            let c = p.closures.get(i)?;
            let edges = code(p, sources, &c.func)?;
            let hash = digest(c.span, |e| {
                c.captures.encode(e);
                c.sig.encode(e);
                function(&c.func, e);
            });
            Some((hash, edges))
        }
        Node::Const(i) => {
            let c = p.consts.get(i)?;
            let mut v = Inspect::new(p, false);
            v.valid = c.kind == carrot_tir::ConstKind::Const;
            v.expr(&c.value);
            let hash = |e: &mut Encoder| {
                c.name.encode(e);
                c.value.encode(e);
            };
            v.valid.then(|| (digest(c.span, hash), v.edges))
        }
        Node::Struct(i) => {
            let def = p.structs.get(i)?;
            // The fields of `std`'s own containers are raw pointers, which only `std`'s own code can read.
            let place = def.fields.first().map(|f| f.span);
            let mut v = Inspect::new(p, place.is_some_and(|span| sources.trusts(span)));
            v.valid = !def.is_union;
            def.fields.iter().for_each(|f| v.ty(&f.ty));
            v.glue(def.drop_method, &def.derives);
            v.valid.then(|| (digest(place.unwrap_or(NOWHERE), |e| def.encode(e)), v.edges))
        }
        Node::Enum(i) => {
            let def = p.enums.get(i)?;
            let mut fields = def.variants.iter().flat_map(|variant| &variant.fields);
            let place = fields.clone().next().map(|f| f.span);
            let mut v = Inspect::new(p, place.is_some_and(|span| sources.trusts(span)));
            fields.by_ref().for_each(|f| v.ty(&f.ty));
            v.glue(def.drop_method, &def.derives);
            v.valid.then(|| (digest(place.unwrap_or(NOWHERE), |e| def.encode(e)), v.edges))
        }
        Node::VTable(i) => {
            let table = p.any_vtables.get(i)?;
            let mut v = Inspect::new(p, false);
            v.ty(&table.concrete);
            v.edges.extend(table.entries.iter().map(|f| Node::Function(f.0)));
            v.edges.extend(table.supers.iter().map(|&table| Node::VTable(table)));
            v.valid.then(|| (digest(NOWHERE, |e| table.encode(e)), v.edges))
        }
    }
}

/// What the code of a function or a closure reaches, when all of it is allowed.
fn code(p: &Program, sources: &Sources, f: &Function) -> Option<Edges> {
    let trusted = sources.trusts(f.span);
    if !f.body_checked || f.symbolic || !trusted && mentions_unsafe(sources, f.span, &f.body) {
        return None;
    }
    let mut v = Inspect::new(p, trusted);
    v.body(f);
    v.valid.then_some(v.edges)
}

fn function(f: &Function, e: &mut Encoder) {
    f.name.encode(e);
    f.params.encode(e);
    f.ret.encode(e);
    f.locals.encode(e);
    f.body.encode(e);
}

fn evidence(p: &Program, sources: &Sources, test: &TestEntry, verified: &mut Proven) -> Option<String> {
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
    let mut todo = vec![Node::Function(test.body.0)];
    let mut seen = BTreeSet::new();
    while let Some(node) = todo.pop() {
        if !seen.insert(node) {
            continue;
        }
        if seen.len() > MAX_CONE {
            return None;
        }
        let (hash, edges) = verified.entry(node).or_insert_with(|| inspect(p, sources, node)).as_ref()?;
        hasher.update(hash);
        todo.extend(edges.iter().copied());
    }
    // The test runner calls this generated wrapper, including on failure. Changes to its
    // generated code must invalidate older passes even when the user's test text is identical.
    hasher.update(&digest(wrapper.span, |e| wrapper.body.encode(e)));
    Some(hasher.finish_hex())
}
