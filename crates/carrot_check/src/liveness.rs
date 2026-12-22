//! Non-lexical liveness of view holders. Nodes are evaluated operations, not source spans:
//! generated expressions can share a span, and different arms need different incoming states.
//! Only holders receive bits. The predecessor worklist solves loop backedges to convergence.
use carrot_tir::visit::Visit;
use carrot_tir::{self as tir, BindMode, Block, Expr, ExprKind as K, LocalId, Pat, Stmt, TypeDefs};
use std::collections::{HashMap, VecDeque};

#[derive(Default)]
struct Node {
    pred: Vec<usize>,
    succ: Vec<usize>,
    uses: Vec<usize>,
    kill: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Flow {
    points: HashMap<usize, usize>,
    slots: Vec<Option<usize>>,
    drops: Vec<bool>,
    words: usize,
    before: Vec<u64>,
}

impl Flow {
    pub(super) fn dropped(&self, id: LocalId) -> bool {
        self.drops.get(id.0).copied().unwrap_or(false)
    }

    pub(super) fn live(&self, e: &Expr, local: LocalId) -> Option<bool> {
        let p = *self.points.get(&(std::ptr::from_ref(e) as usize))?;
        let i = self.slots[local.0]?;
        Some(self.before[p * self.words + i / 64] & (1 << (i % 64)) != 0)
    }

    pub(super) fn new(f: &tir::Function, defs: TypeDefs) -> Self {
        let mut count = 0;
        let slots: Vec<_> = f
            .locals
            .iter()
            .map(|l| {
                (l.ty.is_second_class() || l.kind == tir::LocalKind::View).then(|| {
                    count += 1;
                    count - 1
                })
            })
            .collect();
        if count == 0 {
            return Self::default();
        }
        let mut b = Builder {
            graph: Vec::new(),
            points: HashMap::new(),
            slots,
            frontier: Vec::new(),
            loops: Vec::new(),
            label: None,
            drops: Vec::new(),
            drop_view: observed_drops(f, defs),
        };
        // A body that returns early still drops the parameters it owns.
        for &id in &f.params {
            if f.locals[id.0].kind == tir::LocalKind::OwnParam && b.drop_view[id.0] {
                b.drops.push(id);
            }
        }
        b.block(&f.body);
        b.drop_from(0);
        let words = count.div_ceil(64);
        let mut before = vec![0u64; b.graph.len() * words];
        let mut queued = vec![true; b.graph.len()];
        let mut work: VecDeque<_> = (0..b.graph.len()).rev().collect();
        let mut row = vec![0; words];
        while let Some(p) = work.pop_front() {
            queued[p] = false;
            let n = &b.graph[p];
            row.fill(0);
            for &next in &n.succ {
                for (x, y) in row.iter_mut().zip(&before[next * words..(next + 1) * words]) {
                    *x |= *y;
                }
            }
            for &i in &n.kill {
                row[i / 64] &= !(1 << (i % 64));
            }
            for &i in &n.uses {
                row[i / 64] |= 1 << (i % 64);
            }
            let old = &mut before[p * words..(p + 1) * words];
            if *old != row {
                old.copy_from_slice(&row);
                for &prev in &n.pred {
                    if !queued[prev] {
                        queued[prev] = true;
                        work.push_back(prev);
                    }
                }
            }
        }
        Self { points: b.points, slots: b.slots, drops: b.drop_view, words, before }
    }
}

/// A closure built once directly in a local may hold only raw borrowed captures: disposing
/// of its environment cannot call code through them. Unknown closure values stay conservative.
/// Mutably exposing or replacing the *closure itself* voids this construction-time proof.
pub(super) fn observed_drops(f: &tir::Function, defs: TypeDefs) -> Vec<bool> {
    let mut drops: Vec<_> = f.locals.iter().map(|l| defs.observes_views_on_drop(&l.ty)).collect();
    if !f.locals.iter().any(|l| matches!(l.ty, tir::Ty::Fn { borrowed: true, .. })) {
        return drops;
    }
    struct Evidence<'a> {
        defs: TypeDefs<'a>,
        literal: Vec<LocalId>,
        changed: Vec<bool>,
    }
    impl Visit for Evidence<'_> {
        fn block(&mut self, b: &Block) {
            for s in &b.stmts {
                if let Stmt::Let(Pat::Binding(id, _), e, _) = s
                    && let K::Closure { captures, .. } = &e.kind
                    && captures
                        .iter()
                        .all(|c| c.mode != tir::CaptureMode::Move || !self.defs.observes_views_on_drop(&c.ty))
                {
                    self.literal.push(*id);
                }
            }
            tir::visit::walk_block(self, b);
        }
        fn expr(&mut self, e: &Expr) {
            let replaced = match &e.kind {
                K::Assign(p, _) | K::Ref { place: p, mutable: true } => tir::place::place_root(p),
                _ => None,
            };
            if let Some(id) = replaced {
                self.changed[id.0] = true;
            }
            let passed: &[Expr] = match &e.kind {
                K::Call(_, args, _)
                | K::Builtin(_, args)
                | K::ExternCall(_, args)
                | K::ClosureCall { args, .. }
                | K::AnyCall { args, .. } => args,
                _ => &[],
            };
            for a in passed {
                if matches!(a.ty, tir::Ty::Fn { .. })
                    && let Some(id) = tir::place::place_root(a)
                {
                    self.changed[id.0] = true;
                }
            }
            if let K::Closure { captures, .. } = &e.kind {
                for c in captures {
                    if c.mode == tir::CaptureMode::BorrowMut {
                        self.changed[c.local.0] = true;
                    }
                }
            }
            tir::visit::walk_expr(self, e);
        }
    }
    let mut evidence = Evidence { defs, literal: Vec::new(), changed: vec![false; f.locals.len()] };
    evidence.block(&f.body);
    for id in evidence.literal {
        if !evidence.changed[id.0] {
            drops[id.0] = false;
        }
    }
    drops
}

struct Builder {
    graph: Vec<Node>,
    points: HashMap<usize, usize>,
    slots: Vec<Option<usize>>,
    frontier: Vec<usize>,
    loops: Vec<(Option<String>, usize, usize, usize)>,
    label: Option<String>,
    drops: Vec<LocalId>,
    drop_view: Vec<bool>,
}

impl Builder {
    fn fresh(&mut self) -> usize {
        self.graph.push(Node::default());
        self.graph.len() - 1
    }
    fn edge(&mut self, from: usize, to: usize) {
        self.graph[from].succ.push(to);
        self.graph[to].pred.push(from);
    }
    fn emit(&mut self) -> usize {
        let p = self.fresh();
        for from in std::mem::take(&mut self.frontier) {
            self.edge(from, p);
        }
        self.frontier.push(p);
        p
    }
    fn gen_local(&mut self, p: usize, id: LocalId) {
        if let Some(i) = self.slots[id.0] {
            self.graph[p].uses.push(i);
        }
    }
    fn drop_from(&mut self, base: usize) {
        if self.drops.len() > base {
            let p = self.emit();
            for id in &self.drops[base..] {
                if let Some(i) = self.slots[id.0] {
                    self.graph[p].uses.push(i);
                }
            }
        }
    }
    fn pat_defs(&mut self, p: &Pat, at: usize, drop_owned: bool) {
        match p {
            Pat::Binding(id, mode) | Pat::At(id, mode, _) => {
                if let Some(i) = self.slots[id.0] {
                    self.graph[at].kill.push(i);
                    if drop_owned && *mode != BindMode::View && self.drop_view[id.0] {
                        self.drops.push(*id);
                    }
                }
                if let Pat::At(_, _, sub) = p {
                    self.pat_defs(sub, at, drop_owned);
                }
            }
            Pat::Product(xs) | Pat::Variant(_, xs) => {
                for x in xs {
                    self.pat_defs(x, at, drop_owned);
                }
            }
            Pat::Or(xs) => {
                if let Some(x) = xs.first() {
                    self.pat_defs(x, at, drop_owned);
                }
            }
            Pat::Slice { prefix, rest, suffix } => {
                for x in prefix.iter().chain(rest.as_deref()).chain(suffix) {
                    self.pat_defs(x, at, drop_owned);
                }
            }
            _ => {}
        }
    }
    fn jump(&mut self, label: Option<&str>, is_continue: bool) {
        if let Some(&(_, head, end, drops)) =
            self.loops.iter().rev().find(|(name, ..)| label.is_none() || name.as_deref() == label)
        {
            self.drop_from(drops);
            for p in std::mem::take(&mut self.frontier) {
                self.edge(p, if is_continue { head } else { end });
            }
        }
    }
    fn loop_body(&mut self, body: &Block, cond: Option<&Expr>, pat: Option<&Pat>, can_end: bool) {
        let head = self.emit();
        let end = self.fresh();
        self.loops.push((self.label.take(), head, end, self.drops.len()));
        if let Some(c) = cond {
            self.expr(c);
        }
        if can_end {
            for p in self.frontier.clone() {
                self.edge(p, end);
            }
        }
        if let Some(pat) = pat {
            let p = self.emit();
            self.pat_defs(pat, p, false);
        }
        self.block(body);
        for p in std::mem::take(&mut self.frontier) {
            self.edge(p, head);
        }
        self.frontier.push(end);
        self.loops.pop();
    }
    /// Earlier arguments may have been evaluated into temporary view values; they still
    /// count as uses at the operation which actually consumes those values.
    fn keep_inputs<'a>(&mut self, inputs: impl Iterator<Item = &'a Expr>) {
        let mut used = Vec::new();
        for arg in inputs {
            if arg.ty.is_second_class() {
                super::borrows::locals_used(arg, &mut used);
            }
        }
        if !used.is_empty() {
            let p = self.emit();
            for id in used {
                self.gen_local(p, id);
            }
        }
    }
}

impl Visit for Builder {
    fn block(&mut self, b: &Block) {
        let base = self.drops.len();
        for s in &b.stmts {
            match s {
                Stmt::Expr(e) => self.expr(e),
                Stmt::Let(pat, init, other) => {
                    self.expr(init);
                    if let Some(o) = other {
                        let success = self.frontier.clone();
                        self.block(o);
                        self.frontier.extend(success);
                    }
                    let p = self.emit();
                    self.pat_defs(pat, p, true);
                }
            }
        }
        if let Some(tail) = &b.tail {
            self.expr(tail);
        }
        self.drop_from(base);
        self.drops.truncate(base);
    }

    fn expr(&mut self, e: &Expr) {
        let p = self.emit();
        self.points.insert(std::ptr::from_ref(e) as usize, p);
        match &e.kind {
            K::Local(id) => self.gen_local(p, *id),
            K::Closure { captures, .. } => {
                for c in captures {
                    self.gen_local(p, c.local);
                }
            }
            K::Block(b) => self.block(b),
            K::Return(v) => {
                if let Some(x) = v {
                    self.expr(x);
                }
                self.drop_from(0);
                self.frontier.clear();
            }
            K::Break { label, value } => {
                if let Some(v) = value {
                    self.expr(v);
                }
                self.jump(label.as_deref(), false);
            }
            K::Continue(label) => self.jump(label.as_deref(), true),
            K::Labeled(name, e) => {
                self.label = Some(name.clone());
                self.expr(e);
            }
            K::While(c, b) => self.loop_body(b, Some(c), None, true),
            K::Loop(b) => self.loop_body(b, None, None, false),
            K::ForRange { lo, hi, body, .. } => {
                self.expr(lo);
                self.expr(hi);
                self.loop_body(body, None, None, true);
            }
            K::ForRangeValue { range, body, .. } => {
                self.expr(range);
                self.loop_body(body, None, None, true);
            }
            K::ForArray { array, pat, body }
            | K::ForSlice { slice: array, pat, body }
            | K::ForMap { map: array, pat, body } => {
                self.expr(array);
                self.loop_body(body, None, Some(pat), true);
                self.keep_inputs(std::iter::once(array.as_ref()));
            }
            K::If(c, yes, no) => {
                self.expr(c);
                let alt = self.frontier.clone();
                self.block(yes);
                let yes = std::mem::replace(&mut self.frontier, alt);
                if let Some(no) = no {
                    self.expr(no);
                }
                self.frontier.extend(yes);
            }
            K::Match(src, arms) => {
                self.expr(src);
                let mut next = self.frontier.clone();
                let mut done = Vec::new();
                for a in arms {
                    self.frontier = next.clone();
                    let p = self.emit();
                    self.pat_defs(&a.pat, p, false);
                    if let Some(g) = &a.guard {
                        self.expr(g);
                        next.extend(self.frontier.iter().copied());
                    }
                    self.expr(&a.body);
                    done.append(&mut self.frontier);
                }
                self.frontier = done;
            }
            K::Binary(tir::BinOp::And | tir::BinOp::Or, a, b) => {
                self.expr(a);
                let short = self.frontier.clone();
                self.expr(b);
                self.frontier.extend(short);
            }
            K::Assign(a, b) => {
                self.expr(b);
                if let K::Local(id) = &a.kind {
                    let p = self.emit();
                    self.points.insert(std::ptr::from_ref(a.as_ref()) as usize, p);
                    if let Some(i) = self.slots[id.0] {
                        self.graph[p].kill.push(i);
                        if self.drop_view[id.0] {
                            self.graph[p].uses.push(i);
                        }
                    }
                } else {
                    self.expr(a);
                }
            }
            K::OpAssign(_, a, b) | K::CompoundAssign(_, a, b) => {
                self.expr(b);
                self.expr(a);
            }
            K::Call(_, args, order) => {
                for i in tir::eval_order(args.len(), order) {
                    self.expr(&args[i]);
                }
                self.keep_inputs(args.iter());
            }
            K::AnyCall { recv, args, eval_order, .. } => {
                self.expr(recv);
                for i in tir::eval_order(args.len(), eval_order) {
                    self.expr(&args[i]);
                }
                self.keep_inputs(std::iter::once(recv.as_ref()).chain(args.iter()));
            }
            K::ClosureCall { callee, args, .. } => {
                self.expr(callee);
                for a in args {
                    self.expr(a);
                }
                self.keep_inputs(std::iter::once(callee.as_ref()).chain(args.iter()));
            }
            K::Tuple(args) | K::Array(args) | K::Builtin(_, args) | K::Method(_, args) => {
                for a in args {
                    self.expr(a);
                }
                self.keep_inputs(args.iter());
            }
            K::Struct(fields) | K::Variant(_, fields) => {
                for (_, v) in fields {
                    self.expr(v);
                }
                self.keep_inputs(fields.iter().map(|(_, v)| v));
            }
            _ => tir::visit::walk_expr(self, e),
        }
    }
}
