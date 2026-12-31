//! Origin inference for returned views and for views stored in locals (memory-rules.md, RT).
//!
//! A function whose return type is second-class (`&T`, `&mut T`, `str`, `[T]`, or an aggregate containing one)
//! must return a view of its contributing parameters, or a static view. The origin set of an expression is
//! inferred by data flow through the body; a call with a second-class result maps the callee's signature origin
//! back to the argument. The check stays local: a body is analyzed against signatures only.
//!
//! The same walk enforces RT5: a second-class value stored in a local may only derive from static data, from a
//! parameter, or from a local of the same or an enclosing block. A temporary, or a local of an inner block, dies
//! too early, which is E0123.
//!
//! The signature summaries are computed first, to a fixpoint, because a call needs its callee's origin. The
//! errors are reported on a final pass over the stable summaries.

use carrot_diag::{Code, Diagnostics, Span};
use carrot_tir::{self as tir, BindMode, LazyVec, LocalId, LocalKind, Pat, Signature};
use std::collections::BTreeSet;

/// Where a value may borrow from, and whether it borrows from storage that does not live long enough for a
/// binding or a return: a temporary, or a local of this function.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Origin {
    /// The parameters whose storage the value may borrow from.
    params: BTreeSet<usize>,
    /// The locals whose storage the value may borrow from (an owned parameter included).
    locals: BTreeSet<usize>,
    /// The value borrows from a temporary, which dies at the end of its statement.
    temp: bool,
    /// A projected destination may be permanent storage even when reached by an alias.
    static_storage: bool,
    /// The parameters in `params` whose *own* storage the value may borrow: their place, an owned field, or a
    /// pointee of a pointer they hold. A parameter in `params` but not here is reached only through a view it holds
    /// (memory-rules.md, RT6).
    direct: BTreeSet<usize>,
    /// The part of the origin the value reaches exclusively: the places a store through it can leave a view in
    /// (RF5a). The other places are only read through it.
    stores: Stores,
}

/// The parameters and locals a view can be stored in through a value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Stores {
    params: BTreeSet<usize>,
    locals: BTreeSet<usize>,
}

impl Origin {
    /// What a view the parameter holds may borrow: reached through the parameter, not its own storage (RT6).
    fn param(index: usize) -> Origin {
        Origin { params: BTreeSet::from([index]), ..Origin::default() }
    }

    /// The parameter's own storage: its place, an owned field of it, or a pointee of a pointer it holds.
    fn param_storage(index: usize) -> Origin {
        Origin { params: BTreeSet::from([index]), direct: BTreeSet::from([index]), ..Origin::default() }
    }

    /// A value that lives in the storage of a local, an owned parameter, or a temporary.
    fn local(id: LocalId) -> Origin {
        Origin { locals: BTreeSet::from([id.0]), ..Origin::default() }
    }

    /// A value computed by this statement, whose storage dies at its end.
    fn temp() -> Origin {
        Origin { temp: true, ..Origin::default() }
    }

    /// Match/for scrutinee temporaries live for the entire statement. A proxy can
    /// take another view inside the arm, but its storage still dies before the
    /// enclosing block continues. Name the scoped binding rather than treating
    /// it as either an already-expired temporary or an immortal origin.
    fn in_pattern_scope(&self, id: LocalId, extends_temp: bool) -> std::borrow::Cow<'_, Origin> {
        if self.temp && extends_temp {
            let mut scoped = self.clone();
            scoped.temp = false;
            scoped.locals.insert(id.0);
            std::borrow::Cow::Owned(scoped)
        } else {
            std::borrow::Cow::Borrowed(self)
        }
    }

    fn join(&mut self, other: &Origin) {
        self.params.extend(other.params.iter().copied());
        self.locals.extend(other.locals.iter().copied());
        self.temp |= other.temp;
        self.static_storage |= other.static_storage;
        self.direct.extend(other.direct.iter().copied());
        self.join_stores(other);
    }

    fn join_stores(&mut self, other: &Origin) {
        self.stores.params.extend(other.stores.params.iter().copied());
        self.stores.locals.extend(other.stores.locals.iter().copied());
    }

    /// The value reaches its whole origin exclusively.
    fn exclusive(mut self) -> Origin {
        self.stores.params.extend(self.params.iter().copied());
        self.stores.locals.extend(self.locals.iter().copied());
        self
    }

    /// The places a store through the value can leave a view in, as the owner of the store.
    fn stored_in(&self) -> Origin {
        Origin { params: self.stores.params.clone(), locals: self.stores.locals.clone(), ..Origin::default() }
    }

    /// The parameters a second-class result derives from, if the signature can say it: none for static data
    /// or for a value that borrows from the function's own storage (an error reported elsewhere).
    fn summary(&self) -> Vec<usize> {
        if self.temp || !self.locals.is_empty() {
            return Vec::new();
        }
        self.params.iter().copied().collect()
    }

    /// Whether every parameter this value borrows from is reached only through a view it holds (RT6).
    fn through_only(&self) -> bool {
        self.direct.is_empty()
    }

    /// Whether returning this value would return storage of the function itself (RT2).
    fn escapes(&self) -> bool {
        self.temp || !self.locals.is_empty()
    }
}

/// A function's return-origin summary after one pass of the fixpoint: the parameters it derives from, and whether it
/// reaches them only through the views they hold (RT6).
pub type Summary = (Vec<usize>, bool, Vec<(usize, usize, bool)>, Option<crate::effects::Accesses>);

/// Computes every signature's return origin, to a fixpoint, and gives the summary each function of `checked` had after
/// each pass. `callees[k]` are the functions `checked[k]` calls; `replay[k]` is, for a function that and every function
/// it reaches are unchanged since an earlier run (`check_bodies_reusing`), the summaries it had in that run, pass by
/// pass, which it has again: they are set instead of computed.
///
/// The signatures are found by iterating in function order, each function reading the summaries of the ones before it
/// in the same pass (Gauss-Seidel). Two things make that cheap without changing what any pass finds: a function none of
/// whose callees changed since it was last summarized keeps its summary, and functions that do not call each other are
/// summarized together, on several threads ([`independent`]).
pub(crate) fn fixpoint(
    sigs: &mut LazyVec<'static, Signature>,
    functions: &LazyVec<'static, tir::Function>,
    checked: &[usize],
    callees: &[Vec<usize>],
    replay: &[Option<&[Summary]>],
    defs: tir::TypeDefs,
) -> Vec<Vec<Summary>> {
    let mut history: Vec<Vec<Summary>> = vec![Vec::new(); checked.len()];
    let groups = independent(checked, callees);
    // Time counts the changes of signatures: when each one last changed, and when each function last read them.
    let mut now = 0usize;
    let mut changed_at = vec![0usize; sigs.len()];
    let mut read_at = vec![0usize; checked.len()];
    // The summary of one function can feed the next, so iterate until nothing changes.
    for pass in 0..=checked.len() {
        let before = now;
        for group in &groups {
            // A summary reads the signatures of its callees, and of its own only what no pass changes.
            let todo: Vec<usize> = (group.iter().copied())
                .filter(|&k| {
                    let newer = |&i: &usize| changed_at[i] > read_at[k];
                    replay[k].is_none() && (pass == 0 || callees[k].iter().any(newer))
                })
                .collect();
            let mut found = crate::map((&*sigs, functions, defs), todo.len(), |(sigs, functions, defs), n| {
                let i = checked[todo[n]];
                summarize(sigs, i, &functions[i], defs)
            })
            .into_iter();
            todo.iter().for_each(|&k| read_at[k] = now);
            let mut computed = todo.iter().copied().peekable();
            for &k in group {
                let summary = match replay[k] {
                    // What the earlier run found in this pass; past its last pass, the summary stayed what it was.
                    Some(earlier) => earlier[pass.min(earlier.len() - 1)].clone(),
                    None => {
                        let summary = match computed.next_if_eq(&k) {
                            Some(_) => found.next().expect("one summary per function"),
                            None => history[k].last().expect("the first pass summarizes every function").clone(),
                        };
                        history[k].push(summary.clone());
                        summary
                    }
                };
                let i = checked[k];
                let (origins, through, stores, accesses) = summary;
                if sigs[i].ret_origins != origins
                    || sigs[i].ret_through != through
                    || sigs[i].borrow_accesses != accesses
                    || sigs[i].view_stores != stores
                {
                    sigs[i].ret_origins = origins;
                    sigs[i].ret_through = through;
                    sigs[i].view_stores = stores;
                    sigs[i].borrow_accesses = accesses;
                    now += 1;
                    changed_at[i] = now;
                }
            }
        }
        if now == before {
            break;
        }
    }
    for (k, earlier) in replay.iter().enumerate() {
        if let Some(earlier) = earlier {
            history[k] = earlier.to_vec();
        }
    }
    history
}

/// The positions of `checked` in groups, such that going through the groups, in any order within one, gives each
/// function the signatures that going through `checked` in order gives it. When one function calls another, the
/// earlier of the two is in an earlier group: a function reads what its earlier callees have just become, and what its
/// later ones still were.
fn independent(checked: &[usize], callees: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let position: tir::FxHashMap<usize, usize> = checked.iter().enumerate().map(|(k, &i)| (i, k)).collect();
    // For each function, the functions before it that it calls or that call it.
    let mut earlier: Vec<Vec<usize>> = vec![Vec::new(); checked.len()];
    for (k, callees) in callees.iter().enumerate() {
        for &j in callees.iter().filter_map(|i| position.get(i)) {
            if j != k {
                earlier[j.max(k)].push(j.min(k));
            }
        }
    }
    let mut group_of = vec![0usize; checked.len()];
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for k in 0..checked.len() {
        let group = earlier[k].iter().map(|&j| group_of[j] + 1).max().unwrap_or(0);
        group_of[k] = group;
        if group == groups.len() {
            groups.push(Vec::new());
        }
        groups[group].push(k);
    }
    groups
}

/// Reports E0122 and E0123 for each function of `todo`, from the stable summaries: what each one reports, in
/// order.
pub(crate) fn report(
    sigs: &LazyVec<'static, Signature>,
    functions: &LazyVec<'static, tir::Function>,
    todo: &[usize],
    defs: tir::TypeDefs,
) -> Vec<Vec<carrot_diag::Diagnostic>> {
    crate::map((sigs, functions, defs), todo.len(), |(sigs, functions, defs), k| {
        let f = &functions[todo[k]];
        let mut found = Diagnostics::default();
        let mut a = Analyzer::new(sigs, f, defs, Some(&mut found));
        a.observed_drops = crate::liveness::observed_drops(f, defs);
        a.body();
        found.into_vec()
    })
}

/// The return origin of `f` from the signatures as they are: its summary and whether it reaches its parameters only
/// through the views they hold.
fn summarize(sigs: &LazyVec<'static, Signature>, i: usize, f: &tir::Function, defs: tir::TypeDefs) -> Summary {
    let mut analyzer = Analyzer::new(sigs, f, defs, None);
    let origin = analyzer.body();
    (
        origin.summary(),
        !origin.escapes() && origin.through_only(),
        analyzer.stores.into_iter().collect(),
        crate::effects::infer(sigs, &sigs[i], f, defs),
    )
}

/// The functions `f`'s body calls: the signatures its summary reads.
pub(crate) fn callees_of(f: &tir::Function) -> Vec<usize> {
    struct Calls(Vec<usize>);
    impl tir::visit::Visit for Calls {
        fn expr(&mut self, e: &tir::Expr) {
            if let tir::ExprKind::Call(callee, ..) = &e.kind {
                self.0.push(callee.0);
            }
            tir::visit::walk_expr(self, e);
        }
    }
    let mut calls = Calls(Vec::new());
    tir::visit::Visit::block(&mut calls, &f.body);
    calls.0.sort_unstable();
    calls.0.dedup();
    calls.0
}

/// Check the closure's return origins and RT5 stores against the stable ordinary function summaries.
/// A closure's view result may borrow its explicit input values, never its capture record.
pub(crate) fn check_closure(
    func: &tir::Function,
    sigs: &LazyVec<'static, Signature>,
    defs: tir::TypeDefs,
    diags: &mut Diagnostics,
) {
    if func.symbolic {
        return;
    }
    let mut analyzer = Analyzer::new(sigs, func, defs, Some(diags));
    analyzer.closure = true;
    analyzer.observed_drops = crate::liveness::observed_drops(func, defs);
    analyzer.body();
}

struct Analyzer<'a> {
    /// Capture slots have parameter-like conventions, but are never explicit callback inputs.
    closure: bool,
    sigs: &'a LazyVec<'static, Signature>,
    defs: tir::TypeDefs<'a>,
    f: &'a tir::Function,
    /// The origin of every local that is not a borrowed parameter; borrowed parameters are computed from the
    /// signature, and view bindings inherit the origin of their scrutinee.
    bindings: Vec<Option<Origin>>,
    /// For an arm/loop proxy, the actual slot it views. Its component's stored payload
    /// and the slot containing that payload can have different owners.
    view_places: Vec<Option<Origin>>,
    /// The union of the origins of every returned expression.
    returns: Origin,
    /// A caller-provided holder may retain the source value beyond this call.
    stores: BTreeSet<(usize, usize, bool)>,
    /// Only a destructor that may read a retained view imposes reverse-declaration-order constraints.
    observed_drops: Vec<bool>,
    /// `Some` on the reporting pass.
    report: Option<&'a mut Diagnostics>,
    /// The block tree: `block_parent[id]` is the block that encloses block `id`, or `None` for the function body.
    block_parent: Vec<Option<usize>>,
    /// The block whose statements are being analyzed.
    current_block: usize,
    /// A conditional write is not a strong update on every incoming path.
    conditional_depth: usize,
    /// The block each local is declared in. Borrowed parameters have none (they live for the whole call).
    local_block: Vec<Option<usize>>,
    /// The enclosing loops, innermost last: the label a jump may name and the joined origin of their `break`
    /// values (only a `loop` gives one back).
    loops: Vec<LoopOrigin>,
    /// The label of the loop the next loop node is about to be checked with (`'a: loop ...`).
    pending_label: Option<String>,
}

/// One open loop for the origin of its `break` values.
struct LoopOrigin {
    label: Option<String>,
    origin: Origin,
}

impl<'a> Analyzer<'a> {
    fn new(
        sigs: &'a LazyVec<'static, Signature>,
        f: &'a tir::Function,
        defs: tir::TypeDefs<'a>,
        report: Option<&'a mut Diagnostics>,
    ) -> Self {
        let mut local_block = vec![None; f.locals.len()];
        for (i, local) in f.locals.iter().enumerate() {
            // An owned parameter lives until the function returns; a view of it kept in a local is fine, but
            // returning one is E0122 through the origin. A parameter whose type is itself a view is a
            // view-typed parameter (RT2): its value is a copy of the caller's view, so returning it is fine.
            if local.kind == LocalKind::OwnParam && !local.ty.is_second_class() {
                local_block[i] = Some(0);
            }
        }
        Analyzer {
            closure: false,
            sigs,
            defs,
            f,
            bindings: vec![None; f.locals.len()],
            view_places: vec![None; f.locals.len()],
            returns: Origin::default(),
            stores: BTreeSet::new(),
            observed_drops: Vec::new(),
            report,
            block_parent: vec![None],
            current_block: 0,
            conditional_depth: 0,
            local_block,
            loops: Vec::new(),
            pending_label: None,
        }
    }
    /// Analyzes the body and returns the union of the origins of all returned expressions.
    fn body(&mut self) -> Origin {
        let tail = self.block_body(&self.f.body);
        let span = self.f.body.tail.as_ref().map(|e| e.span);
        if let Some(span) = span {
            self.record_return(&tail, span);
        } else if self.f.ret.is_second_class() {
            self.record_return(&tail, self.f.span);
        }
        self.returns.clone()
    }

    /// The origin of a local's storage: a parameter whose type is a view stands for its position in the
    /// signature, whether it is borrowed or passed by value. A `View` local is a binding onto the scrutinee's
    /// storage, so its storage is whatever the binding views.
    fn local_storage(&self, id: LocalId) -> Origin {
        let local = &self.f.locals[id.0];
        match local.kind {
            LocalKind::BorrowedParam => Origin::param_storage(self.param_index(id)),
            // An owned holder can carry caller views, but its *own storage* still dies at return.
            LocalKind::View => self.view_places[id.0].clone().unwrap_or_else(|| Origin::local(id)),
            _ => Origin::local(id),
        }
    }

    /// The parameter position when `e` is `*p` for a `&T` or `&mut T` parameter `p`.
    fn ref_param_referent(&self, e: &tir::Expr) -> Option<usize> {
        let tir::ExprKind::DerefRef(inner) = &e.kind else { return None };
        let tir::ExprKind::Local(id) = &inner.kind else { return None };
        self.f.locals[id.0].ref_param.then(|| self.param_index(*id))
    }

    fn can_store_view(&self, ty: &tir::Ty) -> bool {
        crate::can_store_view(self.defs, ty)
    }

    /// A value of type `ty` that the referent of a `&T` parameter holds: its views are the caller's (RT6).
    fn held_by_param(&self, index: usize, ty: &tir::Ty) -> Origin {
        let held = Origin::param(index);
        if self.can_store_view(ty) { held.exclusive() } else { held }
    }

    fn param_index(&self, id: LocalId) -> usize {
        // The extra index represents the closure environment. Retain its caller-owned storage behavior for
        // tracking stores, but never confuse it with explicit input 0 (especially for a capturing closure).
        self.f
            .params
            .iter()
            .position(|p| *p == id)
            .unwrap_or_else(|| if self.closure && self.f.ret.is_second_class() { self.f.params.len() } else { 0 })
    }

    /// The origin of a local's value: a view binding stands for the storage it views. The value of a second-class
    /// parameter is the views it holds, which reach the caller's storage through the parameter (RT6).
    fn local_value(&self, id: LocalId) -> Origin {
        match &self.bindings[id.0] {
            Some(origin) => origin.clone(),
            None => {
                let local = &self.f.locals[id.0];
                let param = matches!(local.kind, LocalKind::BorrowedParam | LocalKind::OwnParam);
                // A `&T` parameter holds the address of the caller's place, not a view the caller
                // holds, so what it points at is the parameter's own storage (BP14).
                let value = if local.ref_param {
                    Origin::param_storage(self.param_index(id))
                } else if param && local.ty.is_second_class() {
                    Origin::param(self.param_index(id))
                } else {
                    self.local_storage(id)
                };
                if param && self.can_store_view(&local.ty) { value.exclusive() } else { value }
            }
        }
    }

    fn record_return(&mut self, origin: &Origin, span: Span) {
        self.returns.join(origin);
        let capture = self.closure && origin.params.iter().any(|&i| i >= self.f.params.len());
        if !self.f.ret.is_second_class() || !(origin.escapes() || capture) {
            return;
        }
        let notes: Vec<(Span, String)> = origin
            .locals
            .iter()
            .filter_map(|id| {
                let local = self.f.locals.get(*id)?;
                (local.span.lo < local.span.hi)
                    .then(|| (local.span, format!("`{}` is dropped when the function returns", local.name)))
            })
            .collect();
        let temporary = origin.temp;
        if let Some(diags) = self.report.as_deref_mut() {
            let (code, message) = if self.closure {
                (
                    Code::CLOSURE_ESCAPES,
                    "a closure may return a view only of an explicit borrowed input or static data, not its locals, owned arguments or captured values",
                )
            } else {
                (
                    Code::RETURN_LOCAL_ORIGIN,
                    "this view borrows from a local or an owned parameter, which does not live past the return",
                )
            };
            let error = diags.error(code, span, message);
            if capture {
                error.label(span, "returns a view derived from the closure environment");
            } else {
                error.label(span, "returns a view that borrows from local data");
            }
            for (span, message) in notes {
                error.label(span, message);
            }
            error.note_without_span("spec/memory-rules.md, RT5: return an owned value (`String`, `List<T>`, ...) or borrow from a view parameter");
            if temporary {
                error.note_without_span(
                    "the value comes from a temporary, which is dropped at the end of its statement",
                );
            }
            error.help(crate::moves::TRACE_HELP);
        }
    }

    /// Whether `source` lives at least as long as a binding in `target_block`: it is declared in the same block,
    /// or in one that encloses it.
    fn outlives(&self, source: LocalId, target_block: usize) -> bool {
        let Some(declared) = self.local_block[source.0] else {
            // A borrowed parameter lives for the whole call, and a synthetic local with no recorded block
            // (a loop binding the analysis introduced) is treated the same way.
            return true;
        };
        let mut block = Some(target_block);
        while let Some(b) = block {
            if b == declared {
                return true;
            }
            block = self.block_parent[b];
        }
        false
    }

    /// Enforces RT5 on a value of a second-class type stored in a binding of `target_block`.
    fn check_stored_view(&mut self, origin: &Origin, target_block: usize, allow_temp: bool, span: Span) {
        let local_dies_early = origin.locals.iter().any(|id| !self.outlives(LocalId(*id), target_block));
        let temporary_dies_early = origin.temp && !allow_temp;
        if !local_dies_early && !temporary_dies_early {
            return;
        }
        let notes: Vec<(Span, String)> = origin
            .locals
            .iter()
            .filter_map(|id| {
                let local = self.f.locals.get(*id)?;
                (local.span.lo < local.span.hi && !self.outlives(LocalId(*id), target_block)).then(|| {
                    (
                        local.span,
                        format!("`{}` is declared in an inner block and dropped before the binding", local.name),
                    )
                })
            })
            .collect();
        let from_temporary = temporary_dies_early;
        if let Some(diags) = self.report.as_deref_mut() {
            let error = diags.error(
                Code::VIEW_OUTLIVES_SOURCE,
                span,
                if local_dies_early {
                    "this view borrows from a local of an inner block, which does not live as long as the binding"
                } else {
                    "this view borrows from a temporary, which is dropped at the end of this statement"
                },
            );
            error.label(span, "view outlives its source");
            for (span, message) in notes {
                error.label(span, message);
            }
            error.note_without_span("spec/memory-rules.md, RT5: a view cannot outlive the value it borrows from");
            if from_temporary {
                error.note_without_span("the source is a temporary, dropped at the end of the statement that made it");
            }
            error.help(crate::moves::TRACE_HELP);
        }
    }

    /// Write to the owner, not to the local containing the address used to reach it. Sources
    /// written through a caller-provided place must survive the *call*, not just this block.
    fn store(&mut self, place: &tir::Expr, origin: &Origin, span: Span, replacing: bool) {
        let origin = &self.kept_by_caller(place, origin);
        // A projection of owned storage belongs to its local. An out parameter, proxy pattern
        // binding or reference dereference instead designates another owner's storage.
        let owner = match tir::place::place_root(place) {
            Some(id)
                if !tir::place::through_view(place)
                    && self.f.locals[id.0].kind != LocalKind::View
                    && !(self.f.locals[id.0].kind == LocalKind::BorrowedParam && self.f.locals[id.0].by_ref) =>
            {
                Origin::local(id)
            }
            _ => self.place_origin(place),
        };
        let mut owner = owner;
        // What the place holds can lead further: a `&mut` in a field, or the captures of a closure. An assignment to
        // the place replaces it instead of storing through it.
        if !replacing {
            if matches!(place.kind, tir::ExprKind::Closure { .. }) {
                owner = Origin::default();
            }
            if self.can_store_view(&place.ty) {
                owner.join(&self.expr(place).stored_in());
            }
        }
        let external = !owner.params.is_empty() || owner.static_storage;
        self.store_at(
            &owner,
            origin,
            external,
            span,
            (replacing && self.conditional_depth == 0 && self.loops.is_empty()).then_some(&place.kind),
        );
    }

    fn store_at(
        &mut self,
        owner: &Origin,
        origin: &Origin,
        external: bool,
        span: Span,
        replacing: Option<&tir::ExprKind>,
    ) {
        use tir::ExprKind as K;
        for &dest in &owner.locals {
            let target = self.local_block[dest].unwrap_or(self.current_block);
            self.check_stored_view(origin, target, false, span);
            // Locals in one block are destroyed in reverse declaration order. A holder
            // declared first must not observe a later owner's dead storage from user Drop.
            if self.observed_drops.get(dest) == Some(&true)
                && let Some(&source) =
                    origin.locals.iter().find(|&&source| source > dest && self.local_block[source] == Some(target))
                && let Some(diags) = self.report.as_deref_mut()
            {
                let owner = &self.f.locals[source];
                diags
                    .error(
                        Code::VIEW_OUTLIVES_SOURCE,
                        span,
                        "the owner is dropped before this holder's destructor can read the stored view",
                    )
                    .label(owner.span, format!("declare `{}` before the holder so it drops afterwards", owner.name));
            }
            if matches!(replacing, Some(K::Local(id)) if id.0 == dest) {
                self.bindings[dest] = Some(origin.clone());
            } else {
                self.bindings[dest].get_or_insert_with(Origin::default).join(origin);
            }
        }
        // Local/temporary data cannot be written to a caller's or static slot. A source
        // already provided by the caller is permitted: its origin travels in the signature.
        if external
            && (origin.escapes() || owner.static_storage && !origin.params.is_empty())
            && let Some(diags) = self.report.as_deref_mut()
        {
            diags.error(Code::VIEW_OUTLIVES_SOURCE, span, "a view of local or temporary storage cannot be written through an out parameter or into static storage")
                .note_without_span("spec/memory-rules.md, RT5: a view stored for a caller must survive this call");
        }
        for &dest in &owner.params {
            for &source in &origin.params {
                self.stores.insert((dest, source, origin.direct.contains(&source)));
            }
        }
    }

    /// The parameter `callback` is, when it is one that keeps the views it is given.
    fn forwarded_callback(&self, callback: &tir::Expr) -> Option<usize> {
        if !keeps_views(&callback.ty) {
            return None;
        }
        // The parameter itself, or a local made from it: `let mut f = f`, or a closure around the caller's callback.
        let param = |local: LocalId| {
            self.f.params.iter().position(|&id| id == local).or_else(|| {
                let made_from = &self.bindings[local.0].as_ref()?.params;
                made_from
                    .iter()
                    .copied()
                    .find(|&p| self.f.params.get(p).is_some_and(|id| keeps_views(&self.f.locals[id.0].ty)))
            })
        };
        match &callback.kind {
            // CL12 passes a view of the same capture record. Forward the retention effect
            // to the original callback just as when passing it through an ordinary reference.
            tir::ExprKind::Ref { place, .. } | tir::ExprKind::ClosureView(place) => self.forwarded_callback(place),
            // A closure written around the caller's callback (`List.sort_by_key`) keeps what that one keeps.
            tir::ExprKind::Closure { captures, .. } => {
                captures.iter().filter(|c| keeps_views(&c.ty)).find_map(|c| param(c.local))
            }
            _ => param(tir::place::place_root(callback)?),
        }
    }

    /// What a store into `place` leaves to check here. When the place is a callback from the caller that keeps a view of
    /// this function's own storage, the mistake is in the closure, which only the caller can point at: the summary
    /// records it (RF5c), and the rest of the origin is stored as usual.
    fn kept_by_caller<'o>(&mut self, place: &tir::Expr, origin: &'o Origin) -> std::borrow::Cow<'o, Origin> {
        match self.forwarded_callback(place).filter(|_| origin.escapes()) {
            Some(param) => {
                self.stores.insert((param, param, true));
                std::borrow::Cow::Owned(Origin { temp: false, locals: BTreeSet::new(), ..origin.clone() })
            }
            None => std::borrow::Cow::Borrowed(origin),
        }
    }

    /// Reports a closure that keeps a view it may not (RF5c), at the closure.
    fn kept_view(&mut self, callback: Span, source: Option<Span>) {
        let Some(diags) = self.report.as_deref_mut() else { return };
        let error = diags.error(
            Code::VIEW_OUTLIVES_SOURCE,
            callback,
            "this closure keeps a view that is only valid while it runs",
        );
        error.label(callback, "stores its argument in a captured variable");
        match source {
            Some(source) => {
                error.label(source, "the call may change or drop what the view points to");
                error.note_without_span(
                    "spec/memory-rules.md, RF5c: a callback cannot keep a view of storage its caller holds exclusively",
                );
            }
            None => {
                error.note_without_span(
                    "spec/memory-rules.md, RF5c: a callback cannot keep a view of a local of the function that calls it",
                );
            }
        }
        error.help("keep an owned copy (`to_string()`, `clone()`), or collect the views from `iter()` first");
    }

    /// RF5c: a callback that keeps the views it is given cannot get one of storage the callee holds exclusively. The
    /// callee may drop or move that storage as soon as the callback returns (`List.retain`), and only it sees that.
    fn check_kept_argument(&mut self, callback: &tir::Expr, source: &tir::Expr, origin: &Origin) {
        if !keeps_views(&callback.ty) {
            return;
        }
        // A callback this function got from its caller, called with a view of what the caller lent exclusively, is
        // the same mistake one call further out, and is reported where the closure is written. A view of a local is
        // recorded by the store itself.
        let forwarded = self.forwarded_callback(callback).is_some();
        let sig_exclusive = |p: &usize| {
            self.f.params.get(*p).is_some_and(|id| {
                let local = &self.f.locals[id.0];
                matches!(local.ty, tir::Ty::Ref { mutable: true, .. }) || local.by_ref && local.mutable
            })
        };
        if forwarded && (origin.escapes() || !origin.direct.is_empty() && origin.direct.iter().all(sig_exclusive)) {
            return;
        }
        self.kept_view(callback.span, Some(source.span));
    }

    fn set_binding(
        &mut self,
        id: LocalId,
        mode: BindMode,
        value: &Origin,
        place: &Origin,
        allow_temp: bool,
        span: Span,
    ) {
        self.local_block[id.0] = Some(self.current_block);
        let local = &self.f.locals[id.0];
        let ty = &local.ty;
        // The `match` scrutinee local lives only until the end of the statement that evaluates the match, so a
        // view of a temporary in it is valid (RT5's arm-binding exception).
        let allow_temp = allow_temp || local.kind == LocalKind::Scrutinee;
        // A view binding, or any value of a view type, borrows from the same storage as the scrutinee.
        let place = place.in_pattern_scope(id, allow_temp);
        let value = value.in_pattern_scope(id, allow_temp);
        let origin = if mode == BindMode::View && local.kind == LocalKind::View {
            self.view_places[id.0] = Some(place.as_ref().clone());
            if ty.is_second_class() {
                if place != value {
                    self.check_stored_view(&place, self.current_block, allow_temp, span);
                }
                value.as_ref()
            } else {
                place.as_ref()
            }
        } else {
            // Generated locals can hold an actual reference *value*, not a proxy
            // to a slot (e.g. formatting the same field more than once).
            value.as_ref()
        };
        if mode == BindMode::View || ty.is_second_class() {
            self.check_stored_view(origin, self.current_block, allow_temp, span);
            self.bindings[id.0] = Some(origin.clone());
        } else if matches!(ty, tir::Ty::CPtr(_)) {
            // Merely storing a raw pointer is not a checked borrow. Recover the known input
            // origin if a later unsafe primitive moves a *safe view* out of that pointer.
            self.bindings[id.0] = Some(origin.clone());
        }
    }

    fn bind_pattern(
        &mut self,
        pat: &Pat,
        ty: Option<&tir::Ty>,
        origin: &Origin,
        place: &Origin,
        allow_temp: bool,
        span: Span,
    ) {
        match pat {
            Pat::Wild | Pat::Bool(_) | Pat::Int(_) | Pat::Char(_) | Pat::Str(_) | Pat::Range(..) => {}
            Pat::Binding(id, mode) => self.set_binding(*id, *mode, origin, place, allow_temp, span),
            Pat::At(id, mode, inner) => {
                self.set_binding(*id, *mode, origin, place, allow_temp, span);
                self.bind_pattern(inner, ty, origin, place, allow_temp, span);
            }
            Pat::Or(alts) => {
                for alt in alts {
                    self.bind_pattern(alt, ty, origin, place, allow_temp, span);
                }
            }
            Pat::Product(subs) | Pat::Variant(_, subs) => {
                for (i, sub) in subs.iter().enumerate() {
                    let child = match ty {
                        Some(tir::Ty::Tuple(ts)) => ts.get(i),
                        Some(tir::Ty::Struct(a)) => self.defs.structs[a.id].fields.get(i).map(|field| &field.ty),
                        Some(tir::Ty::Enum(a)) => match pat {
                            Pat::Variant(variant, _) => self.defs.enums[a.id]
                                .variants
                                .get(*variant)
                                .and_then(|v| v.fields.get(i))
                                .map(|field| &field.ty),
                            _ => None,
                        },
                        _ => None,
                    };
                    self.bind_pattern(sub, child, origin, place, allow_temp, span);
                }
            }
            Pat::Slice { prefix, rest, suffix } => {
                // A fixed array stores its elements in place; a slice descriptor points at them
                // somewhere else. Returning a view of one of those elements borrows the backing
                // storage, not the current function's pointer/length parameter slot.
                let element = match ty {
                    Some(tir::Ty::Slice(t) | tir::Ty::Array(t, _)) => Some(t.as_ref()),
                    _ => None,
                };
                let slice = matches!(ty, Some(tir::Ty::Slice(_)))
                    || matches!(rest.as_deref(),
                    Some(Pat::Binding(id, _)) if matches!(self.f.locals[id.0].ty, tir::Ty::Slice(_)));
                let elements_place = if slice { origin } else { place };
                for sub in prefix.iter().chain(suffix) {
                    self.bind_pattern(sub, element, origin, elements_place, allow_temp, span);
                }
                if let Some(Pat::Binding(id, mode)) = rest.as_deref() {
                    // A slice rest is a newly assembled descriptor even when the data it points
                    // to belongs to the caller. Returning the slice is fine; returning &rest is not.
                    if slice {
                        self.set_binding(*id, *mode, origin, &Origin::local(*id), allow_temp, span);
                    } else {
                        self.set_binding(*id, *mode, origin, place, allow_temp, span);
                    }
                }
            }
        }
    }

    /// Opens a loop for the origin of its `break` values, with the label the enclosing `Labeled` gave it.
    fn open_loop(&mut self) {
        self.loops.push(LoopOrigin { label: self.pending_label.take(), origin: Origin::default() });
    }

    /// Compute loop-carried origins at the backedge. Each outer binding acquires only
    /// members of a finite set of parameter/local origins. Bindings declared afresh in
    /// an iteration never flow into the following one. Diagnostics are emitted once
    /// against the converged entry state, not once per iteration of the analysis.
    fn repeat_origins(&mut self, mut step: impl FnMut(&mut Self)) {
        let outer: Vec<_> = (0..self.bindings.len())
            .filter(|&i| {
                (self.f.locals[i].ty.is_second_class() || matches!(self.f.locals[i].ty, tir::Ty::CPtr(_)))
                    && (self.outlives(LocalId(i), self.current_block) && self.local_block[i].is_some()
                        || self.f.params.contains(&LocalId(i)))
            })
            .collect();
        if outer.is_empty() {
            step(self);
            return;
        }
        let report = self.report.take();
        let base = self.block_parent.len();
        let local_blocks = self.local_block.clone();
        let mut entry: Vec<_> = outer.iter().map(|&i| self.bindings[i].clone()).collect();
        loop {
            self.local_block.clone_from(&local_blocks);
            self.block_parent.truncate(base);
            step(self);
            let mut changed = false;
            for (p, &i) in outer.iter().enumerate() {
                if let Some(new) = &self.bindings[i] {
                    let before = entry[p].clone();
                    entry[p].get_or_insert_with(Origin::default).join(new);
                    changed |= before != entry[p];
                }
                self.bindings[i].clone_from(&entry[p]);
            }
            if !changed {
                break;
            }
        }
        if report.is_some() {
            self.report = report;
            self.local_block = local_blocks;
            self.block_parent.truncate(base);
            step(self);
        }
    }

    /// Analyzes a block in a new scope.
    fn block(&mut self, b: &tir::Block) -> Origin {
        let parent = self.current_block;
        let id = self.block_parent.len();
        self.block_parent.push(Some(parent));
        self.current_block = id;
        let origin = self.block_body(b);
        self.current_block = parent;
        origin
    }

    /// Analyzes a block's statements and value in the current scope.
    fn block_body(&mut self, b: &tir::Block) -> Origin {
        for stmt in &b.stmts {
            match stmt {
                tir::Stmt::Let(pat, init, else_block) => {
                    let (origin, place) = if pattern_borrows_place(pat) {
                        self.pattern_value_and_place(init)
                    } else {
                        (self.expr(init), Origin::default())
                    };
                    if let Some(else_block) = else_block {
                        self.block(else_block);
                    }
                    // The binding outlives this statement, so a temporary source is too short-lived (RT5);
                    // the binding dies with the block, so a local of an inner block is fine.
                    self.bind_pattern(pat, Some(&init.ty), &origin, &place, false, init.span);
                }
                tir::Stmt::Expr(e) => {
                    self.expr(e);
                }
            }
        }
        match &b.tail {
            Some(tail) => self.expr(tail),
            None => Origin::default(),
        }
    }

    /// The origin of the storage a place expression names. A reference to a local borrows the local's slot, not
    /// whatever view that local holds, so this is separate from the value's origin.
    fn place_origin(&mut self, e: &tir::Expr) -> Origin {
        use tir::ExprKind as K;
        match &e.kind {
            K::Local(id) if matches!(e.ty, tir::Ty::CPtr(_)) => {
                self.bindings[id.0].clone().unwrap_or_else(|| self.local_storage(*id))
            }
            K::Local(id) => self.local_storage(*id),
            // A static is storage that lives for the whole program, so a view of it is static data (RT4).
            K::Static(_) => Origin { static_storage: true, ..Origin::default() },
            // A field of a referent is the referent's storage, which the reference views.
            K::Field(base, _) if matches!(base.ty, tir::Ty::Ref { .. }) => self.expr(base),
            K::Field(base, _) => self.place_origin(base),
            // Indexing a slice looks through to whatever the slice views; indexing an array or a list names the
            // collection's own storage.
            K::Index(base, index) => {
                self.expr(index);
                if matches!(base.ty, tir::Ty::Slice(_)) { self.expr(base) } else { self.place_origin(base) }
            }
            // A `Heap` owns its pointee; a reference points at someone else's storage.
            K::Deref(base) => self.place_origin(base),
            // A raw pointer's pointee belongs to no local. A view of it derives from the storage that holds the
            // pointer, so a method of a handle type (`self.ptr`) can return a view that lives as long as the
            // handle is borrowed; `unsafe` is the promise that the pointee lives that long. A pointer held in a
            // local or a temporary gives a local or temporary origin, which cannot be returned (RT2).
            K::PtrDeref(base) => self.place_origin(base),
            // An element offset of a raw pointer points into the same allocation, so it keeps the pointer's origin.
            K::Binary(tir::BinOp::Add | tir::BinOp::Sub, base, offset) if matches!(base.ty, tir::Ty::CPtr(_)) => {
                self.expr(offset);
                self.place_origin(base)
            }
            K::DerefRef(base) => self.expr(base),
            _ => {
                self.expr(e);
                Origin::temp()
            }
        }
    }

    /// Compute both facts needed by pattern proxies in one evaluation. E.g. matching
    /// `*p : Mixed { label: str, text: String }` reads the held `label` *through* p
    /// but taking a view of `text` borrows p's own storage. Do not visit an effectful
    /// scrutinee twice merely to obtain the two facts.
    fn pattern_value_and_place(&mut self, e: &tir::Expr) -> (Origin, Origin) {
        use tir::ExprKind as K;
        match &e.kind {
            K::Local(id) => (self.expr(e), self.local_storage(*id)),
            K::Static(_) => (Origin::default(), Origin { static_storage: true, ..Origin::default() }),
            K::DerefRef(base) => {
                let place = self.expr(base);
                let payload = if e.ty.is_second_class() {
                    self.ref_param_referent(e).map(|p| self.held_by_param(p, &e.ty)).unwrap_or_else(|| place.clone())
                } else {
                    Origin::default()
                };
                (payload, place)
            }
            K::Field(base, _) => {
                let (value, owner) = self.pattern_value_and_place(base);
                let place = if matches!(base.ty, tir::Ty::Ref { .. }) { value.clone() } else { owner };
                let payload = if e.ty.is_second_class() {
                    self.ref_param_referent(base).map(|p| self.held_by_param(p, &e.ty)).unwrap_or(value)
                } else {
                    Origin::default()
                };
                (payload, place)
            }
            K::Index(base, idx) => {
                self.expr(idx);
                let (value, owner) = self.pattern_value_and_place(base);
                let place = if matches!(base.ty, tir::Ty::Slice(_)) { value.clone() } else { owner };
                (value, place)
            }
            K::Deref(base) => self.pattern_value_and_place(base),
            K::PtrDeref(base) => (Origin::temp(), self.place_origin(base)),
            _ => (self.expr(e), Origin::temp()),
        }
    }

    /// The origin of the storage an argument hands to a call. A value of a second-class type carries a view, so
    /// its own origin is what matters; a `View` binding stands for the storage it views. Any other argument's
    /// storage belongs to the argument's place or temporary.
    fn argument_storage(&mut self, e: &tir::Expr) -> Origin {
        if e.ty.is_second_class() { self.expr(e) } else { self.place_origin(e) }
    }

    fn expr(&mut self, e: &tir::Expr) -> Origin {
        let origin = self.expr_origin(e);
        // An expression that never produces a value (a call to `panic`) hands out no view.
        if e.ty == tir::Ty::Never { Origin::default() } else { origin }
    }

    fn expr_origin(&mut self, e: &tir::Expr) -> Origin {
        use tir::ExprKind as K;
        match &e.kind {
            K::CFunction { .. }
            | K::Unit
            | K::Bool(_)
            | K::Int(_)
            | K::Float(_)
            | K::Char(_)
            | K::Str(_)
            | K::Bytes(_)
            | K::Const(_)
            | K::Static(_)
            | K::LayoutOf { .. } => Origin::default(),
            // A plain value carries no view, even when its storage is a parameter's.
            K::Local(id) => {
                if e.ty.is_second_class() || matches!(e.ty, tir::Ty::CPtr(_)) {
                    self.local_value(*id)
                } else {
                    Origin::default()
                }
            }
            // A view a `&T` parameter's referent holds (`self.source` of `&mut self`) is read through the parameter, as a
            // second-class parameter's own views are (RT6): the referent holds it, the parameter's storage does not.
            K::Field(base, _) if e.ty.is_second_class() && self.ref_param_referent(base).is_some() => {
                self.held_by_param(self.ref_param_referent(base).unwrap_or_default(), &e.ty)
            }
            // The referent of a `&T` parameter, as a value that holds views (`*self` of `&mut self` on an iterator
            // over a slice, passed on to `self.next()`): its views are the caller's, so it is reached through the
            // parameter (RT6). Its place, which `&self.pos` borrows, is still the parameter's storage (`place_origin`).
            K::DerefRef(_) if e.ty.is_second_class() && self.ref_param_referent(e).is_some() => {
                self.held_by_param(self.ref_param_referent(e).unwrap_or_default(), &e.ty)
            }
            // A field, an element, a pointee, or a referent derives from the storage of its base.
            K::Field(base, _) | K::DerefRef(base) => self.expr(base),
            // A `Heap` owns its pointee, so a view of it derives from the heap's own storage.
            K::Deref(base) => {
                if base.ty.is_second_class() {
                    self.expr(base)
                } else {
                    self.place_origin(base)
                }
            }
            K::PtrDeref(base) => {
                self.expr(base);
                Origin::temp()
            }
            K::Index(base, index) => {
                self.expr(index);
                self.expr(base)
            }
            K::Ref { place, mutable } | K::AnyView { place, mutable, .. } => {
                let origin = self.place_origin(place);
                // Through a view the origin already says which part is reached exclusively.
                let known = tir::place::through_view(place) && origin.stores != Stores::default();
                if *mutable && !known { origin.exclusive() } else { origin }
            }
            K::Slice { base, lo, hi, .. } => {
                self.expr(lo);
                self.expr(hi);
                // Slicing a `String` views the string's own storage; slicing a view looks through it.
                if is_view(&base.ty) { self.expr(base) } else { self.place_origin(base) }
            }
            // A `str` view of a `String` views the string's storage: the string's own place when it is owned,
            // or whatever a view of a string already views.
            K::StringAsStr(inner) => {
                if inner.ty.is_second_class() {
                    self.expr(inner)
                } else {
                    self.place_origin(inner)
                }
            }
            // A compile-time condition is a `bool`: it carries no view.
            K::ConstCond(inner) | K::ConstAssert { cond: inner, .. } => {
                self.expr(inner);
                Origin::default()
            }
            // A borrowing downcast is a part of the box its operand borrows, and a view of a closure is the closure
            // its operand borrows.
            K::AnyDowncastRef { value, .. } | K::ClosureView(value) => self.expr(value),
            // A box, a type test, and a downcast are owned values; they carry no view out of the value.
            K::BoxAny { value, .. }
            | K::AnyIs { value, .. }
            | K::AnyDowncast { value, .. }
            | K::AnyUpcast { value, .. } => {
                self.expr(value);
                Origin::default()
            }
            // A dynamic call's result is an owned type (object safety), so it derives from no argument.
            K::AnyCall { recv, params, args, .. } => {
                self.expr(recv);
                let mut sources = Vec::with_capacity(args.len());
                for (i, a) in args.iter().enumerate() {
                    let public = params.get(i);
                    let direct = public.is_some_and(|p| p.by_ref && !p.own && !a.ty.is_second_class());
                    let value = if direct { self.place_origin(a) } else { self.expr(a) };
                    sources.push((value, a.ty.is_second_class() || direct));
                }
                // The concrete vtable entry isn't known here. Any mutable view-bearing
                // out parameter may retain a compatible borrowed argument (RF5a).
                for (i, dest) in args.iter().enumerate() {
                    if params.get(i).is_some_and(|p| p.exclusive && p.ty.is_second_class())
                        || self.can_store_view(&dest.ty)
                    {
                        for (j, (o, possible)) in sources.iter().enumerate() {
                            if i != j && *possible {
                                if params.get(j).is_some_and(|p| p.exclusive && !p.own) {
                                    self.check_kept_argument(dest, &args[j], o);
                                }
                                self.store(dest, o, args[j].span, false);
                            }
                        }
                    }
                }
                Origin::default()
            }
            K::ArrayRepeat(inner, _) | K::Unary(_, inner) | K::Cast(inner) => self.expr(inner),
            K::Array(elems) | K::Tuple(elems) => {
                let mut origin = Origin::default();
                for x in elems {
                    if x.ty.is_second_class() {
                        origin.join(&self.expr(x));
                    } else {
                        self.expr(x);
                    }
                }
                origin
            }
            // A closure derives from what its captures derive from: a borrowed capture from the captured
            // place's storage, a moved capture from the value that moved in (CL3, CL4).
            K::Closure { captures, .. } => {
                let mut origin = Origin::default();
                for c in captures {
                    match c.mode {
                        tir::CaptureMode::Move | tir::CaptureMode::MoveMut => origin.join(&self.local_value(c.local)),
                        tir::CaptureMode::Borrow => origin.join(&self.local_storage(c.local)),
                        tir::CaptureMode::BorrowMut => {
                            origin.join(&self.local_storage(c.local).exclusive());
                            origin.join_stores(&self.local_value(c.local));
                        }
                    }
                }
                origin
            }
            // CL6: a closure may return only input-derived views (or a static/empty view).
            // Across erasure and generic inference conservatively join every view-carrying input.
            K::ClosureCall { callee, args, kind } => {
                let environment = self.expr(callee);
                let values: Vec<_> = args.iter().map(|a| self.expr(a)).collect();
                for (i, source) in args.iter().enumerate() {
                    if !source.ty.is_second_class() {
                        continue;
                    }
                    // A borrowed, mutable environment can retain a value in a captured
                    // caller slot. Never attach the source just to the closure's temporary.
                    if *kind != tir::FnKind::Fn && callee.ty.closure_retains_views() {
                        let owner = environment.stored_in();
                        let kept = self.kept_by_caller(callee, &values[i]);
                        self.store_at(&owner, &kept, !owner.params.is_empty(), source.span, None);
                    }
                    // A closure can also store through one of its explicit reference parameters.
                    for (j, dest) in args.iter().enumerate() {
                        if i != j && self.can_store_view(&dest.ty) {
                            let mut owner = values[j].stored_in();
                            owner.static_storage = values[j].static_storage;
                            let external = !owner.params.is_empty() || owner.static_storage;
                            self.store_at(&owner, &values[i], external, source.span, None);
                        }
                    }
                }
                if e.ty.is_second_class() {
                    let mut result = Origin::default();
                    for (i, a) in args.iter().enumerate() {
                        if a.ty.is_second_class() {
                            result.join(&values[i]);
                        }
                    }
                    result
                } else {
                    Origin::temp()
                }
            }
            K::Struct(fields) | K::Variant(_, fields) => {
                let mut origin = Origin::default();
                for (_, x) in fields {
                    // Only a field that carries a view contributes an origin; an owned field that happens to
                    // name a parameter (`TakeIter { remaining: count }`) must not (RT2).
                    if x.ty.is_second_class() {
                        origin.join(&self.expr(x));
                    } else {
                        self.expr(x);
                    }
                }
                origin
            }
            // A C function returns a scalar or a raw pointer, never a view of Carrot storage.
            K::ExternCall(_, args) => {
                for arg in args {
                    self.expr(arg);
                }
                Origin::temp()
            }
            K::Call(f, args, _) => {
                let sig = &self.sigs[f.0];
                // A returning borrow and a view stored for a caller are independent routes.
                // An adapter may copy views held by its iterator into another field of itself
                // and still return a scalar. Its caller does not borrow the iterator's own slot.
                let mut result = Origin::default();
                let mut carried = Vec::with_capacity(args.len());
                for (i, arg) in args.iter().enumerate() {
                    let returned = sig.ret.is_second_class() && sig.ret_origins.contains(&i);
                    if returned
                        && !sig.ret_through
                        && arg.ty.is_second_class()
                        && !is_view(&arg.ty)
                        && sig.params.get(i).is_some_and(|p| !p.own)
                    {
                        // A returned view can also reach the borrowed parameter's own storage (RT6).
                        // Do not mix that extra place into the value a through-store propagates.
                        result.join(&self.place_origin(arg));
                    }
                    let value = self.argument_storage(arg);
                    if returned {
                        result.join(&value);
                        // `xs.iter_mut()` reaches its receiver exclusively.
                        if sig.params.get(i).is_some_and(|p| p.exclusive && !p.own) && self.can_store_view(&sig.ret) {
                            result.join_stores(&self.place_origin(arg).exclusive());
                        }
                    }
                    carried.push(value);
                }
                for &(dest, source, direct) in &sig.view_stores {
                    // The callee gives this callback views of its own storage.
                    if dest == source && direct && args.get(dest).is_some_and(|a| keeps_views(&a.ty)) {
                        match self.forwarded_callback(&args[dest]) {
                            Some(param) => {
                                self.stores.insert((param, param, true));
                            }
                            None => self.kept_view(args[dest].span, None),
                        }
                        continue;
                    }
                    let (Some(place), Some(arg)) = (args.get(dest), args.get(source)) else { continue };
                    if direct {
                        let origin = self.place_origin(arg);
                        if sig.params.get(source).is_some_and(|p| p.exclusive && !p.own) {
                            self.check_kept_argument(place, arg, &origin);
                        }
                        self.store(place, &origin, arg.span, false);
                    } else {
                        self.store(place, &carried[source], arg.span, false);
                    }
                }
                if sig.ret.is_second_class() { result } else { Origin::temp() }
            }
            K::Builtin(b, args) => {
                let mut origins = Vec::with_capacity(args.len());
                for arg in args {
                    origins.push(self.expr(arg));
                }
                match b {
                    tir::Builtin::Swap if args[0].ty.is_second_class() => {
                        self.store(&args[0], &origins[1], args[1].span, false);
                        self.store(&args[1], &origins[0], args[0].span, false);
                    }
                    tir::Builtin::Replace if args[1].ty.is_second_class() => {
                        self.store(&args[0], &origins[1], args[1].span, false);
                    }
                    // A safe abstraction such as List.push uses an unsafe write to owned
                    // backing storage. Preserve parameter-to-parameter flow at that boundary.
                    tir::Builtin::RawWrite if args[1].ty.is_second_class() => {
                        let owner = self.place_origin(&args[0]);
                        if !owner.params.is_empty() {
                            self.store_at(&owner, &origins[1], true, args[1].span, None);
                        }
                    }
                    _ => {}
                }
                match b {
                    // The old value comes out of the place, so a view result derives from it.
                    tir::Builtin::Replace => origins.into_iter().next().unwrap_or_default(),
                    // The text views the bytes it was made from.
                    tir::Builtin::ViewAsText => origins.into_iter().next().unwrap_or_default(),
                    // The view derives from the storage that holds the pointer, like a dereference of it.
                    tir::Builtin::SliceRaw => self.place_origin(&args[0]),
                    // An empty container owns its (empty) buffer; storing it borrows nothing. The same holds for
                    // a container with a stored allocator.
                    // A value read out of raw memory is whatever was stored there; unsafe code answers for it.
                    tir::Builtin::RawRead if e.ty.is_second_class() => {
                        // Reading a retained view out of raw backing storage (e.g. List.pop)
                        // does not magically make it static. Carry the input buffer’s origins.
                        let mut origin = self.place_origin(&args[0]);
                        origin.direct.clear();
                        origin
                    }
                    tir::Builtin::RawRead => Origin::default(),
                    tir::Builtin::HeapNew | tir::Builtin::HeapNewIn => origins.pop().unwrap_or_default(),
                    // The names of the target and the profile are static strings, like a literal.
                    tir::Builtin::TargetOs
                    | tir::Builtin::TargetArch
                    | tir::Builtin::BuildProfile
                    | tir::Builtin::PackageVersion => Origin::default(),
                    tir::Builtin::ListNew | tir::Builtin::MapNew | tir::Builtin::ListNewIn | tir::Builtin::MapNewIn => {
                        Origin::default()
                    }
                    _ => Origin::temp(),
                }
            }
            K::Method(m, args) => {
                // A method whose result is a view of its receiver hands out the receiver's storage, whether the
                // receiver is itself a view (`[T]`) or an owned container (`String`, `List`, a map).
                let receiver_view = matches!(
                    m,
                    tir::Method::AsStr
                        | tir::Method::AsSlice
                        | tir::Method::Clone
                        | tir::Method::ListLast
                        | tir::Method::ListFirst
                        | tir::Method::ListFirstMut
                        | tir::Method::ListLastMut
                        | tir::Method::ListGet
                        | tir::Method::ListGetMut
                        | tir::Method::SliceGet
                        | tir::Method::SliceGetRange
                        | tir::Method::SliceLast
                        | tir::Method::MapGet
                        | tir::Method::MapGetMut
                        | tir::Method::MapGetOrInsert
                        | tir::Method::MapGetOr
                        | tir::Method::AsBytes
                        | tir::Method::Iter
                        | tir::Method::IterMut
                        | tir::Method::IterNext
                        | tir::Method::IterNextBack
                );
                let mut origins = Vec::with_capacity(args.len());
                for (i, arg) in args.iter().enumerate() {
                    origins.push(if i == 0 && receiver_view {
                        let mut o = self.argument_storage(arg);
                        // A slice or reference into a locally owned container cannot escape even if
                        // its *elements* already contain a static or caller-provided view.
                        if arg.ty.is_second_class()
                            && !is_view(&arg.ty)
                            && matches!(
                                m,
                                tir::Method::AsSlice
                                    | tir::Method::ListLast
                                    | tir::Method::ListFirst
                                    | tir::Method::ListFirstMut
                                    | tir::Method::ListLastMut
                                    | tir::Method::ListGet
                                    | tir::Method::ListGetMut
                                    | tir::Method::MapGet
                                    | tir::Method::MapGetMut
                                    | tir::Method::MapGetOrInsert
                                    | tir::Method::MapGetOr
                            )
                        {
                            o.join(&self.place_origin(arg));
                        }
                        o
                    } else {
                        self.expr(arg)
                    });
                }
                if args.first().is_some_and(|a| a.ty.is_second_class()) {
                    for (i, arg) in args.iter().enumerate().skip(1) {
                        if m.stores_argument(i) && arg.ty.is_second_class() {
                            self.store(&args[0], &origins[i], arg.span, false);
                        }
                    }
                }
                match m {
                    // A view of the receiver, or a copy of it.
                    tir::Method::AsStr
                    | tir::Method::AsSlice
                    | tir::Method::Clone
                    | tir::Method::ListLast
                    | tir::Method::ListFirst
                    | tir::Method::ListFirstMut
                    | tir::Method::ListLastMut
                    | tir::Method::ListGet
                    | tir::Method::ListGetMut
                    | tir::Method::SliceGet
                    | tir::Method::SliceGetRange
                    | tir::Method::SliceLast
                    | tir::Method::MapGet
                    | tir::Method::MapGetMut
                    | tir::Method::MapGetOrInsert
                    | tir::Method::MapGetOr
                    | tir::Method::AsBytes
                    // An iterator borrows the collection it walks; the items it yields point into it.
                    | tir::Method::Iter
                    | tir::Method::IterMut
                    | tir::Method::IterNext
                    | tir::Method::IterNextBack
                    | tir::Method::IntoIter | tir::Method::ListPop | tir::Method::ListRemove
                    | tir::Method::ListSwapRemove | tir::Method::ListSplitOff | tir::Method::ListDrain
                    => origins.into_iter().next().unwrap_or_default(),
                    _ => Origin::temp(),
                }
            }
            K::Block(b) => self.block(b),
            K::If(cond, then, other) => {
                self.expr(cond);
                self.conditional_depth += 1;
                let mut origin = self.block(then);
                if let Some(other) = other {
                    origin.join(&self.expr(other));
                }
                self.conditional_depth -= 1;
                origin
            }
            K::Labeled(label, inner) => {
                // The label belongs to the loop node right below it; the loop pushes it and its break values
                // join into that loop's origin.
                let saved = self.pending_label.replace(label.clone());
                let origin = self.expr(inner);
                self.pending_label = saved;
                origin
            }
            K::While(cond, body) => {
                self.open_loop();
                self.repeat_origins(|a| {
                    a.expr(cond);
                    a.block(body);
                });
                self.loops.pop();
                Origin::default()
            }
            K::Loop(body) => {
                self.open_loop();
                self.repeat_origins(|a| {
                    a.block(body);
                });
                let origin = self.loops.pop().expect("opened above").origin;
                // A `loop` gives back the joined origin of its break values; `while` and `for` give `()`.
                origin
            }
            K::Range { lo, hi, .. } => {
                let mut origin = self.expr(lo);
                origin.join(&self.expr(hi));
                origin
            }
            K::ForRangeValue { var, range, body } => {
                self.open_loop();
                self.expr(range);
                let id = self.block_parent.len();
                self.block_parent.push(Some(self.current_block));
                self.current_block = id;
                if let Some(var) = var {
                    self.local_block[var.0] = Some(id);
                }
                self.repeat_origins(|a| {
                    a.block_body(body);
                });
                self.current_block = self.block_parent[id].expect("a nested block has a parent");
                self.loops.pop();
                Origin::default()
            }
            K::ForRange { var, lo, hi, body, .. } => {
                self.open_loop();
                self.expr(lo);
                self.expr(hi);
                let id = self.block_parent.len();
                self.block_parent.push(Some(self.current_block));
                self.current_block = id;
                if let Some(var) = var {
                    // The loop binding lives for one iteration of the body.
                    self.local_block[var.0] = Some(id);
                }
                self.repeat_origins(|a| {
                    a.block_body(body);
                });
                self.current_block = self.block_parent[id].expect("a nested block has a parent");
                self.loops.pop();
                Origin::default()
            }
            K::ForArray { pat, array, body }
            | K::ForSlice { pat, slice: array, body }
            | K::ForMap { pat, map: array, body } => {
                self.open_loop();
                let (origin, storage) = self.pattern_value_and_place(array);
                // Borrowed iteration over a slice reaches the elements it points to, not
                // the local slot holding the slice's pointer/length pair.
                let storage = if matches!(array.ty, tir::Ty::Slice(_)) { &origin } else { &storage };
                let id = self.block_parent.len();
                self.block_parent.push(Some(self.current_block));
                self.current_block = id;
                // The scrutinee's temporaries live until the end of the loop statement, so a view bound by the
                // pattern is valid for the body even when the scrutinee was a temporary.
                let element = match &array.ty {
                    tir::Ty::Slice(t) | tir::Ty::Array(t, _) => Some(t.as_ref()),
                    _ => None,
                };
                self.bind_pattern(pat, element, &origin, storage, true, array.span);
                self.repeat_origins(|a| {
                    a.block_body(body);
                });
                self.current_block = self.block_parent[id].expect("a nested block has a parent");
                self.loops.pop();
                Origin::default()
            }
            K::Match(scrutinee, arms) => {
                // Pattern bindings view sub-places of the scrutinee, so a plain value contributes its storage;
                // a value that is itself a view contributes whatever it views.
                let (origin, place) = if arms.iter().any(|a| pattern_borrows_place(&a.pat)) {
                    self.pattern_value_and_place(scrutinee)
                } else {
                    (self.expr(scrutinee), Origin::default())
                };
                let mut result = Origin::default();
                self.conditional_depth += 1;
                for arm in arms {
                    let parent = self.current_block;
                    let id = self.block_parent.len();
                    self.block_parent.push(Some(parent));
                    self.current_block = id;
                    // An arm binding lives no longer than the match statement, whose temporaries are still
                    // alive, so a temporary scrutinee is fine here.
                    self.bind_pattern(&arm.pat, Some(&scrutinee.ty), &origin, &place, true, scrutinee.span);
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    result.join(&self.expr(&arm.body));
                    self.current_block = parent;
                }
                self.conditional_depth -= 1;
                result
            }
            K::Return(value) => {
                if let Some(value) = value {
                    let origin = self.expr(value);
                    self.record_return(&origin, value.span);
                }
                Origin::default()
            }
            K::Assign(place, value) | K::OpAssign(_, place, value) => {
                let origin = self.expr(value);
                if place.ty.is_second_class() {
                    self.store(place, &origin, value.span, true);
                } else if let K::Local(id) = place.kind
                    && matches!(place.ty, tir::Ty::CPtr(_))
                {
                    if self.conditional_depth == 0 && self.loops.is_empty() {
                        self.bindings[id.0] = Some(origin);
                    } else {
                        self.bindings[id.0].get_or_insert_with(Origin::default).join(&origin);
                    }
                }
                self.place_origin(place);
                Origin::default()
            }
            K::CompoundAssign(_, place, value) => {
                // A built-in value holds no view, so nothing is stored; the operands are still walked.
                self.expr(value);
                self.place_origin(place);
                Origin::default()
            }
            K::Binary(tir::BinOp::Add | tir::BinOp::Sub, p, n) if matches!(p.ty, tir::Ty::CPtr(_)) => {
                self.expr(n);
                self.place_origin(p)
            }
            K::Binary(_, l, r) => {
                self.expr(l);
                self.expr(r);
                Origin::temp()
            }
            K::Break { label, value } => {
                // A break value leaves the loop with the jump, so its origin joins the loop's result and the
                // return and binding checks (RT2, RT5) see where it came from.
                if let Some(value) = value {
                    let origin = self.expr(value);
                    let target = match label {
                        None => self.loops.len().checked_sub(1),
                        Some(name) => self.loops.iter().rposition(|lp| lp.label.as_deref() == Some(name.as_str())),
                    };
                    if let Some(target) = target
                        && let Some(open) = self.loops.get_mut(target)
                    {
                        open.origin.join(&origin);
                    }
                }
                Origin::default()
            }
            K::Continue(_) => Origin::default(),
        }
    }
}

/// Only proxy bindings need both the payload origin and the scrutinee's storage.
fn pattern_borrows_place(pat: &Pat) -> bool {
    match pat {
        Pat::Binding(_, mode) => *mode == BindMode::View,
        Pat::At(_, mode, inner) => *mode == BindMode::View || pattern_borrows_place(inner),
        Pat::Or(ps) | Pat::Product(ps) | Pat::Variant(_, ps) => ps.iter().any(pattern_borrows_place),
        Pat::Slice { prefix, rest, suffix } => {
            prefix.iter().chain(rest.as_deref()).chain(suffix).any(pattern_borrows_place)
        }
        _ => false,
    }
}

/// Whether a callback of this type, or one behind a reference, keeps the views it is given.
pub(crate) fn keeps_views(ty: &tir::Ty) -> bool {
    match ty {
        tir::Ty::Ref { inner, .. } => inner.closure_retains_views(),
        ty => ty.closure_retains_views(),
    }
}

/// A view itself (`&T`, `&mut T`, `[T]`, `str`), as opposed to a value that holds views.
fn is_view(ty: &tir::Ty) -> bool {
    matches!(ty, tir::Ty::Ref { .. } | tir::Ty::Slice(_) | tir::Ty::Str)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_lists_the_parameters_of_a_result() {
        assert_eq!(Origin::param(0).summary(), vec![0]);
        assert_eq!(Origin::param(2).summary(), vec![2]);
        assert!(Origin::local(LocalId(3)).summary().is_empty());
        assert!(Origin::temp().summary().is_empty());
        assert!(Origin::default().summary().is_empty());
        let mut two = Origin::param(0);
        two.join(&Origin::param(1));
        assert_eq!(two.summary(), vec![0, 1], "an aggregate result may derive from two parameters (RT3a)");
        let mut mixed = Origin::param(0);
        mixed.join(&Origin::local(LocalId(1)));
        assert!(mixed.summary().is_empty(), "a local cannot escape in a view");
    }

    #[test]
    fn joining_unions_parameters_locals_and_temporaries() {
        let mut a = Origin::param(0);
        a.join(&Origin::param(1));
        assert_eq!(a.params.iter().copied().collect::<Vec<_>>(), vec![0, 1]);
        assert!(!a.escapes());
        a.join(&Origin::local(LocalId(4)));
        assert_eq!(a.locals.iter().copied().collect::<Vec<_>>(), vec![4]);
        assert!(a.escapes());
        let mut b = Origin::temp();
        b.join(&Origin::temp());
        assert!(b.temp);
        assert!(!Origin::param(0).summary().is_empty());
    }

    #[test]
    fn a_group_holds_no_two_functions_that_call_each_other_and_groups_keep_their_order() {
        // Functions 10 to 15: a chain up, a call down, a cycle, a self-call, and calls out of the checked functions.
        let checked: Vec<usize> = (10..16).collect();
        let callees = [vec![11, 13], vec![12], vec![3, 11], vec![10], vec![14, 99], vec![]];
        let groups = independent(&checked, &callees);
        assert_eq!(groups, vec![vec![0, 4, 5], vec![1, 3], vec![2]]);
        let group_of = |k: usize| groups.iter().position(|g| g.contains(&k)).expect("every function is in a group");
        for (k, callees) in callees.iter().enumerate() {
            for j in callees.iter().filter_map(|c| checked.iter().position(|i| i == c)).filter(|&j| j != k) {
                assert!(group_of(k.min(j)) < group_of(k.max(j)), "{k} calls {j}");
            }
        }
    }

    #[test]
    fn only_locals_and_temporaries_escape_a_return() {
        assert!(!Origin::default().escapes(), "static data is fine");
        assert!(!Origin::param(0).escapes());
        assert!(Origin::local(LocalId(0)).escapes());
        assert!(Origin::temp().escapes());
    }
}
