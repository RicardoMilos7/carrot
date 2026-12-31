//! Codegen units lowered apart (issue #1483): each unit lowers its own functions from the typed tree, on its own thread
//! and in its own LLVM context, and compiles them to its own object.
//!
//! `split.rs` cuts one module after the whole program was lowered into it on one thread, and every unit then reads a
//! copy of all of it. Here the plan is made from the typed tree first, and nothing is lowered twice but what a unit
//! shares with others:
//!
//! 1. The plan: what the program reaches (`reach.rs`), and which unit owns each function it compiles, by a stable hash
//!    of its symbol ([`crate::split::assign`]), so an edit to one function changes the module of the unit that owns
//!    it and no other. The number of units comes from the size of the reached code, never from the number of threads.
//! 2. Each unit lowers the bodies of the functions it owns and declares the others. Everything else its code uses is
//!    the unit's own: glue, closures (with the function that creates them), vtables, literals, and the generated
//!    runtime and the task runtime, whose functions are internal. An optimized build also lowers the small functions
//!    of other units a body calls, as `available_externally` copies for the inliner.
//! 3. What units share is defined so the linker keeps one of it: the program's functions by their owner; the
//!    runtime's external functions by the first unit, which also has the entry point and the frame lookup; and every
//!    variable (the runtime's state, the task runtime's, and the program's statics) as `linkonce_odr` in each unit
//!    that has it. The task runtime's context switch, which is assembly, is weak for the same reason.
//!
//! A build that reads the whole module (`-g` and its frame table, sanitizers and instrumentation, `--emit` of IR or
//! bitcode, a standalone library or the explicit legacy archive route) keeps the one module and `split.rs`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use carrot_diag::SourceMap;
use carrot_tir::{self as tir, Program};
use inkwell::context::Context;

use crate::emit::library_code::{Selection, library_flags};
use crate::emit::reach::{Reach, uses_among};
use crate::split::{UnitResult, assign, unit_count, unit_path};
use crate::{Emitted, LibraryCode, Options};

/// About this many instructions, in tenths, come from one expression of the typed tree: measured on the generated
/// benchmark programs (8, 32, and 128 units), whose lowered modules grow by 2.5 instructions per expression. It turns
/// [`crate::split::UNIT_INSTRUCTIONS`] into a size of the typed tree, so a program is split as `split.rs` splits it.
const TENTH_INSTRUCTIONS_PER_EXPRESSION: usize = 25;
/// A function of at most this many expressions owned by another unit is compiled into an optimized unit that calls
/// it, for the inliner: about the 40 instructions of `split.rs`'s `IMPORT_INSTRUCTIONS`.
const IMPORT_EXPRESSIONS: usize = 16;
/// The same limit for a leaf that a loop calls, directly or through others: a function that itself calls nothing but
/// small functions, so the call is a large part of its cost. A larger limit, or one that also takes functions that
/// call more, made a release build of the test driver a third slower and gave a kernel's helpers nothing.
const HOT_IMPORT_EXPRESSIONS: usize = 100;
/// How many calls deep a loop makes functions hot. A kernel is a loop over a function that calls a helper that calls
/// another; following every call would mark most of a program that has a main loop.
const HOT_CALL_DEPTH: usize = 3;
/// LLVM's passes recurse over the IR; a unit's thread gets the stack the compiler thread has.
const UNIT_STACK: usize = 256 << 20;

/// How the program is split into units, which every unit reads.
pub(crate) struct Plan {
    pub(crate) units: usize,
    /// Per-unit pre-lowering content keys when this build enables their cache.
    ir_keys: Option<crate::unit_ir::Keys>,
    pub(crate) library_owned: Vec<bool>,
    pub(crate) library_imported: Vec<bool>,
    levels: Vec<crate::OptLevel>,
    /// The unit that defines each function of the program, by index: `None` for one no unit defines (nothing
    /// reaches it, or a library's archive has it).
    pub(crate) owner: Vec<Option<usize>>,
    /// The functions small enough to copy into an optimized unit that calls them; a hot one may be larger.
    pub(crate) small: Vec<bool>,
    /// The functions with a name of the build's own: a library's function the program compiles itself, which the
    /// one-module build gives internal linkage (`spec/ctlib.md`, CL14).
    pub(crate) local: Vec<bool>,
    pub(crate) reach: Reach,
    /// The prefix of the names the build gives what would be local to one module.
    pub(crate) prefix: String,
}

impl Plan {
    pub(crate) fn caches_unit_ir(&self) -> bool {
        self.ir_keys.is_some()
    }

    /// The actual LLVM optimization tier after hot/cold ownership is settled; part of each IR key.
    pub(crate) fn unit_level(&self, index: usize) -> crate::OptLevel {
        self.levels[index]
    }

    /// The symbol of function `index`.
    pub(crate) fn symbol(&self, index: usize, f: &tir::Function) -> String {
        if f.exported {
            f.name.clone()
        } else if self.local[index] {
            format!("{}.carrot.{}", self.prefix, f.name)
        } else {
            format!("carrot.{}", f.name)
        }
    }
}

/// Whether a build with `opts` may be lowered one unit at a time: nothing in it reads the whole module.
fn eligible(opts: &Options) -> bool {
    let mixed = opts.package_flags.iter().any(|f| f.opt_level.is_some());
    let whole = opts.bitcode
        || ((opts.debug || opts.library) && !mixed)
        || (mixed && (opts.units == Some(1) || opts.cold_units || carrot_tir::target::current().is_wasm() || opts.safety_report.is_some()))
        || opts.sanitize.instruments()
        || opts.sanitize.needs_runtime()
        || opts.instrument
        || opts.profile_cpu
        // The counters are globals of one module, and the hooks are added to the whole of it (issue #2126).
        || opts.runtime_metrics
        || opts.emit_ir.is_some()
        || opts.pgo_ir.is_some()
        || opts.emit_opt_ir.is_some()
        || opts.emit_bitcode.is_some()
        || opts.emit_asm.is_some()
        || std::env::var_os("CARROT_WHOLE_MODULE").is_some();
    !whole && (!matches!(opts.library_code, LibraryCode::Build { .. }) || crate::direct_archives_requested())
}

/// The number of expressions in `body`, counting no further than `limit`. An array of literals counts as one: it is
/// a constant, not code (a `const` made by `embed` can be an array of 65,536 of them).
pub(crate) fn expressions(body: &tir::Block, limit: usize) -> usize {
    use tir::visit::{Visit, walk_expr};
    struct Count(usize, usize);
    impl Visit for Count {
        fn expr(&mut self, e: &tir::Expr) {
            use tir::ExprKind as K;
            self.0 += 1;
            let literal = |e: &tir::Expr| {
                matches!(e.kind, K::Unit | K::Bool(_) | K::Int(_) | K::Float(_) | K::Char(_) | K::Str(_) | K::Bytes(_))
            };
            if let K::Array(elements) = &e.kind
                && elements.iter().all(literal)
            {
                return;
            }
            if self.0 <= self.1 {
                walk_expr(self, e);
            }
        }
    }
    let mut count = Count(0, limit);
    count.block(body);
    count.0
}

/// The functions `body` calls directly: the ones inside a loop, and the others. A closure's body is not part of it.
fn calls(body: &tir::Block) -> (Vec<usize>, Vec<usize>) {
    use tir::ExprKind as K;
    use tir::visit::{Visit, walk_expr};
    #[derive(Default)]
    struct Calls {
        loops: usize,
        looped: Vec<usize>,
        once: Vec<usize>,
    }
    impl Visit for Calls {
        fn expr(&mut self, e: &tir::Expr) {
            let repeats = matches!(
                e.kind,
                K::While(..)
                    | K::Loop(_)
                    | K::ForRange { .. }
                    | K::ForRangeValue { .. }
                    | K::ForArray { .. }
                    | K::ForSlice { .. }
                    | K::ForMap { .. }
            );
            if let K::Call(f, ..) = &e.kind {
                if self.loops > 0 { &mut self.looped } else { &mut self.once }.push(f.0);
            }
            self.loops += usize::from(repeats);
            walk_expr(self, e);
            self.loops -= usize::from(repeats);
        }
    }
    let mut calls = Calls::default();
    calls.block(body);
    (calls.looped, calls.once)
}

/// The leaves that run once per iteration of a loop in `defined`, or in a closure `reach` reaches: of the functions a
/// loop calls, and the ones those call, `HOT_CALL_DEPTH` calls deep, those that call only `small` functions.
fn hot_leaves(program: &Program, defined: &[usize], reach: &Reach, small: &[bool]) -> Vec<usize> {
    let mut hot = vec![false; program.functions.len()];
    let mut all: Vec<Vec<usize>> = vec![Vec::new(); hot.len()];
    let mut next = Vec::new();
    for &i in defined {
        let (looped, mut once) = calls(&program.functions[i].body);
        next.extend_from_slice(&looped);
        once.extend(looped);
        all[i] = once;
    }
    for (c, clos) in program.closures.iter().enumerate() {
        if reach.closures[c] {
            next.extend(calls(&clos.func.body).0);
        }
    }
    for _ in 0..HOT_CALL_DEPTH {
        for i in std::mem::take(&mut next) {
            if !std::mem::replace(&mut hot[i], true) {
                next.extend_from_slice(&all[i]);
            }
        }
    }
    defined.iter().copied().filter(|&i| hot[i] && all[i].iter().all(|&f| small[f])).collect()
}

/// A diagnostic path that cannot successfully return. Allow preparation (e.g. formatting a
/// message) and exhaustive branches, but never classify by a name or by the mere presence of a
/// panic. Earlier returns, escaping control flow and loops stay conservative.
fn panic_path(block: &tir::Block) -> bool {
    use tir::ExprKind as K;
    use tir::visit::{Visit, walk_expr};
    struct Straight(bool);
    impl Visit for Straight {
        fn expr(&mut self, e: &tir::Expr) {
            self.0 &= !matches!(
                e.kind,
                K::Return(_)
                    | K::Break { .. }
                    | K::Continue(_)
                    | K::While(..)
                    | K::Loop(_)
                    | K::ForRange { .. }
                    | K::ForRangeValue { .. }
                    | K::ForArray { .. }
                    | K::ForSlice { .. }
                    | K::ForMap { .. }
            );
            if self.0 {
                walk_expr(self, e);
            }
        }
    }
    fn tail_panics(b: &tir::Block) -> bool {
        b.tail
            .as_deref()
            .or_else(|| match b.stmts.last()? {
                tir::Stmt::Expr(e) => Some(e),
                tir::Stmt::Let(..) => None,
            })
            .is_some_and(terminal)
    }
    fn terminal(e: &tir::Expr) -> bool {
        match &e.kind {
            K::Builtin(tir::Builtin::Panic, _) => true,
            K::Block(b) => tail_panics(b),
            K::If(_, a, Some(b)) => tail_panics(a) && terminal(b),
            K::Match(_, arms) => !arms.is_empty() && arms.iter().all(|a| terminal(&a.body)),
            _ => false,
        }
    }
    if !tail_panics(block) {
        return false;
    }
    let mut straight = Straight(true);
    straight.block(block);
    straight.0
}

/// Keep unit zero (entry point and runtime exports) hot. Do not move anything unless
/// there are both hot and cold definitions and enough units for each.
fn owners_by_tier(
    names: &[String],
    cold: &[bool],
    units: usize,
    level: crate::OptLevel,
) -> (Vec<usize>, Vec<crate::OptLevel>) {
    if units < 2 || !cold.contains(&true) || !cold.contains(&false) {
        let own = assign(names, units);
        let levels = vec![level; own.iter().max().map_or(1, |n| n + 1)];
        return (own, levels);
    }
    let hot_names: Vec<_> = names.iter().zip(cold).filter_map(|(name, &c)| (!c).then_some(name)).collect();
    let cold_names: Vec<_> = names.iter().zip(cold).filter_map(|(name, &c)| c.then_some(name)).collect();
    // One tiny panic leaf must not reserve several workers. Large sets of one-shot helpers should
    // not serialize into a single huge shard either. Counts, never statement sizes or thread counts,
    // decide the quota so same-shape body edits retain their symbols' buckets.
    let cold_quota = units
        .saturating_mul(cold_names.len())
        .div_ceil(names.len())
        .min(cold_names.len().div_ceil(32))
        .clamp(1, units - 1);
    let hot = assign(&hot_names, units - cold_quota);
    let first_cold = hot.iter().max().copied().unwrap_or(0) + 1;
    let cool = assign(&cold_names, cold_quota);
    let cold_units = cool.iter().max().copied().unwrap_or(0) + 1;
    let (mut h, mut c) = (hot.into_iter(), cool.into_iter());
    let own = cold
        .iter()
        .map(|&cold| {
            if cold {
                first_cold + c.next().expect("one assignment per cold definition")
            } else {
                h.next().expect("one assignment per hot definition")
            }
        })
        .collect();
    let mut levels = vec![level; first_cold];
    levels.resize(first_cold + cold_units, crate::OptLevel::O1);
    (own, levels)
}

/// The plan for `program`, or `None` when it is compiled as one module: the build reads the whole module, or the
/// program is one unit's size.
pub(crate) fn plan(program: &Program, sources: &SourceMap, module: &str, opts: &Options) -> Option<Plan> {
    if !eligible(opts) {
        return None;
    }
    let (owned, imported) =
        library_flags(program, opts.library_code, &opts.library_functions, opts.opt_level.optimized(), opts.library)
            .unwrap_or_default();
    let selection = Selection {
        program,
        library_code: opts.library_code,
        library: opts.library,
        owned: &owned,
        imported: &imported,
    };
    let archive = matches!(opts.library_code, LibraryCode::Build { .. });
    let reach = selection.reachable();
    let count = program.functions.len();
    let mut small = vec![false; count];
    let mut warm = vec![false; count];
    let mut local = vec![false; count];
    let mut defined = Vec::new();
    let mut size = 0;
    for (i, f) in program.functions.made() {
        // The public C wrapper and its private Carrot body both belong to the executable.
        // The archive only declares them: do not assign or inline their bodies here.
        if archive && f.exported {
            continue;
        }
        if !reach.functions[i] || selection.is_library_leaf(i) || imported.get(i).copied().unwrap_or(false) {
            continue;
        }
        let exprs = expressions(&f.body, usize::MAX);
        size += exprs;
        small[i] = exprs <= IMPORT_EXPRESSIONS;
        warm[i] = exprs <= HOT_IMPORT_EXPRESSIONS;
        local[i] = !f.exported
            && match opts.library_code {
                LibraryCode::Link => program.precompiled.as_ref().is_some_and(|p| p.owner(i).is_some()),
                LibraryCode::Build { .. } => !selection.is_own_library_function(i),
                LibraryCode::Inline => false,
            };
        defined.push(i);
    }
    for (c, clos) in program.closures.iter().enumerate() {
        if reach.closures[c] {
            size += expressions(&clos.func.body, usize::MAX);
        }
    }
    let instructions = size * TENTH_INSTRUCTIONS_PER_EXPRESSION / 10;
    let units = if archive {
        // Unlike the legacy path, no full LLVM module exists to measure. Estimate from TIR as for executables.
        // Cap at 16 here because each unit emits declarations for the whole archive and we must bound that work.
        unit_count(instructions.saturating_mul(2), defined.len(), opts.units)
    } else {
        unit_count(instructions, defined.len(), opts.units)
    };
    let mixed = opts.package_flags.iter().any(|f| f.opt_level.is_some());
    if units < 2 && !mixed {
        return None;
    }
    // An archive's units keep the narrow rule: the program that links it imports again.
    if !archive && matches!(opts.opt_level, crate::OptLevel::O2 | crate::OptLevel::O3) {
        for i in hot_leaves(program, &defined, &reach, &small) {
            small[i] |= warm[i];
        }
    }
    let mut plan = Plan {
        units,
        ir_keys: None,
        library_owned: owned,
        library_imported: imported,
        levels: Vec::new(),
        owner: vec![None; count],
        small,
        local,
        reach,
        prefix: opts.local_prefix.clone(),
    };
    let names: Vec<String> = defined.iter().map(|&i| plan.symbol(i, &program.functions[i])).collect();
    let tiered = opts.cold_units && !archive && matches!(opts.opt_level, crate::OptLevel::O2 | crate::OptLevel::O3);
    let cold = if tiered {
        let mut seeds = vec![false; count];
        for &i in &defined {
            let f = &program.functions[i];
            seeds[i] = !f.exported
                && program.main.is_none_or(|id| id.0 != i)
                && (program.static_init.is_some_and(|id| id.0 == i) || panic_path(&f.body));
        }
        if seeds.contains(&true) {
            // The plan owns the flags now, so the selection reads them from there.
            let selection = Selection {
                program,
                library_code: opts.library_code,
                library: opts.library,
                owned: &plan.library_owned,
                imported: &plan.library_imported,
            };
            let classified = selection.cold_dependencies(&seeds, &plan.reach);
            defined.iter().map(|&i| classified[i]).collect()
        } else {
            vec![false; defined.len()]
        }
    } else {
        vec![false; defined.len()]
    };
    let (owners, levels) = if mixed {
        // Keep the runtime and synthetic definitions at the build level. A
        // specialization belongs to its definition, independent of caller order.
        // Never import a body from a different optimization unit for inlining.
        plan.small.fill(false);
        let mut levels = vec![opts.opt_level];
        let owners = defined
            .iter()
            .map(|&i| {
                let file = std::path::Path::new(&sources.get(program.functions[i].span.file).path);
                let level = opts
                    .package_flags
                    .iter()
                    .find(|f| file.starts_with(&f.dir))
                    .and_then(|f| f.opt_level)
                    .unwrap_or(opts.opt_level);
                levels.iter().position(|l| *l == level).unwrap_or_else(|| {
                    levels.push(level);
                    levels.len() - 1
                })
            })
            .collect();
        (owners, levels)
    } else {
        owners_by_tier(&names, &cold, units, opts.opt_level)
    };
    for (&i, c) in defined.iter().zip(cold) {
        if c {
            plan.small[i] = false;
        }
    }
    plan.levels = levels;
    for (&i, &unit) in defined.iter().zip(&owners) {
        plan.owner[i] = Some(unit);
    }
    if (tiered || mixed) && std::env::var_os("CARROT_TRACE_UNIT_TIERS").is_some() {
        for (symbol, &unit) in names.iter().zip(&owners) {
            eprintln!("unit-tier {} -O{} {symbol}", unit + 1, plan.unit_level(unit).spelling());
        }
    }
    plan.units = owners.iter().copied().max().map_or(1, |last| last + 1);
    plan.ir_keys = crate::unit_ir::keys(program, sources, module, opts, &plan);
    Some(plan)
}

/// What one unit's lowering reports besides its object.
#[derive(Default)]
pub(crate) struct UnitInfo {
    pub(crate) compiled: Vec<usize>,
    pub(crate) level: Option<crate::OptLevel>,
    pub(crate) library_functions: Vec<String>,
    pub(crate) library_needs: Vec<String>,
    pub(crate) runs_tasks: bool,
    pub(crate) library_copies: usize,
}

/// Lowers and compiles every unit of `plan` with up to `opts.jobs` threads, and writes their objects next to
/// `object` (`split::unit_path`). Returns the objects in unit order.
pub(crate) fn emit(
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    object: &Path,
    opts: &Options,
    plan: &Plan,
) -> Result<Emitted, String> {
    let paths: Vec<PathBuf> = (0..plan.units).map(|index| unit_path(object, index)).collect();
    let results: Mutex<Vec<Option<(UnitResult, UnitInfo)>>> = Mutex::new((0..plan.units).map(|_| None).collect());
    let next = AtomicUsize::new(0);
    let workers = crate::unit_workers(opts.jobs, plan.units);
    let shared = Shared((program, sources));
    // The units' threads may make lazy entries of the program; meanwhile that happens under the loading lock.
    let readers = tir::lazy::shared_readers();
    let compile = || {
        std::thread::scope(|scope| -> Result<(), String> {
            let mut handles = Vec::new();
            for worker in 0..workers {
                let handle = std::thread::Builder::new()
                    .name(format!("carrot-cgu-{worker}"))
                    .stack_size(UNIT_STACK)
                    .spawn_scoped(scope, || {
                        loop {
                            let _slot = carrot_jobs::heavy_worker();
                            let index = next.fetch_add(1, Ordering::Relaxed);
                            if index >= plan.units {
                                break;
                            }
                            let started = Instant::now();
                            let mut info = UnitInfo::default();
                            let (program, sources) = shared.get();
                            let result =
                                emit_unit(program, sources, module_name, opts, plan, index, &paths[index], &mut info);
                            let entry = ((result, started.elapsed()), info);
                            results.lock().expect("a unit thread panicked")[index] = Some(entry);
                        }
                    })
                    .map_err(|e| format!("cannot start a code generation thread: {e}"))?;
                handles.push(handle);
            }
            for handle in handles {
                if handle.join().is_err() {
                    return Err("a code generation thread panicked".to_string());
                }
            }
            Ok(())
        })
    };
    carrot_jobs::waiting(compile)?;
    drop(readers);
    finalize(program, opts, paths, results.into_inner().expect("a unit thread panicked"), None)
}

/// Combines the per-unit results of a partitioned build into an [`Emitted`].
pub(crate) fn finalize(
    program: &Program,
    opts: &Options,
    paths: Vec<PathBuf>,
    results: Vec<Option<(UnitResult, UnitInfo)>>,
    shared: Option<&crate::share::Shared>,
) -> Result<Emitted, String> {
    let mut emitted = Emitted { objects: paths, ..Default::default() };
    let mut keys = std::collections::HashSet::new();
    let mut compiled = std::collections::BTreeSet::new();
    let mut defines = std::collections::BTreeSet::new();
    let mut needs = std::collections::BTreeSet::new();
    for entry in results {
        let ((result, took), info) = entry
            .unwrap_or(((Err("a codegen unit was not compiled".to_string()), Duration::ZERO), UnitInfo::default()));
        keys.extend(result?);
        emitted.unit_times.push(took);
        emitted.unit_levels.push(info.level.unwrap_or(opts.opt_level));
        compiled.extend(info.compiled);
        defines.extend(info.library_functions);
        needs.extend(info.library_needs);
        emitted.runs_tasks |= info.runs_tasks;
        emitted.library_copies += info.library_copies;
    }
    if let Some(cache) = &opts.object_cache {
        cache.prune(&keys);
        if !matches!(opts.library_code, LibraryCode::Build { .. }) {
            crate::unit_ir::prune_slots(
                cache,
                emitted.objects.len(),
                crate::unit_ir::Limits::configured(emitted.objects.len()),
            );
        }
    }
    if opts.library_code != LibraryCode::Inline {
        emitted.compiled = compiled.into_iter().collect();
        // In the order of the program's functions, as one module lists them.
        let order: std::collections::HashMap<&str, usize> =
            program.functions.made().map(|(i, f)| (f.name.as_str(), i)).collect();
        let mut needs: Vec<String> = needs.into_iter().collect();
        needs.sort_by_key(|name| order.get(name.as_str()).copied().unwrap_or(usize::MAX));
        emitted.library_needs = needs;
        if matches!(opts.library_code, LibraryCode::Build { .. }) {
            let mut defines: Vec<String> = defines.into_iter().collect();
            defines.sort_by_key(|name| order.get(name.as_str()).copied().unwrap_or(usize::MAX));
            emitted.library_functions = defines;
            emitted.direct_archive_units = emitted.objects.len();
            debug_assert_eq!(
                crate::library_defines(program, opts),
                emitted.library_functions,
                "pure-TIR library_defines diverged from direct archive members"
            );
            let names: Vec<_> = emitted.library_functions.iter().chain(&emitted.library_needs).cloned().collect();
            emitted.library_uses = uses_among(program, &names);
            emitted.library_uses.truncate(emitted.library_functions.len());
            // A function that jumps to another uses it, and with it what that one uses.
            if let Some(shared) = shared {
                emitted.shared_functions = shared.count();
                let places: std::collections::HashMap<String, usize> =
                    names.iter().enumerate().map(|(i, name)| (format!("carrot.{name}"), i)).collect();
                for (from, name) in emitted.library_functions.iter().enumerate() {
                    let compiled = shared.compiled_for(&format!("carrot.{name}"));
                    if let Some(&to) = compiled.and_then(|symbol| places.get(symbol))
                        && !emitted.library_uses[from].contains(&to)
                    {
                        emitted.library_uses[from].push(to);
                    }
                }
            }
        }
    }
    Ok(emitted)
}

/// Read-only access to the program for the units' threads.
///
/// The typed program is not `Sync` as a type: its tables are [`carrot_tir::LazyVec`]s whose entries a library's
/// decoder makes on first read, and the decoders hold `Rc` state. Sharing it is sound because nothing else is shared: the
/// types inside it use `Arc`; while the threads run ([`tir::lazy::shared_readers`]) an entry not made yet is made under
/// `carrot_tir`'s loading lock, one thread at a time, which is the only time the decoders' `Rc` state is touched; and
/// the program is borrowed shared while the threads run, so nothing changes it.
struct Shared<T>(T);

impl<T: Copy> Shared<T> {
    /// The shared value. A method, so a thread's closure captures the whole wrapper and not the field.
    fn get(&self) -> T {
        self.0
    }
}

// SAFETY: see the type's documentation; `T` is a pair of shared references to the program and its sources.
unsafe impl<T> Sync for Shared<T> {}

/// Lowers unit `index` of `plan` into a module of its own and compiles it to `path`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_unit(
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    opts: &Options,
    plan: &Plan,
    index: usize,
    path: &Path,
    info: &mut UnitInfo,
) -> Result<Option<String>, String> {
    let level = plan.unit_level(index);
    info.level = Some(level);
    let cached = plan.ir_keys.as_ref().and_then(|k| opts.object_cache.as_ref().map(|c| (c, &k.entries[index])));
    let limits = plan.ir_keys.as_ref().map(|k| k.limits).unwrap_or_default();
    let mut receipt = cached
        .and_then(|(c, key)| crate::unit_ir::receipt::load(c, index, key, program.functions.len(), limits.receipt));
    let mut corrupt = None;
    if let Some((c, r)) = opts.object_cache.as_ref().zip(receipt.as_ref()) {
        match r.fetch(c, path) {
            crate::unit_ir::receipt::Fetch::Hit => {
                let r = receipt.take().expect("a validated receipt just matched");
                *info = r.info;
                info.level = Some(level);
                if std::env::var_os("CARROT_TRACE_UNIT_IR").is_some() {
                    eprintln!("unit-ir hit {index} (verified object)");
                }
                return Ok(Some(r.original));
            }
            crate::unit_ir::receipt::Fetch::Damaged => {
                corrupt = Some(r.original.clone());
            }
            crate::unit_ir::receipt::Fetch::Missing => {}
        }
    }
    let machine = crate::target_machine(level, opts.target_cpu)?;
    let context = Context::create();
    if let Some((c, key)) = cached
        && let Some(bytes) = crate::unit_ir::read(c, index, key, limits.bitcode)
        && let original = c.key(&bytes, level.spelling(), &machine.get_triple().as_str().to_string_lossy())
        // A linked job needs the exact same auxiliary outputs as fresh lowering. A stale
        // manifest, mismatched object key, or absent summary forces a normal rebuild.
        && (opts.library_code == LibraryCode::Inline || receipt.as_ref().is_some_and(|r| r.original == original))
        && let Ok(module) = inkwell::module::Module::parse_bitcode_from_buffer(
            &inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(&bytes, module_name), &context,
        )
        && module.get_triple() == machine.get_triple()
        && module.verify().is_ok()
    {
        if let Some(r) = receipt.take() {
            *info = r.info;
            info.level = Some(level);
        }
        if std::env::var_os("CARROT_TRACE_UNIT_IR").is_some() {
            eprintln!("unit-ir hit {index} (bitcode)");
        }
        return publish_cached(
            c,
            index,
            key,
            &module,
            &machine,
            level,
            path,
            original,
            corrupt.as_deref(),
            info,
            limits.receipt,
        );
    }
    if cached.is_some() && std::env::var_os("CARROT_TRACE_UNIT_IR").is_some() {
        eprintln!("unit-ir lower {index}");
    }
    let module = lower(&context, program, sources, module_name, opts, plan, index, &machine, info)?;
    if let LibraryCode::Build { layer, .. } = opts.library_code {
        crate::split::separate_functions(&module, layer);
    }
    verify(&module, index)?;
    if let Some((c, key)) = cached {
        let buffer = module.write_bitcode_to_memory();
        let bytes = buffer.as_slice();
        crate::unit_ir::write(c, index, key, bytes, limits.bitcode);
        let original = c.key(bytes, level.spelling(), &machine.get_triple().as_str().to_string_lossy());
        return publish_cached(
            c,
            index,
            key,
            &module,
            &machine,
            level,
            path,
            original,
            corrupt.as_deref(),
            info,
            limits.receipt,
        );
    }
    crate::split::compile_unit(&module, &machine, level, path, opts.object_cache.as_ref())
}

/// Lowers unit `index` of `plan` into a module, up to what splitting it into objects needs.
#[allow(clippy::too_many_arguments)]
fn lower<'ctx>(
    context: &'ctx Context,
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    opts: &Options,
    plan: &Plan,
    index: usize,
    machine: &inkwell::targets::TargetMachine,
    info: &mut UnitInfo,
) -> Result<inkwell::module::Module<'ctx>, String> {
    let module = context.create_module(module_name);
    module.set_triple(&machine.get_triple());
    module.set_data_layout(&machine.get_target_data().get_data_layout());
    let level = plan.unit_level(index);
    let debug = opts.debug.then(|| {
        let first = sources.first().map(|(_, source)| match source.path.rfind(['/', '\\']) {
            Some(i) => (source.path[i + 1..].to_string(), source.path[..i].to_string()),
            None => (source.path.clone(), ".".to_string()),
        });
        crate::emit::DebugInfo::new(&module, level.optimized(), first)
    });
    let mut cg = crate::new_codegen(context, &module, machine, program, sources, opts, debug, level)?;
    cg.partition = Some((plan, index));
    cg.program()?;
    cg.finish_debug();
    if opts.library_code != LibraryCode::Inline {
        info.compiled = cg.compiled_functions().to_vec();
        info.library_copies = cg.library_copies();
        info.library_needs = cg.needed_library_functions();
        if matches!(opts.library_code, LibraryCode::Build { .. }) {
            info.library_functions = cg.compiled_library_functions();
        }
        if index == 0 {
            info.runs_tasks = cg.reaches_task_worker();
        }
    }
    let import_library = cg.import_library;
    drop(cg);
    let exported: std::collections::HashSet<String> =
        program.functions.made().filter(|(_, f)| f.exported).map(|(_, f)| f.name.clone()).collect();
    let carrot: std::collections::HashSet<String> = program.functions.made().map(|(i, f)| plan.symbol(i, f)).collect();
    crate::legalize::legalize_large_aggregates(&module, &exported, &carrot, !plan.unit_level(index).optimized());
    crate::add_unwind_tables(&module, opts.debug);
    crate::add_codegen_attributes(&module, plan.unit_level(index), opts.target_cpu);
    module
        .run_passes(
            crate::cleanup_passes(opts.library_code, import_library),
            machine,
            inkwell::passes::PassBuilderOptions::create(),
        )
        .map_err(|e| e.to_string_lossy().to_string())?;
    Ok(module)
}

fn verify(module: &inkwell::module::Module<'_>, index: usize) -> Result<(), String> {
    if crate::verify_ir() {
        module
            .verify()
            .map_err(|e| format!("LLVM verification of codegen unit {index} failed:\n{}", e.to_string_lossy()))?;
    }
    Ok(())
}

/// A lowered unit of an archive, before it is known which of its functions the archive compiles once for several
/// (`share.rs`). The module waits as bitcode, so that any thread can go on with it.
pub(crate) struct Lowered {
    pub(crate) bitcode: Vec<u8>,
    pub(crate) bodies: Vec<crate::share::Body>,
    pub(crate) info: UnitInfo,
    pub(crate) took: Duration,
}

/// The first half of [`emit_unit`] for an archive that shares identical functions.
pub(crate) fn lower_unit(
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    opts: &Options,
    plan: &Plan,
    index: usize,
) -> Result<Lowered, String> {
    let started = Instant::now();
    let level = plan.unit_level(index);
    let mut info = UnitInfo { level: Some(level), ..Default::default() };
    let machine = crate::target_machine(level, opts.target_cpu)?;
    let context = Context::create();
    let module = lower(&context, program, sources, module_name, opts, plan, index, &machine, &mut info)?;
    let bodies = crate::share::bodies(&module.print_to_string().to_string_lossy());
    let bitcode = module.write_bitcode_to_memory().as_slice().to_vec();
    Ok(Lowered { bitcode, bodies, info, took: started.elapsed() })
}

/// The second half: leaves out what `shared` says is compiled elsewhere, and compiles the rest to `path`.
pub(crate) fn compile_lowered(
    bitcode: &[u8],
    shared: &crate::share::Shared,
    opts: &Options,
    plan: &Plan,
    index: usize,
    path: &Path,
) -> Result<Option<String>, String> {
    let level = plan.unit_level(index);
    let machine = crate::target_machine(level, opts.target_cpu)?;
    let context = Context::create();
    let buffer = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range(bitcode, "carrot-unit");
    let module = inkwell::module::Module::parse_bitcode_from_buffer(&buffer, &context)
        .map_err(|e| e.to_string_lossy().to_string())?;
    crate::share::apply(&module, shared, index);
    if let LibraryCode::Build { layer, .. } = opts.library_code {
        crate::split::separate_functions(&module, layer);
    }
    verify(&module, index)?;
    crate::split::compile_unit(&module, &machine, level, path, opts.object_cache.as_ref())
}

/// Never feed a known-damaged object back through the ordinary unchecked object fast path.
/// If replacement is blocked, the staged object is still a valid fresh build.
#[allow(clippy::too_many_arguments)]
fn publish_cached(
    c: &crate::ObjectCache,
    index: usize,
    key: &[u8; 32],
    module: &inkwell::module::Module<'_>,
    machine: &inkwell::targets::TargetMachine,
    level: crate::OptLevel,
    path: &Path,
    original: String,
    corrupt: Option<&str>,
    info: &UnitInfo,
    receipt_limit: usize,
) -> Result<Option<String>, String> {
    if corrupt == Some(&original) {
        crate::split::compile_unit_keyed(module, machine, level, path, None, None)?;
        c.store(&original, path);
    } else {
        crate::split::compile_unit_keyed(module, machine, level, path, Some(c), Some(original.clone()))?;
    }
    crate::unit_ir::receipt::store(c, index, key, &original, path, info, receipt_limit);
    Ok(Some(original))
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_diag::{FileId, Span};
    use tir::{Expr, ExprKind, Ty};

    fn span() -> Span {
        Span::new(FileId(0), 0, 0)
    }

    fn expr(kind: ExprKind) -> Expr {
        Expr { kind, ty: Ty::Unit, span: span() }
    }

    fn block(tail: Expr) -> tir::Block {
        tir::Block { stmts: Vec::new(), tail: Some(Box::new(tail)), close: span() }
    }

    #[test]
    fn cold_definitions_are_separate_from_hot_entry_and_symbol_hash_is_stable() {
        let names = ["main", "panic", "tiny", "init"].map(String::from);
        let cold = [false, true, false, true];
        let (owners, levels) = owners_by_tier(&names, &cold, 3, crate::OptLevel::O3);
        assert_eq!(owners[1], owners[3]);
        assert_eq!(levels[owners[1]], crate::OptLevel::O1);
        assert_eq!(levels[owners[0]], crate::OptLevel::O3);
        assert_eq!(levels[owners[2]], crate::OptLevel::O3);
        assert_eq!(owners_by_tier(&names, &cold, 3, crate::OptLevel::O3), (owners, levels));
        let (owners, levels) = owners_by_tier(&names, &[false; 4], 3, crate::OptLevel::O2);
        assert_eq!(owners, assign(&names, 3));
        assert!(levels.iter().all(|l| *l == crate::OptLevel::O2));
    }

    #[test]
    fn a_panic_must_dominate_every_successful_exit() {
        let panic = || expr(ExprKind::Builtin(tir::Builtin::Panic, vec![]));
        let both = || expr(ExprKind::If(Box::new(expr(ExprKind::Bool(true))), block(panic()), Some(Box::new(panic()))));
        assert!(panic_path(&block(both())));
        let mut prepared = block(both());
        prepared.stmts.push(tir::Stmt::Expr(expr(ExprKind::Int(123))));
        assert!(panic_path(&prepared));
        prepared.stmts.push(tir::Stmt::Expr(expr(ExprKind::Return(None))));
        assert!(!panic_path(&prepared));
        assert!(!panic_path(&block(expr(ExprKind::If(Box::new(expr(ExprKind::Bool(true))), block(panic()), None)))));
        let mut forever = block(panic());
        forever.stmts.push(tir::Stmt::Expr(expr(ExprKind::Loop(block(expr(ExprKind::Unit))))));
        assert!(!panic_path(&forever));
    }

    #[test]
    fn cold_heavy_input_uses_multiple_buckets_that_do_not_depend_on_source_order() {
        let names = (0..256).map(|i| format!("function{i}")).collect::<Vec<_>>();
        let cold = (0..256).map(|i| i >= 128).collect::<Vec<_>>();
        let (map, levels) = owners_by_tier(&names, &cold, 8, crate::OptLevel::O3);
        assert_eq!(levels, [vec![crate::OptLevel::O3; 4], vec![crate::OptLevel::O1; 4]].concat());
        for (i, &unit) in map.iter().enumerate() {
            assert_eq!(levels[unit] == crate::OptLevel::O1, cold[i]);
        }
        let mut rev_names = names;
        rev_names.reverse();
        let mut rev_cold = cold;
        rev_cold.reverse();
        let (mut reversed, rev_levels) = owners_by_tier(&rev_names, &rev_cold, 8, crate::OptLevel::O3);
        reversed.reverse();
        assert_eq!((map, levels), (reversed, rev_levels));
    }

    #[test]
    fn a_call_in_a_loop_is_told_from_a_call_that_runs_once() {
        let call = |f: usize| expr(ExprKind::Call(tir::FuncId(f), vec![], vec![]));
        let mut body = block(expr(ExprKind::While(Box::new(call(1)), block(call(2)))));
        body.stmts.push(tir::Stmt::Expr(call(3)));
        assert_eq!(calls(&body), (vec![1, 2], vec![3]));
        let nested = block(expr(ExprKind::Loop(block(expr(ExprKind::Loop(block(call(4))))))));
        assert_eq!(calls(&nested), (vec![4], vec![]));
    }

    #[test]
    fn an_array_of_literals_is_one_expression() {
        // A `const` made by `embed` is an array of one literal per byte: a constant, not code to split.
        let bytes = expr(ExprKind::Array((0..65_536).map(|i| expr(ExprKind::Int(i % 251))).collect()));
        assert_eq!(expressions(&block(bytes), usize::MAX), 1);
        let computed = expr(ExprKind::Array(vec![expr(ExprKind::Int(1)), expr(ExprKind::Local(tir::LocalId(0)))]));
        assert_eq!(expressions(&block(computed), usize::MAX), 3, "an array with code in it counts its elements");
    }
}
