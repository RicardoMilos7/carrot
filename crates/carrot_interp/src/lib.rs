//! Constant evaluation (`spec/const-eval.md`): evaluates every `const` and `static` initializer and every
//! compile-time condition of an `if`, and leaves a program with no compile-time construct for code generation
//! (CE10). The same interpreter runs `carrot repl` sessions and `carrot test --interpret`.
//!
//! The engine is an interpreter over the typed tree (CE1, issue #158). It runs after the memory checks, so it only
//! sees programs they accepted, and it depends only on `carrot_tir` and `carrot_diag`.

mod interp;
mod library;
pub mod memo;
mod memory;
mod prims;
mod reify;
mod session;
mod simd;
mod structural;
mod value;

use carrot_diag::{Code, Diagnostics, FileId, Span};
use carrot_tir::visit::{VisitMut, has_const_conds, is_const_condition, walk_expr_mut};
use carrot_tir::{
    BinOp, Block, ConstId, ConstKind, Expr, ExprKind as K, FuncId, Function, Local, Program, Signature, Stmt, Ty, UnOp,
};
use interp::{ConstState, Fault, Interp};
pub use library::Evaluated;
pub use session::{Bindings, Fault as SessionFault};
pub use session::{drop_bindings, eval_stmts, session_function};
use std::collections::{BTreeMap, BTreeSet};
pub use value::{Place, Root, Step, Value};

/// How one `carrot test --interpret` case ended (`spec/test-runner.md`, "Interpreting a test").
pub enum Interpreted {
    /// The body ran to the end and freed everything it allocated.
    Passed,
    /// The test failed: an assertion, a panic, or one of the strict memory checks, with its message and location.
    Failed(String, Span),
    /// The test needs something the interpreter does not model (a C function, a thread, a file), so it was not
    /// checked. The reason names what it needed.
    Skipped(String),
}

/// Runs one `test` block in the interpreter, with the modeled C heap and its strict checks (`spec/test-runner.md`,
/// IN1-IN5). A test that calls C, starts a thread, or touches the file system cannot run here, so it is skipped with
/// the reason instead of failing.
pub fn interpret_test(program: &Program, func: FuncId, opts: Options) -> Interpreted {
    let mut consts: Vec<ConstState> = program.consts.iter().map(|_| ConstState::Pending).collect();
    let mut it = Interp::with_output(
        program,
        &mut consts,
        opts.steps,
        opts.overflow_checks,
        opts.debug_assertions,
        interp::Output::Swallow,
    );
    it.raw_memory = true;
    let span = program.functions[func.0].span;
    let expected_panic = program.tests.iter().find(|test| test.func == func).filter(|test| test.attrs.should_panic);
    match it.call(func, None, &[], &[], span) {
        // The wrapper returns `Result<(), AssertError>`; `Err` is a failed assertion.
        Ok(Value::Variant(1, _)) => return Interpreted::Failed("the test returned an error".to_string(), span),
        Ok(_) if expected_panic.is_some() => {
            return Interpreted::Failed("expected the test to panic, but it passed".to_string(), span);
        }
        Ok(_) => {}
        Err(interp::Unwind::Fault(f)) => {
            let message = f.message().to_string();
            if matches!(f, Fault::Panic(..))
                && let Some(test) = expected_panic
            {
                return match &test.attrs.should_panic_message {
                    Some(wanted) if !message.contains(wanted) => {
                        Interpreted::Failed(format!("expected panic message `{wanted}`, found `{message}`"), span)
                    }
                    _ => Interpreted::Passed,
                };
            }
            return match f {
                // A skipped test's reason reads as what it needed ("calling the C function `getpid`"), without the
                // compile-time rule that does not apply to an interpreted run.
                Fault::Impure(..) => {
                    Interpreted::Skipped(match message.split(" is not allowed at compile time").next() {
                        Some(what) => what.to_string(),
                        None => message,
                    })
                }
                _ => Interpreted::Failed(message, f.span().unwrap_or(span)),
            };
        }
        Err(_) => return Interpreted::Failed("control flow left the function".to_string(), span),
    }
    // Every allocation the test made must have been freed (IN5). The report points at the allocation.
    match it.mem.leaks().first() {
        Some((allocated, size)) => Interpreted::Failed(format!("leaked {size} byte(s) allocated here"), *allocated),
        None => Interpreted::Passed,
    }
}

/// Calls a checked standalone function from host text without interpolating it into source. The pure
/// interpreter refuses I/O and native calls; an unsupported operation or exhausted step budget returns `None`.
/// The returned string is owned and must be valid UTF-8.
pub fn eval_text_call(program: &Program, func: FuncId, texts: &[&str], opts: Options) -> Option<String> {
    let signature = program.signatures.get(func.0)?;
    if signature.ret != Ty::String
        || signature.has_self
        || signature.track_caller
        || signature.params.len() != texts.len()
        || signature.params.iter().any(|param| param.ty != Ty::Str)
    {
        return None;
    }
    let span = program.functions.get(func.0)?.span;
    let args = texts.iter().map(|text| Expr { kind: K::Str((*text).to_owned()), ty: Ty::Str, span }).collect();
    let call = Expr { kind: K::Call(func, args, Vec::new()), ty: Ty::String, span };
    let mut consts = program.consts.iter().map(|_| ConstState::Pending).collect();
    let mut interp = Interp::new(program, &mut consts, opts.steps, opts.overflow_checks, opts.debug_assertions);
    match interp.eval_root(&[], &call).ok()? {
        Value::String(bytes) => String::from_utf8(bytes).ok(),
        _ => None,
    }
}

/// The default step budget of one evaluation (CE8).
pub const DEFAULT_STEPS: u64 = 10_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Integer overflow panics (`spec/const-eval.md`, CE1); when off it wraps, as `release` did before profiles.
    pub overflow_checks: bool,
    /// `debug_assert*` runs; when off it is removed, as a profile without debug assertions does.
    pub debug_assertions: bool,
    /// The step budget of each evaluation (CE8).
    pub steps: u64,
    /// Evaluate the constants of the compiler's own packages that nothing evaluated reads too ([`evaluate`]).
    pub every_const: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options { overflow_checks: true, debug_assertions: true, steps: DEFAULT_STEPS, every_const: true }
    }
}

/// Runs every compile-time evaluation of `program` and rewrites it so that no compile-time construct is left: every
/// constant is replaced by its materialized value and every compile-time `if` by its taken branch.
/// Failures are reported to `diags`; the program is then only fit for more diagnostics, not for code generation.
///
/// Without [`Options::every_const`], a constant of the compiler's own packages ([`Program::bundled_consts`]) keeps its
/// expression unless an evaluation reads it: those are known to evaluate, so a run that generates no code needs none of
/// their values.
pub fn evaluate(program: &mut Program, opts: Options, diags: &mut Diagnostics) {
    evaluate_consts_and_conditions(program, opts, diags, None, None);
}

/// As [`evaluate`], for the programs of the libraries of one chain, each on top of the one before it (`spec/ctlib.md`,
/// CL14): a constant of an earlier library that `earlier` has a value for is not evaluated again. `earlier` then holds
/// the values of this program's libraries.
pub fn evaluate_library(program: &mut Program, opts: Options, diags: &mut Diagnostics, earlier: &mut Evaluated) {
    evaluate_consts_and_conditions(program, opts, diags, None, Some(earlier));
}

/// As [`evaluate`], optionally recording and reusing successful pure root evaluations.
pub fn evaluate_with_memo(
    program: &mut Program,
    opts: Options,
    diags: &mut Diagnostics,
    memo: Option<&mut dyn memo::EvalMemo>,
) {
    evaluate_consts_and_conditions(program, opts, diags, memo, None);
}

fn evaluate_consts_and_conditions(
    program: &mut Program,
    opts: Options,
    diags: &mut Diagnostics,
    mut memo: Option<&mut dyn memo::EvalMemo>,
    mut earlier: Option<&mut Evaluated>,
) {
    let mut consts: Vec<ConstState> = program.consts.iter().map(|_| ConstState::Pending).collect();
    let mut ran = BTreeSet::new();
    // What each constant's evaluation ran, which the next library's program needs with its value.
    let mut runs = match &mut earlier {
        Some(earlier) => earlier.restore(program, opts, &mut consts, &mut ran),
        None => BTreeMap::new(),
    };
    evaluate_consts(program, &mut consts, opts, &mut ran, &mut runs, diags, &mut memo);
    let mut rw = Rewriter { p: program, consts, opts, ran, diags, memo, site: (0, 0, 0) };
    let mut bodies: Vec<(usize, Block)> = Vec::new();
    for (i, f) in rw.p.functions.made() {
        if f.symbolic || f.no_const_conds || !has_const_conds(&f.body) {
            continue;
        }
        let mut body = f.body.clone();
        let instance = f.name.contains('<').then(|| instance_name(&f.name));
        rw.site = (1, i, 0);
        rw.rewrite_block(&f.locals, instance.as_deref(), &mut body);
        bodies.push((i, body));
    }
    let mut closure_bodies: Vec<(usize, Block)> = Vec::new();
    for (i, c) in rw.p.closures.iter().enumerate() {
        if c.func.no_const_conds || !has_const_conds(&c.func.body) {
            continue;
        }
        let mut body = c.func.body.clone();
        rw.site = (2, i, 0);
        rw.rewrite_block(&c.func.locals, None, &mut body);
        closure_bodies.push((i, body));
    }
    let Rewriter { consts, ran, .. } = rw;
    let mut values = Vec::with_capacity(consts.len());
    for (i, state) in consts.iter().enumerate() {
        if let ConstState::Done(v) = state {
            let c = &program.consts[i];
            values.push((i, reify::reify(program, v, &c.value.ty, c.value.span)));
        }
    }
    for (i, value) in values {
        match value {
            Ok(e) => {
                program.consts[i].value = e;
                program.consts[i].locals.clear();
            }
            Err(msg) => {
                diags.error(Code::CONST_IMPURE, program.consts[i].span, internal_message(&msg));
            }
        }
    }
    for (i, body) in bodies {
        program.functions[i].body = body;
    }
    for (i, body) in closure_bodies {
        program.closures[i].func.body = body;
    }
    if let Some(earlier) = earlier {
        earlier.keep(program, opts, consts, runs);
    }
    program.evaluated = ran.into_iter().map(FuncId).collect();
    program.static_init = static_init(program);
}

/// Builds the function that stores every static's value, in declaration order, before `main` runs (`spec/globals.md`,
/// GL1), and returns its id. A static's initializer is already a materialized value (CE3) and names no static (GL1),
/// so the order does not matter. `None` when the program declares no static.
fn static_init(program: &mut Program) -> Option<FuncId> {
    // The statics of a package only the bundle gave the program are never read, so nothing stores them (CL17).
    let extra = |i: usize| program.extra_consts.get(i).copied().unwrap_or(false);
    let statics: Vec<usize> =
        (0..program.consts.len()).filter(|&i| program.consts[i].kind != ConstKind::Const && !extra(i)).collect();
    let first = *statics.first()?;
    let stmts = statics
        .iter()
        .map(|&i| {
            let c = &program.consts[i];
            let place = Expr { kind: K::Static(ConstId(i)), ty: c.value.ty.clone(), span: c.span };
            let store = K::Assign(Box::new(place), Box::new(c.value.clone()));
            Stmt::Expr(Expr { kind: store, ty: Ty::Unit, span: c.span })
        })
        .collect();
    let span = program.consts[first].span;
    let func = Function {
        name: "static.init".to_string(),
        span,
        params: Vec::new(),
        ret: Ty::Unit,
        ret_origins: Vec::new(),
        symbolic: false,
        exported: false,
        internal: false,
        body_checked: true,
        memory_checked: false,
        no_const_conds: false,
        code: carrot_tir::Code::new(Vec::new(), Block { stmts, tail: None, close: span }).into(),
        memory: Default::default(),
    };
    let id = FuncId(program.functions.len());
    program.functions.push(func);
    program.signatures.push(Signature::new(Vec::new(), Ty::Unit, false));
    Some(id)
}

/// Evaluates every constant in declaration order (CE2) that has no value yet.
/// The functions it runs are added to `ran`, and those of each constant to `runs`.
fn evaluate_consts(
    program: &Program,
    consts: &mut Vec<ConstState>,
    opts: Options,
    ran: &mut BTreeSet<usize>,
    runs: &mut BTreeMap<usize, Vec<usize>>,
    diags: &mut Diagnostics,
    memo: &mut Option<&mut dyn memo::EvalMemo>,
) {
    for id in 0..program.consts.len() {
        if !matches!(consts[id], ConstState::Pending) {
            continue;
        }
        let c = &program.consts[id];
        if id < program.bundled_consts && !opts.every_const && c.kind == ConstKind::Const {
            continue;
        }
        // Nothing the program uses can read a constant of a package only the bundle gave it (CL17).
        if program.extra_consts.get(id).copied().unwrap_or(false) {
            continue;
        }
        let input = memo::EvalInput { program, site: (0, id, 0), expr: &c.value, locals: &c.locals };
        let mut own = BTreeSet::new();
        let result = eval_query(input, consts, opts, &mut own, memo);
        ran.extend(&own);
        match result {
            Ok(v) => {
                consts[id] = ConstState::Done(v);
                runs.insert(id, own.into_iter().collect());
            }
            Err((fault, trace)) => {
                consts[id] = ConstState::Failed;
                // A module-level `const assert` is a hidden constant with no name of its own (CE13).
                let what = if c.name.starts_with("const assert@") {
                    "this `const assert`".to_string()
                } else {
                    format!("the constant `{}`", c.name)
                };
                report(program, diags, fault, &trace, c.span, &what);
            }
        }
    }
}

/// Reports a failed evaluation at `at`, the constant, condition, or call it belongs to.
fn report(p: &Program, diags: &mut Diagnostics, fault: Fault, trace: &[(String, Span)], at: Span, what: &str) {
    let (code, message, op) = match fault {
        Fault::Reported => return,
        Fault::Panic(msg, op) => {
            (Code::CONST_PANIC, format!("evaluating {what} at compile time panicked: {msg}"), Some(op))
        }
        Fault::Impure(msg, op) => (Code::CONST_IMPURE, msg, Some(op)),
        Fault::Budget(msg, op) => (Code::CONST_BUDGET, msg, Some(op)),
        Fault::Internal(msg, op) => (Code::CONST_IMPURE, internal_message(&msg), Some(op)),
        Fault::Assert(msg, cond) => {
            report_assert(diags, msg.as_deref(), cond, None);
            return;
        }
        Fault::Predicate(func, call, pred) => {
            report_predicate(diags, &func, call, pred);
            return;
        }
        Fault::Cycle(id, used) => {
            let name = &p.consts[id].name;
            diags
                .error(
                    Code::CYCLIC_DECLARATION,
                    at,
                    format!("the constant `{name}` depends on itself: its value is needed while it is being computed"),
                )
                .note(used, format!("`{name}` is used here, through a call, while it is being computed"));
            return;
        }
    };
    let is_budget = code == Code::CONST_BUDGET;
    let d = diags.error(code, at, message);
    d.label(at, format!("while evaluating {what}"));
    if let Some(op) = op.filter(|op| *op != at) {
        d.note(op, "this operation failed while the compiler was evaluating it");
    }
    for (fn_name, call_span) in trace.iter().take(8) {
        if *call_span != at {
            d.note(*call_span, format!("in compile-time call to `{fn_name}`"));
        }
    }
    if is_budget {
        d.help("raise the limit with `--const-steps <n>`");
    }
}

/// E0226: a `const assert` whose condition is false (CE13), at the condition. `instance` names the generic
/// instance whose body holds it, when it is one.
fn report_assert(diags: &mut Diagnostics, message: Option<&str>, cond: Span, instance: Option<&str>) {
    let text = match message {
        Some(m) => format!("compile-time assertion failed: {m}"),
        None => "compile-time assertion failed".to_string(),
    };
    let text = match instance {
        Some(name) => format!("{text} (in the instance `{name}`)"),
        None => text,
    };
    let d = diags.error(Code::CONST_ASSERT, cond, text);
    d.label(cond, "this condition is false");
    if instance.is_some() {
        d.help("a `const assert` in a generic body is evaluated once for each instance");
    }
}

/// E0253: the const arguments of a call make a `where` predicate of the generic function `func` false (CG11),
/// reported at the call with a note at the predicate.
fn report_predicate(diags: &mut Diagnostics, func: &str, call: Span, pred: Span) {
    let d =
        diags.error(Code::CONST_PREDICATE, call, format!("the `where` predicate of `{func}` is false for this call"));
    d.label(call, "the predicate is false for these arguments");
    d.note(pred, "the predicate, evaluated for this call");
}

fn internal_message(msg: &str) -> String {
    format!("internal error in the constant interpreter: {msg}; please report it")
}

/// Run exactly the ordinary interpreter on a miss. A hit can only replace an entire root
/// evaluation, never a nested operation, so step accounting and failure spans are unchanged.
fn eval_query(
    input: memo::EvalInput<'_>,
    consts: &mut Vec<ConstState>,
    opts: Options,
    ran: &mut BTreeSet<usize>,
    memo: &mut Option<&mut dyn memo::EvalMemo>,
) -> Result<Value, (Fault, Vec<(String, Span)>)> {
    if let Some(cache) = memo {
        let state = |id| match consts.get(id)? {
            ConstState::Done(v) => memo::Owned::from_value(v).map(memo::InputState::Done),
            ConstState::Pending => Some(memo::InputState::Pending),
            _ => None,
        };
        if let Some(hit) = cache.lookup(&input, &state) {
            for (id, v) in hit.initialized {
                consts[id] = ConstState::Done(v);
            }
            ran.extend(hit.ran);
            return Ok(hit.value);
        }
    }
    let mut it = Interp::new(input.program, consts, opts.steps, opts.overflow_checks, opts.debug_assertions);
    it.trace = memo.is_some().then(Default::default);
    let result = it.eval_root(input.locals, input.expr);
    // Reinterpreting a literal is cheaper than validating/storing its typed tree.
    if it.steps >= 32
        && it.ran.len() <= 256
        && let (Some(cache), Ok(v), Some(trace)) = (memo, &result, it.trace)
        && let Some(value) = memo::Owned::from_value(v)
    {
        cache.remember(&input, value, &it.ran, trace);
    }
    ran.append(&mut it.ran);
    result.map_err(|f| (f, it.fault_trace))
}

struct Rewriter<'a, 'm> {
    memo: Option<&'m mut dyn memo::EvalMemo>,
    site: memo::EvalSite,
    p: &'a Program,
    consts: Vec<ConstState>,
    opts: Options,
    /// The functions evaluation has run.
    ran: BTreeSet<usize>,
    diags: &'a mut Diagnostics,
}

impl Rewriter<'_, '_> {
    fn eval(&mut self, locals: &[Local], e: &Expr) -> Result<Value, (Fault, Vec<(String, Span)>)> {
        let input = memo::EvalInput { program: self.p, site: self.site, expr: e, locals };
        self.site.2 += 1;
        eval_query(input, &mut self.consts, self.opts, &mut self.ran, &mut self.memo)
    }

    fn rewrite_block(&mut self, locals: &[Local], instance: Option<&str>, b: &mut Block) {
        let mut cx = BodyCx { rw: self, locals, instance };
        cx.block(b);
    }
}

/// Rewrites one body: each `if` with a compile-time condition keeps only the branch the condition selects (CE4).
struct BodyCx<'r, 'a, 'm, 'l> {
    rw: &'r mut Rewriter<'a, 'm>,
    locals: &'l [Local],
    /// The generic instance the body belongs to, for the message of a failed `const assert` (CE13).
    instance: Option<&'l str>,
}

impl BodyCx<'_, '_, '_, '_> {
    fn eval(&mut self, e: &Expr) -> Option<Value> {
        match self.rw.eval(self.locals, e) {
            Ok(v) => Some(v),
            Err((Fault::Assert(message, cond), _)) => {
                report_assert(self.rw.diags, message.as_deref(), cond, self.instance);
                None
            }
            Err((Fault::Predicate(func, call, pred), _)) => {
                report_predicate(self.rw.diags, &func, call, pred);
                None
            }
            Err((fault, trace)) => {
                let what = match &e.kind {
                    K::ConstAssert { predicate: Some(_), message: Some(func), .. } => {
                        format!("the `where` predicate of `{func}`")
                    }
                    _ => "this condition".to_string(),
                };
                report(self.rw.p, self.rw.diags, fault, &trace, e.span, &what);
                None
            }
        }
    }

    /// Evaluate only the actually reached prefix of a boolean condition. A runtime operand on the left
    /// blocks further compile-time evaluation (it may have side effects or prevent RHS evaluation).
    /// When a constant operand is neutral, remove it and reduce the newly reachable suffix.
    fn reduce_condition(&mut self, e: &mut Expr) -> Option<bool> {
        if is_const_condition(e) {
            let value = self.eval(e)?.bool();
            e.kind = K::Bool(value);
            return Some(value);
        }
        let value = match &mut e.kind {
            K::Binary(op @ (BinOp::And | BinOp::Or), left, right) => {
                let lhs = self.reduce_condition(left)?;
                if (*op == BinOp::And && !lhs) || (*op == BinOp::Or && lhs) {
                    lhs
                } else {
                    let result = self.reduce_condition(right);
                    // The pure left side is neutral; keep the original runtime RHS, if any.
                    *e = (**right).clone();
                    return result;
                }
            }
            K::Unary(UnOp::Not, inner) => !self.reduce_condition(inner)?,
            _ => return None,
        };
        e.kind = K::Bool(value);
        Some(value)
    }

}

impl VisitMut for BodyCx<'_, '_, '_, '_> {
    fn expr(&mut self, e: &mut Expr) {
        match &mut e.kind {
            K::If(cond, then, other) if matches!(cond.kind, K::ConstCond(_)) => {
                let K::ConstCond(mut c) = std::mem::replace(&mut cond.kind, K::Unit) else {
                    unreachable!("matched above")
                };
                let Some(taken) = self.reduce_condition(&mut c) else {
                    // A mixed condition may not have a known result on this target. It is an ordinary
                    // runtime if with the evaluated prefix removed; rewrite both of its branches.
                    *cond = c;
                    walk_expr_mut(self, e);
                    return;
                };
                // Only the selected branch is kept, and only it is rewritten (CE4).
                if taken {
                    let then = std::mem::replace(
                        then,
                        Block { stmts: Vec::new(), tail: None, close: Span::new(FileId(0), 0, 0) },
                    );
                    e.kind = K::Block(then);
                } else {
                    match other.take() {
                        Some(o) => {
                            let ty = e.ty.clone();
                            *e = *o;
                            if e.ty != Ty::Never {
                                e.ty = ty;
                            }
                        }
                        None => e.kind = K::Unit,
                    }
                }
                self.expr(e);
            }
            // A compile-time assertion is checked and leaves `()` behind (CE13).
            K::ConstAssert { .. } => {
                self.eval(e);
                e.kind = K::Unit;
            }
            _ => walk_expr_mut(self, e),
        }
    }
}

/// A function's name as a message shows an instance: without the module qualifiers (`main.check<main.Big>` is
/// `check<Big>`).
fn instance_name(full: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    for c in full.chars() {
        if c.is_alphanumeric() || c == '_' {
            word.push(c);
        } else if c == '.' {
            word.clear();
        } else {
            out.push_str(&word);
            word.clear();
            out.push(c);
        }
    }
    out.push_str(&word);
    out
}
