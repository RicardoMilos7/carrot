//! LLVM code generation from the typed tree.
//!
//! Representation: integers are `iN` (`isize` and `usize` are pointer-sized), `char` is `i32`, `bool` is `i1`, `str`
//! is `{ ptr, usize }`, `String` uses three words (inline UTF-8 or heap pointer/length/capacity), `Heap<T>` is a `malloc`ed `ptr` to a `T`, arrays
//! are LLVM arrays, and `Option<T>` is `{ i1 is_some, T }`. Tuples and structs are LLVM structs with one member per
//! field, in declaration order (a field without a value, such as `()`, is an empty struct, so member indices are
//! field indices). An enum is `{ i32 tag, [N x iA] payload }`, where the payload is sized and aligned for the largest
//! variant and is read through a pointer as the variant's own struct of fields. An `any I` box is
//! `{ ptr data, ptr vtable }`, where `data` is a `malloc`ed concrete value and `vtable` points at a private constant
//! `{ i64 type_id, ptr drop, ptr method... }` table (`spec/existentials.md`). `()` and `!` have no value.
//!
//! **Ownership.** Values are owned by exactly one place: a local, a parameter, a field, or a temporary. A move reads
//! the value and leaves the source uninitialized. The move checker records every place a function reads in a move
//! context (`tir::Function::moved`); code generation gives each such place a runtime `i1` drop flag in a stack slot, set
//! when the place is initialized and cleared by a move. Every drop site — the end of a scope, an overwritten assignment
//! (DR4), the end of a statement for temporaries (DR5), and every early exit (DR6) — checks the flag of each tracked
//! path and drops a partially moved aggregate field by field (DR7). Writing a place sets its flags again.
//!
//! Drop and clone glue live in internal functions (`carrot.drop.N`, `carrot.clone.N`). A type that contains itself
//! through a `Heap` gets its glue declared before a body is generated, so recursion terminates. `Heap.new` allocates,
//! moving the value out of a `Heap` frees the allocation (MV6), and a `String` frees its buffer from its drop glue.
//!
//! A `&mut self` receiver is passed by address: the callee's `self` local uses the caller's place as its storage.
//! Functions are internal and named `carrot.<name>`. The module also defines the process entry point `main`, which
//! calls the program's `main`, and the runtime (output, string allocation and conversions, heap allocation, and the
//! panic path), generated as IR that calls libc (see `runtime.rs`).
//!
//! Every function starts with an `entry` block that holds only stack slots and their initialization, and branches to
//! the body. After a terminator (`return`, `break`, a panic, ...) code generation continues in a fresh block without
//! predecessors, so the rest of the tree can be generated without special cases.
#[cfg(all(feature = "cranelift", target_os = "linux"))]
pub mod clif_test_jit;
#[cfg(feature = "cranelift")]
pub mod cranelift;

mod alloccache;
mod asciirt;
mod browserrt;
mod cache;
mod cache_record;
#[cfg(feature = "cranelift")]
mod clif_leaf;
mod cpu;
mod cpurt;
mod hashrt;
#[cfg(test)]
mod native_test_image;
mod unit_ir;
pub use cpu::CpuBaseline;
mod emit;
mod legalize;
mod parallel;
mod partition;
pub mod perf_metrics;
mod platform;
mod profrt;
mod runtime;
mod runtime_abi;
mod safety_report;
mod share;
mod split;
mod stringrt;
mod taskrt;

pub use emit::library_code::library_defines;
pub use parallel::{CodegenWorkKind, CodegenWorkTiming, CompileJob, emit_batch, emit_batch_with_timings};

use carrot_diag::SourceMap;
use carrot_tir::Program;
use inkwell::OptimizationLevel;
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::targets::{CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetMachine, TargetTriple};
use std::path::{Path, PathBuf};

pub use split::{MAX_UNITS, UNIT_INSTRUCTIONS};

/// Independent archive-member lowering is the default for native, Wasm and mobile builds. A
/// consuming build can still require whole-module codegen; a policy request never overrides that.
/// The old experimental switch remains an alias, with the stable spelling taking precedence.
pub fn direct_archives_requested() -> bool {
    let mode =
        std::env::var_os("CARROT_DIRECT_ARCHIVES").or_else(|| std::env::var_os("CARROT_EXPERIMENTAL_DIRECT_ARCHIVES"));
    archive_policy(
        carrot_tir::target::current(),
        carrot_tir::target::Target::host(),
        std::env::var_os("CARROT_WHOLE_MODULE").is_some(),
        mode.as_deref(),
    )
}

fn archive_policy(
    target: carrot_tir::target::Target,
    host: carrot_tir::target::Target,
    whole: bool,
    mode: Option<&std::ffi::OsStr>,
) -> bool {
    use carrot_tir::target::Os;
    !whole
        && mode.is_none_or(|value| value == "1")
        && (target == host || target.is_wasm() || matches!(target.os, Os::Android | Os::Ios | Os::IosSimulator))
}

/// About this many instructions make one member of the library archive, and the most members it has.
const LIBRARY_UNIT_INSTRUCTIONS: usize = 4_000;
const MAX_LIBRARY_UNITS: usize = 64;

/// The optimization level a build asks for (`spec/profiles.md`): numeric levels optimize for speed; `Os` and `Oz` optimize for size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OptLevel {
    /// No optimization pipeline.
    #[default]
    None,
    O1,
    O2,
    O3,
    Os,
    Oz,
}

impl OptLevel {
    /// The level a profile's `opt-level` names, or `None` for anything else.
    pub fn from_number(number: i64) -> Option<OptLevel> {
        match number {
            0 => Some(OptLevel::None),
            1 => Some(OptLevel::O1),
            2 => Some(OptLevel::O2),
            3 => Some(OptLevel::O3),
            _ => None,
        }
    }

    /// Canonical flag spelling. It is also stored in all LLVM pipeline and artifact keys.
    pub fn spelling(self) -> &'static str {
        match self {
            Self::None => "0",
            Self::O1 => "1",
            Self::O2 => "2",
            Self::O3 => "3",
            Self::Os => "s",
            Self::Oz => "z",
        }
    }

    /// Since LLVM 23, `default<Os>` and `default<Oz>` are fatal errors. The supported
    /// size pipelines use O2 plus optsize/minsize on definitions (see `add_codegen_attributes`).
    pub fn pipeline(self) -> String {
        let level = match self {
            Self::Os | Self::Oz => "2",
            _ => self.spelling(),
        };
        format!("default<O{level}>")
    }

    /// Whether anything optimizes.
    pub fn optimized(self) -> bool {
        self != OptLevel::None
    }
}

/// A package's own overflow and debug-assertion settings (`[profile.<name>.package.<package>]`). The first entry
/// whose directory is a prefix of a function's source file applies; a file no entry matches uses the profile's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageFlags {
    pub opt_level: Option<OptLevel>,
    pub dir: PathBuf,
    pub overflow_checks: bool,
    pub debug_assertions: bool,
}

pub use cache::ObjectCache;

pub struct Options {
    /// The optimization level (`spec/profiles.md`).
    pub opt_level: OptLevel,
    /// Portable by default; a named CPU is an explicit minimum ISA for the whole program.
    pub target_cpu: CpuBaseline,
    /// Allow a separate O1 shard for proven one-shot/always-panicking functions in O2/O3 executables.
    pub cold_units: bool,
    /// Keep `debug_assert*` (`spec/stdlib.md`).
    pub debug_assertions: bool,
    /// Panic on integer overflow (`spec/memory-rules.md`).
    pub overflow_checks: bool,
    /// Per-package overrides of the two flags above (`--profile`, `spec/profiles.md`, BP7).
    pub package_flags: Vec<PackageFlags>,
    /// Also write the LLVM IR as text to this path.
    pub emit_ir: Option<std::path::PathBuf>,
    /// Write the unoptimized IR to this path for the driver's `--pgo-use` pipeline.
    pub pgo_ir: Option<std::path::PathBuf>,
    /// Emit source-level debug information (`-g`).
    pub debug: bool,
    /// Write LLVM bitcode instead of an object file, for link-time optimization.
    pub bitcode: bool,
    /// Add profile instrumentation (`instrprof`) so the program writes a profile when it runs.
    pub instrument: bool,
    /// How many threads compile codegen units at once; 0 uses the machine's parallelism (`-j`).
    pub jobs: usize,
    /// Split into exactly this many codegen units instead of choosing by size (`CARROT_CODEGEN_UNITS`). Bitcode,
    /// instrumentation, the `--pgo-use` IR, and every inspection output below always use one unit.
    pub units: Option<usize>,
    /// `units` comes from `CARROT_CODEGEN_UNITS`, which splits the whole program, its libraries' code included, so the
    /// library archives are not linked. A profile's `codegen-units` leaves them alone.
    pub forced_units: bool,
    /// Also write the LLVM IR the backend sees, after the profile's optimization pipeline, as text
    /// (`--emit=llvm-ir-opt`, `carrot asm --llvm`).
    pub emit_opt_ir: Option<PathBuf>,
    /// Inspect surviving codegen checks in the final optimized module, without running it.
    pub safety_report: Option<PathBuf>,
    /// Collect deterministic runtime operation counts for test/bench probes only.
    pub runtime_metrics: bool,
    /// Also write the optimized module as LLVM bitcode (`--emit=llvm-bc`).
    pub emit_bitcode: Option<PathBuf>,
    /// Also write the program's assembly (`--emit=asm`, `carrot asm`). With debug information the text carries
    /// the `.loc` line table, which `carrot asm` uses to interleave source lines.
    pub emit_asm: Option<PathBuf>,
    /// The assembly dialect of `emit_asm`. Only x86 has two; asking for either on another processor is an error.
    pub asm_syntax: AsmSyntax,
    /// The sanitizers to instrument for (`--sanitize`, `spec/sanitizers.md`) and libFuzzer's coverage
    /// (`carrot fuzz`, `spec/fuzz.md`). An instrumented program is always one codegen unit.
    pub sanitize: Sanitizers,
    /// Keep each codegen unit's object under a hash of its module and reuse it when a later build produces the same
    /// module (`spec/target.md`, TG11-TG16). Ignored by every build that always uses one unit for its own reasons
    /// (bitcode, instrumentation, and the inspection outputs).
    pub object_cache: Option<ObjectCache>,
    /// Where the checked libraries' functions are compiled (`spec/ctlib.md`, CL14).
    pub library_code: LibraryCode,
    /// The functions the linked archives define, those of the earlier libraries when an archive is built
    /// ([`Emitted::library_functions`]).
    pub library_functions: std::collections::HashSet<String>,
    /// Checked functions whose native bodies are in the test sidecar passed to the final link.
    /// The caller must supply the matching declarations and object from the SAME checked program.
    pub test_sidecar: std::sync::Arc<std::collections::BTreeMap<usize, String>>,
    /// A Cranelift JIT child owns bounded indexed dispatch among ordinary test wrappers.
    pub jit_test_dispatch: bool,
    /// What the names of the module's local symbols start with once it is split: an archive needs one no other object
    /// of a program has.
    pub local_prefix: String,
    /// Build a library rather than a program (`spec/library.md`, LB5 and LB6): no entry point, the static initializer
    /// runs when the object is loaded, every function that is not an exported `c fn` is local, and the
    /// plain allocator is used, as in a program.
    pub library: bool,
    /// Emit the plain allocator in a dependency archive destined for a shared library.
    /// An executable may cache heap blocks per thread; an unloadable image must never register allocator
    /// callbacks in the host or retain a thread-local allocator cache after the image is closed.
    pub shared_library_runtime: bool,
    /// Install the allocation-profiling tracking allocator as the default allocator (`carrot run --profile-alloc`).
    pub profile_alloc: bool,
    /// Link the CPU sampling profiler runtime and force frame pointers on every function (`carrot profile`).
    pub profile_cpu: bool,
}

impl Default for Options {
    /// The `dev` profile: no optimization, debug assertions and overflow checks on, nothing else.
    fn default() -> Options {
        Options {
            opt_level: OptLevel::None,
            target_cpu: CpuBaseline::GENERIC,
            cold_units: false,
            debug_assertions: true,
            overflow_checks: true,
            package_flags: Vec::new(),
            library_code: LibraryCode::Inline,
            library_functions: Default::default(),
            test_sidecar: Default::default(),
            jit_test_dispatch: false,
            local_prefix: "carrot.cgu".to_string(),
            library: false,
            shared_library_runtime: false,
            profile_alloc: false,
            profile_cpu: false,
            emit_ir: None,
            pgo_ir: None,
            debug: false,
            bitcode: false,
            instrument: false,
            jobs: 0,
            units: None,
            forced_units: false,
            emit_opt_ir: None,
            safety_report: None,
            runtime_metrics: false,
            emit_bitcode: None,
            emit_asm: None,
            asm_syntax: AsmSyntax::Default,
            sanitize: Sanitizers::default(),
            object_cache: None,
        }
    }
}

/// Where the functions of a program's checked libraries ([`carrot_tir::Precompiled`]) are compiled (`spec/ctlib.md`,
/// CL14).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LibraryCode {
    /// With the program, as any other function of it.
    #[default]
    Inline,
    /// Not here: the program is linked with the archives [`LibraryCode::Build`] made.
    Link,
    /// The archive of one library, at place `layer` of the program's chain: the program is the library's own, and the
    /// objects hold its code, and the runtime in the first library's. `checking` selects the allocator of `carrot
    /// test` (`spec/allocators.md`, AL9).
    Build { checking: bool, layer: usize },
}

/// Whether the runtime of `program` uses the checking allocator: a `carrot test` build (`spec/allocators.md`, AL9).
pub fn uses_checking_allocator(program: &Program) -> bool {
    program.main.is_none() && program.benches.is_empty() && program.fuzz_target.is_none()
}

/// Whether no function of the program's own has the name of one in `library_functions`, which the archives of its
/// libraries define: one symbol could then mean two functions.
pub fn symbols_are_apart(program: &Program, library_functions: &std::collections::HashSet<String>) -> bool {
    let Some(precompiled) = &program.precompiled else { return true };
    let mut own =
        program.functions.made().filter(|(i, f)| !f.symbolic && !f.exported && precompiled.owner(*i).is_none());
    own.all(|(_, f)| !library_functions.contains(&f.name))
}

impl Options {
    /// Whether a build with these options may link `program` with the library archives. The others instrument or print
    /// the whole module.
    pub fn can_link_library_code(&self, program: &Program) -> bool {
        std::env::var_os("CARROT_NO_LIBRARY_CODE").is_none()
            && program.precompiled.is_some()
            && self.package_flags.is_empty()
            && !self.forced_units
            && !(self.debug || self.instrument)
            // The linker optimizes the whole program, so it gets what the program reaches and not whole libraries.
            && !self.bitcode
            && !(self.profile_alloc || self.profile_cpu)
            && !(self.sanitize.instruments() || self.sanitize.needs_runtime())
            && self.emit_ir.is_none()
            && self.pgo_ir.is_none()
            && !self.runtime_metrics
            && self.safety_report.is_none()
            && self.emit_opt_ir.is_none()
            && self.emit_bitcode.is_none()
            && self.emit_asm.is_none()
            && program.fuzz_target.is_none()
            // The runtime calls this hook, and the archive's runtime was compiled without it.
            && !program.functions.made().any(|(_, f)| f.exported && matches!(f.name.as_str(), "carrot_before_panic" | "carrot_write_panic_context"))
    }
}

/// What `--sanitize` and `carrot fuzz` instrument. `leak` adds no instrumentation (the runtime finds leaks from the
/// allocator alone), so only the linker sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sanitizers {
    pub address: bool,
    pub thread: bool,
    pub leak: bool,
    pub undefined: bool,
    /// libFuzzer's coverage feedback: inline 8-bit edge counters, the PC table, and comparison tracing.
    pub fuzzer: bool,
}

impl Sanitizers {
    /// Whether anything changes the generated code.
    pub fn instruments(&self) -> bool {
        self.address || self.thread || self.undefined || self.fuzzer
    }

    /// Whether the link needs a sanitizer runtime library. `undefined` is checks in the generated code that panic
    /// like any other run-time check, so it needs none.
    pub fn needs_runtime(&self) -> bool {
        self.address || self.thread || self.leak || self.fuzzer
    }

    /// The `-fsanitize=` list of the link, in a fixed order; empty when nothing is linked.
    pub fn link_list(&self) -> String {
        let mut names = Vec::new();
        if self.fuzzer {
            names.push("fuzzer");
        }
        if self.address {
            names.push("address");
        }
        if self.thread {
            names.push("thread");
        }
        if self.leak {
            names.push("leak");
        }
        names.join(",")
    }
}

/// The assembly dialect `--emit=asm` and `carrot asm` print.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AsmSyntax {
    /// The target's own default (AT&T on x86).
    #[default]
    Default,
    Intel,
    Att,
}

/// The version of the LLVM library the compiler was linked against, as `major.minor.patch`.
pub fn llvm_version() -> String {
    let (mut major, mut minor, mut patch) = (0u32, 0u32, 0u32);
    // SAFETY: `LLVMGetVersion` only writes the three out-parameters.
    unsafe { inkwell::llvm_sys::core::LLVMGetVersion(&mut major, &mut minor, &mut patch) };
    format!("{major}.{minor}.{patch}")
}

/// The triple of the platform being built for: the one `--target` named (`carrot_tir::target`), or the host's own.
/// Native cross builds initialize the linked backends, while wasm can initialize only its own backend.
fn target_triple() -> Result<TargetTriple, String> {
    let config = InitializationConfig::default();
    match carrot_tir::target::explicit() {
        Some(target) => {
            if target.is_wasm() {
                Target::initialize_webassembly(&config);
            } else {
                Target::initialize_all(&config);
            }
            Ok(TargetTriple::create(target.backend_triple()))
        }
        None => {
            Target::initialize_native(&config)?;
            Ok(TargetMachine::get_default_triple())
        }
    }
}

/// The target machine at the profile's optimization level. Native uses PIC, including COFF: a
/// static relocation model makes LLVM address string constants with 32-bit absolute relocations
/// (`IMAGE_REL_AMD64_ADDR32`), which the MSVC linker rejects without `/LARGEADDRESSAWARE:NO`.
fn target_machine(level: OptLevel, cpu: CpuBaseline) -> Result<TargetMachine, String> {
    cpu.check(carrot_tir::target::current().arch)?;
    let triple = target_triple()?;
    let target = Target::from_triple(&triple).map_err(|e| e.to_string())?;
    if level.optimized() && carrot_tir::target::current().arch == carrot_tir::target::Arch::X86_64 {
        align_inner_loops();
    }
    let level = match level {
        OptLevel::None => OptimizationLevel::None,
        OptLevel::O1 => OptimizationLevel::Less,
        OptLevel::O2 | OptLevel::Os | OptLevel::Oz => OptimizationLevel::Default,
        OptLevel::O3 => OptimizationLevel::Aggressive,
    };
    // A standalone WebAssembly module is linked statically. PIC would request the dynamic-linking
    // memory/table base convention, which a WASI command does not use.
    let reloc = if triple.as_str().to_bytes().starts_with(b"wasm32-") { RelocMode::Static } else { RelocMode::PIC };
    target
        .create_target_machine(&triple, cpu.spelling(), &cpu.llvm_features(), level, reloc, CodeModel::Default)
        .ok_or_else(|| format!("LLVM cannot create a target machine for {}", triple.as_str().to_string_lossy()))
}

/// Whether the generated LLVM IR is run through LLVM's verifier before it is optimized: always in a compiler built
/// with debug assertions (the `dev` and `ci` profiles, so every test run checks it), and on request with
/// `CARROT_VERIFY_IR=1` otherwise. The verifier walks the whole module and every codegen unit, which a release
/// compiler does not pay for on every build (issue #1483).
pub fn verify_ir() -> bool {
    cfg!(debug_assertions) || std::env::var_os("CARROT_VERIFY_IR").is_some_and(|v| v != "0")
}

/// The number of threads `jobs` asks for: itself, or the machine's parallelism for 0.
pub fn resolve_jobs(jobs: usize) -> usize {
    if jobs > 0 { jobs } else { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) }
}

/// The memory one code generation thread may need at its peak: an LLVM context with a unit in it. Building the largest
/// package tests took about 100 MiB for each thread.
const UNIT_MEMORY: u64 = 128 << 20;

/// How many threads compile `units` units: at most `jobs`, and no more than the free memory has room for, but at least
/// one (`spec/build-tool.md`, BT16).
pub(crate) fn unit_workers(jobs: usize, units: usize) -> usize {
    carrot_jobs::memory::workers_now(resolve_jobs(jobs).clamp(1, units.max(1)), UNIT_MEMORY)
}

/// What [`emit_object_timed`] produced: the object files in link order, and how long each codegen unit took, in unit
/// order. An unsplit program has one unit, which is the whole module (`carrot build -v` prints these).
#[derive(Default)]
pub struct Emitted {
    pub objects: Vec<PathBuf>,
    pub unit_times: Vec<std::time::Duration>,
    /// Optimization levels of independently lowered units, in the same order as their durations.
    pub unit_levels: Vec<OptLevel>,
    /// Archive members generated directly from TIR (zero for the legacy whole-module route).
    pub direct_archive_units: usize,
    /// The functions of those members left out because another one is the same (`share.rs`).
    pub shared_functions: usize,
    /// With [`LibraryCode::Build`], the functions the objects define for a program, by name.
    pub library_functions: Vec<String>,
    /// The functions of other archives the objects use, by name.
    pub library_needs: Vec<String>,
    /// For Linux, with [`LibraryCode::Build`]: what each of `library_functions` uses, as indices of that list
    /// followed by `library_needs`. A program exports the functions it reaches, for panic backtraces.
    pub library_uses: Vec<Vec<usize>>,
    /// The functions whose bodies the objects have code of, as indices of [`Program::functions`].
    pub compiled: Vec<usize>,
    /// Whether the program's bodies, its libraries' included, can start the scheduler of `std.task`.
    pub runs_tasks: bool,
    /// Archive-owned function bodies lowered for the inliner, counting a separate copy in each codegen unit.
    pub library_copies: usize,
}

/// Compiles the program to native object files for the host: `object` itself, and for a program large enough to
/// be split into codegen units (`split.rs`), `<stem>.1.<ext>`, `<stem>.2.<ext>`, ... next to it, compiled on up to
/// `opts.jobs` threads. Returns every object written, in link order. `sources` gives panic messages their file and
/// line. With `opts.bitcode` the single output is LLVM bitcode.
pub fn emit_object(
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    object: &Path,
    opts: &Options,
) -> Result<Vec<PathBuf>, String> {
    emit_object_timed(program, sources, module_name, object, opts).map(|emitted| emitted.objects)
}

/// [`emit_object`], also reporting the time each codegen unit took.
pub fn emit_object_timed(
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    object: &Path,
    opts: &Options,
) -> Result<Emitted, String> {
    // The dialect is read when the target machine builds its assembly printer, so it is set first.
    set_asm_syntax(opts.asm_syntax)?;

    if !carrot_tir::target::current().is_browser()
        && let Some(plan) = partition::plan(program, sources, module_name, opts)
    {
        return partition::emit(program, sources, module_name, object, opts, &plan);
    }

    if opts.package_flags.iter().any(|p| p.opt_level.is_some()) {
        return Err("package opt-level requires partitioned native LLVM codegen (no LTO, single-object output, instrumentation or whole-module emission)".into());
    }
    match prepare_module(program, sources, module_name, object, opts)? {
        PreparedModule::Done(emitted) => Ok(emitted),
        PreparedModule::Split { mut emitted, bitcode, plan, paths, level, library_code } => {
            let results: std::sync::Mutex<Vec<Option<split::UnitResult>>> =
                std::sync::Mutex::new(vec![None; plan.units]);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let workers = unit_workers(opts.jobs, plan.units);
            let compile = || {
                std::thread::scope(|scope| -> Result<(), String> {
                    let mut handles = Vec::new();
                    for worker in 0..workers {
                        let handle = std::thread::Builder::new()
                            .name(format!("carrot-cgu-{worker}"))
                            .stack_size(split::UNIT_STACK)
                            .spawn_scoped(scope, || {
                                loop {
                                    let _slot = carrot_jobs::heavy_worker();
                                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    if index >= plan.units {
                                        break;
                                    }
                                    let started = std::time::Instant::now();
                                    let result = split::emit_unit(
                                        &bitcode,
                                        &plan,
                                        index,
                                        level,
                                        &paths[index],
                                        opts.object_cache.as_ref(),
                                        library_code,
                                    );
                                    let took = started.elapsed();
                                    results.lock().expect("a unit thread panicked")[index] = Some((result, took));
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
            let mut times = Vec::with_capacity(plan.units);
            let mut keys = std::collections::HashSet::new();
            for entry in results.into_inner().expect("a unit thread panicked") {
                let (result, took) =
                    entry.unwrap_or((Err("a codegen unit was not compiled".to_string()), std::time::Duration::ZERO));
                keys.extend(result?);
                times.push(took);
            }
            if let Some(cache) = &opts.object_cache {
                cache.prune(&keys);
            }
            emitted.objects = paths;
            emitted.unit_times = times;
            Ok(emitted)
        }
    }
}

/// The result of lowering a single LLVM module before emitting its split codegen units.
pub(crate) enum PreparedModule {
    Done(Emitted),
    Split {
        emitted: Emitted,
        bitcode: Vec<u8>,
        plan: split::Plan,
        paths: Vec<PathBuf>,
        level: OptLevel,
        library_code: LibraryCode,
    },
}

/// Lowers `program` into one LLVM module, runs legalization and cleanup passes, and either emits its single object
/// or prepares the bitcode and split plan for parallel unit emission.
pub(crate) fn prepare_module(
    program: &Program,
    sources: &SourceMap,
    module_name: &str,
    object: &Path,
    opts: &Options,
) -> Result<PreparedModule, String> {
    let machine = target_machine(opts.opt_level, opts.target_cpu)?;
    let triple = target_triple()?;

    let context = Context::create();
    let module = context.create_module(module_name);
    module.set_triple(&triple);
    module.set_data_layout(&machine.get_target_data().get_data_layout());

    let debug = opts.debug.then(|| {
        let first = sources.first().map(|(_, source)| match source.path.rfind(['/', '\\']) {
            Some(i) => (source.path[i + 1..].to_string(), source.path[..i].to_string()),
            None => (source.path.clone(), ".".to_string()),
        });
        emit::DebugInfo::new(&module, opts.opt_level.optimized(), first)
    });
    let mut cg = new_codegen(&context, &module, &machine, program, sources, opts, debug, opts.opt_level)?;
    if opts.profile_cpu && !opts.library {
        let triple_str = triple.as_str().to_string_lossy();
        profrt::link(&context, &module, &triple_str)?;
    }
    if opts.runtime_metrics {
        perf_metrics::declare(&module)?;
    }
    cg.program()?;
    cg.finish_debug();
    let mut emitted = match opts.library_code {
        LibraryCode::Inline => Emitted::default(),
        _ => Emitted {
            library_uses: Vec::new(),
            library_functions: cg.compiled_library_functions(),
            library_needs: cg.needed_library_functions(),
            compiled: cg.compiled_functions().to_vec(),
            runs_tasks: cg.reaches_task_worker(),
            library_copies: cg.library_copies(),
            ..Default::default()
        },
    };
    if matches!(opts.library_code, LibraryCode::Build { .. }) {
        debug_assert_eq!(
            library_defines(program, opts),
            emitted.library_functions,
            "pure-TIR library_defines diverged from LLVM compiled_library_functions"
        );
    }
    if matches!(opts.library_code, LibraryCode::Build { .. })
        && carrot_tir::target::current().os == carrot_tir::target::Os::Linux
    {
        let names: Vec<String> = emitted.library_functions.iter().chain(&emitted.library_needs).cloned().collect();
        emitted.library_uses = emit::reach::uses_among(program, &names);
        emitted.library_uses.truncate(emitted.library_functions.len());
    }
    // Large arrays and structs move into memory before anything reads the module (issue #1156). Exported functions
    // keep their C signatures.
    let exported: std::collections::HashSet<String> =
        program.functions.made().filter(|(_, f)| f.exported).map(|(_, f)| f.name.clone()).collect();
    let carrot: std::collections::HashSet<String> = program
        .functions
        .made()
        .map(|(_, f)| if f.exported { f.name.clone() } else { format!("carrot.{}", f.name) })
        .collect();
    legalize::legalize_large_aggregates(&module, &exported, &carrot, !opts.opt_level.optimized());
    if opts.runtime_metrics {
        perf_metrics::instrument(&module, uses_checking_allocator(program))?;
    }
    if opts.sanitize.address {
        runtime::define_asan_default_options(&context, &module)?;
    }
    // Panic backtraces unwind through the generated frames: every definition needs an unwind table, in both
    // profiles, or `backtrace` stops at the first optimized function. `carrot profile` also forces frame pointers
    // on every function so the sampling profiler can walk stacks cheaply and signal-safely.
    if !carrot_tir::target::current().is_wasm() {
        add_unwind_tables(&module, opts.profile_cpu);
    }

    add_codegen_attributes(&module, opts.opt_level, opts.target_cpu);
    if let Some(path) = &opts.emit_ir {
        module.print_to_file(path).map_err(|e| e.to_string())?;
    }
    if let Some(path) = &opts.pgo_ir {
        module.print_to_file(path).map_err(|e| e.to_string())?;
    }
    if verify_ir() {
        module.verify().map_err(|e| format!("LLVM module verification failed:\n{}", e.to_string_lossy()))?;
    }
    let cleanup = cleanup_passes(opts.library_code, cg.import_library);
    module
        .run_passes(cleanup, &machine, inkwell::passes::PassBuilderOptions::create())
        .map_err(|e| e.to_string_lossy().to_string())?;
    // The browser's heap provider and attributed exports stay together in the first
    // implementation; splitting them needs a separate symbol-ownership policy.
    let single = carrot_tir::target::current().is_browser()
        || opts.bitcode
        || opts.sanitize.instruments()
        || opts.instrument
        || opts.profile_cpu
        || opts.pgo_ir.is_some()
        || opts.runtime_metrics
        || opts.safety_report.is_some()
        || opts.emit_opt_ir.is_some()
        || opts.emit_bitcode.is_some()
        || opts.emit_asm.is_some();
    let units = if single {
        1
    } else {
        let (instructions, functions) = split::measure(&module);
        match opts.library_code {
            // The linker takes whole members of an archive, so small ones keep what a program does not use out of it.
            LibraryCode::Build { .. } => (instructions / LIBRARY_UNIT_INSTRUCTIONS).clamp(1, MAX_LIBRARY_UNITS),
            _ => split::unit_count(instructions, functions, opts.units),
        }
    };
    let library = matches!(opts.library_code, LibraryCode::Build { .. });
    if let (LibraryCode::Build { layer, .. }, true) = (opts.library_code, single) {
        split::separate_functions(&module, layer);
    }
    if units > 1 || library && !single {
        let plan = split::prepare(&module, units, &opts.local_prefix, opts.target_cpu);
        if plan.units == 1 {
            // Small library archives still need the split policy (symbol naming, inliner imports and per-function
            // sections), but have no independent unit to send to another worker. Reuse this worker's module and
            // target machine, avoiding an otherwise redundant whole-module bitcode write/parse/context allocation.
            let started = std::time::Instant::now();
            split::isolate_unit(&module, &plan, 0, opts.opt_level, opts.library_code, &machine)?;
            let key = split::compile_unit(&module, &machine, opts.opt_level, object, opts.object_cache.as_ref())?;
            if let Some(cache) = &opts.object_cache {
                cache.prune(&key.into_iter().collect());
            }
            emitted.objects = vec![object.to_path_buf()];
            emitted.unit_times = vec![started.elapsed()];
            return Ok(PreparedModule::Done(emitted));
        }
        let bitcode = module.write_bitcode_to_memory().as_slice().to_vec();
        let paths = (0..plan.units).map(|index| split::unit_path(object, index)).collect();
        return Ok(PreparedModule::Split {
            emitted,
            bitcode,
            plan,
            paths,
            level: opts.opt_level,
            library_code: opts.library_code,
        });
    }
    // One unit: the whole module is the unit, and its object is cached the same way (TG12).
    let cache = opts.object_cache.as_ref().filter(|_| !single);
    let cache_key = cache.map(|c| {
        let bitcode = module.write_bitcode_to_memory();
        c.key(bitcode.as_slice(), opts.opt_level.spelling(), &triple.as_str().to_string_lossy())
    });
    let cache_started = std::time::Instant::now();
    if let (Some(cache), Some(key)) = (cache, &cache_key)
        && cache.fetch(key, object)
    {
        cache.prune(&std::iter::once(key.clone()).collect());
        emitted.objects = vec![object.to_path_buf()];
        emitted.unit_times = vec![cache_started.elapsed()];
        return Ok(PreparedModule::Done(emitted));
    }
    let started = std::time::Instant::now();
    emitted.objects = emit_single(&module, &machine, opts, object, cache, cache_key.as_ref())?;
    if let Some(path) = &opts.safety_report {
        std::fs::write(path, safety_report::report(&module, program, sources))
            .map_err(|e| format!("cannot write static profile to {}: {e}", path.display()))?;
    }
    emitted.unit_times = vec![started.elapsed()];
    Ok(PreparedModule::Done(emitted))
}

/// The code generator for `program` in `module`, set up as `opts` asks.
#[allow(clippy::too_many_arguments)]
fn new_codegen<'ctx, 'a>(
    context: &'ctx Context,
    module: &'a inkwell::module::Module<'ctx>,
    machine: &TargetMachine,
    program: &'a Program,
    sources: &'a SourceMap,
    opts: &Options,
    debug: Option<emit::DebugInfo<'ctx>>,
    level: OptLevel,
) -> Result<emit::Codegen<'ctx, 'a>, String> {
    let mut cg = emit::Codegen::new(
        context,
        module,
        machine,
        program,
        sources,
        emit::ProfileFlags {
            debug_assertions: opts.debug_assertions,
            optimized: level.optimized(),
            speed_versions: matches!(level, OptLevel::O2 | OptLevel::O3),
            overflow_checks: opts.overflow_checks,
            packages: opts.package_flags.clone(),
            library: opts.library,
            profile_alloc: opts.profile_alloc,
            // A shared library's first archive must use the same allocator as the inline library.
            // Executables can own a thread-local heap cache for the lifetime of their process.
            small_cache: !opts.library
                && !opts.shared_library_runtime
                && !opts.profile_alloc
                && !opts.runtime_metrics
                && !opts.sanitize.instruments()
                && !opts.sanitize.needs_runtime(),
            library_code: opts.library_code,
        },
        debug,
    )?;
    cg.target_cpu = opts.target_cpu;
    cg.library_functions = opts.library_functions.clone();
    cg.test_sidecar = opts.test_sidecar.clone();
    cg.jit_test_dispatch = opts.jit_test_dispatch;
    cg.import_library = level.optimized();
    cg.undefined_checks = opts.sanitize.undefined;
    cg.static_profile = opts.safety_report.is_some();
    cg.sanitized = opts.sanitize.needs_runtime();
    Ok(cg)
}

/// The passes that run on a lowered module before it is split or optimized.
///
/// The runtime and the glue are generated whole, and most programs use a small part of them: what nothing reaches
/// goes before the backend spends time on it, in both profiles. In the libraries' archive, code after a `return`
/// another platform's branch folded to goes first: it can be all that names a C function this platform does not have,
/// which the linker would look for (`spec/ctlib.md`, CL15). Without optimization nothing else may change:
/// `simplifycfg` turns branches into values that stay in the frame, and a recursive function then needs far more stack
/// than the same one compiled with the program.
fn cleanup_passes(library_code: LibraryCode, import_library: bool) -> &'static str {
    match library_code {
        // What an optimized object imports stays until the inliner has seen it.
        LibraryCode::Build { .. } if import_library => "function(simplifycfg),globaldce",
        LibraryCode::Build { .. } => "function(unreachableblockelim),elim-avail-extern,globaldce",
        _ if import_library => "globaldce",
        _ => "elim-avail-extern,globaldce",
    }
}

/// Optimizes the whole module of an unsplit program and writes its one object file (and the artifacts that ask for
/// the optimized module).
fn emit_single(
    module: &Module<'_>,
    machine: &TargetMachine,
    opts: &Options,
    object: &Path,
    cache: Option<&crate::cache::ObjectCache>,
    cache_key: Option<&String>,
) -> Result<Vec<PathBuf>, String> {
    // The attributes go on before the optimization pipeline, as clang's front end puts them: some transformations
    // are not done to a function that will be instrumented.
    add_sanitizer_attributes(module, opts.sanitize);
    if opts.opt_level.optimized() {
        let pipeline = opts.opt_level.pipeline();
        module
            .run_passes(&pipeline, machine, inkwell::passes::PassBuilderOptions::create())
            .map_err(|e| e.to_string_lossy().to_string())?;
    }
    instrument_sanitizers(module, machine, opts.sanitize)?;
    if opts.instrument {
        // `pgo-instr-gen` adds the IR-level counters and `instrprof` lowers them to the profile data structures;
        // the result is what `pgo-instr-use` reads.
        module
            .run_passes("pgo-instr-gen,instrprof", machine, inkwell::passes::PassBuilderOptions::create())
            .map_err(|e| e.to_string_lossy().to_string())?;
    }
    if let Some(path) = &opts.emit_opt_ir {
        module.print_to_file(path).map_err(|e| e.to_string())?;
    }
    if let Some(path) = &opts.emit_bitcode
        && !module.write_bitcode_to_path(path)
    {
        return Err(format!("cannot write LLVM bitcode to {}", path.display()));
    }
    if let Some(path) = &opts.emit_asm {
        machine.write_to_file(module, FileType::Assembly, path).map_err(|e| e.to_string_lossy().to_string())?;
    }
    if opts.bitcode {
        // Link-time optimization consumes bitcode; the driver links it with an LLVM compiler driver.
        if !module.write_bitcode_to_path(object) {
            return Err(format!("cannot write LLVM bitcode to {}", object.display()));
        }
    } else {
        machine.write_to_file(module, FileType::Object, object).map_err(|e| e.to_string_lossy().to_string())?;
        if let (Some(cache), Some(key)) = (cache, cache_key) {
            cache.store(key, object);
            cache.prune(&std::iter::once(key.clone()).collect());
        }
    }
    Ok(vec![object.to_path_buf()])
}

/// LLVM's size pass pipeline and its per-function instruction selection are separate. Mark only
/// definitions we own (never promise anything about an external declaration). Keep `optnone`
/// functions as-is; LLVM disallows combining that attribute with `optsize` or `minsize`.
fn add_codegen_attributes(module: &Module<'_>, level: OptLevel, cpu: CpuBaseline) {
    let size = matches!(level, OptLevel::Os | OptLevel::Oz);
    if !size && cpu == CpuBaseline::GENERIC {
        return;
    }
    let cx = module.get_context();
    let target_cpu = cx.create_string_attribute("target-cpu", cpu.spelling());
    let features = cpu.llvm_features();
    let optnone = Attribute::get_named_enum_kind_id("optnone");
    let optsize = cx.create_enum_attribute(Attribute::get_named_enum_kind_id("optsize"), 0);
    let minsize = cx.create_enum_attribute(Attribute::get_named_enum_kind_id("minsize"), 0);
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 {
            continue;
        }
        // Persist the baseline in bitcode as well: external PGO and LTO tools otherwise
        // reconstruct a generic target machine and can silently lose the setting.
        if cpu != CpuBaseline::GENERIC {
            f.add_attribute(AttributeLoc::Function, target_cpu);
            if !features.is_empty() {
                // A guarded kernel may already carry its own optional instructions. The
                // profile adds to those, never replaces them when bitcode is reloaded.
                let existing = f.get_string_attribute(AttributeLoc::Function, "target-features");
                let local = existing.as_ref().and_then(|a| a.get_string_value().to_str().ok()).unwrap_or("");
                // Reapplying this pass after partitioning must be idempotent. Explicit
                // per-function exclusions also take precedence over a global addition.
                let overlaps = |feature: &&str| local.split(',').any(|other| other.get(1..) == feature.get(1..));
                let merged = features
                    .split(',')
                    .filter(|f| !overlaps(f))
                    .chain(local.split(',').filter(|f| !f.is_empty()))
                    .collect::<Vec<_>>()
                    .join(",");
                f.add_attribute(AttributeLoc::Function, cx.create_string_attribute("target-features", &merged));
            }
        }
        if size && f.get_enum_attribute(AttributeLoc::Function, optnone).is_none() {
            f.add_attribute(AttributeLoc::Function, optsize);
            if level == OptLevel::Oz {
                f.add_attribute(AttributeLoc::Function, minsize);
            }
        }
    }
}

/// Opts every definition in to AddressSanitizer and ThreadSanitizer, which only instrument functions that carry
/// `sanitize_address` or `sanitize_thread`.
fn add_sanitizer_attributes(module: &Module<'_>, sanitize: Sanitizers) {
    let context = module.get_context();
    let mut attributes = Vec::new();
    if sanitize.address {
        attributes.push(context.create_enum_attribute(Attribute::get_named_enum_kind_id("sanitize_address"), 0));
    }
    if sanitize.thread {
        attributes.push(context.create_enum_attribute(Attribute::get_named_enum_kind_id("sanitize_thread"), 0));
    }
    for function in module.get_functions() {
        if function.count_basic_blocks() > 0 {
            for attribute in &attributes {
                function.add_attribute(AttributeLoc::Function, *attribute);
            }
        }
    }
}

/// Adds the sanitizer instrumentation after the profile's optimization pipeline, where clang adds it too. The
/// coverage pass's options are LLVM command-line options, which are process-wide and set once.
fn instrument_sanitizers(module: &Module<'_>, machine: &TargetMachine, sanitize: Sanitizers) -> Result<(), String> {
    let mut passes = Vec::new();
    if sanitize.fuzzer {
        set_coverage_options();
        passes.push("sancov-module");
    }
    if sanitize.address {
        passes.push("asan");
    }
    if sanitize.thread {
        passes.push("tsan-module,function(tsan)");
    }
    if passes.is_empty() {
        return Ok(());
    }
    if sanitize.address || sanitize.thread {
        remove_zero_sized_accesses(module, machine);
    }
    module
        .run_passes(&passes.join(","), machine, inkwell::passes::PassBuilderOptions::create())
        .map_err(|e| e.to_string_lossy().to_string())
}

/// Deletes the loads and stores of zero-sized types (an empty struct, a unit, a zero-length array) that the code
/// generator emits for values with no bytes. They touch no memory, but the sanitizers check the byte range
/// `[addr, addr + size - 1]`, which for a size of 0 is the byte before the object: AddressSanitizer reports a heap
/// overflow there for every boxed empty struct and then crashes describing it. A deleted load is replaced by
/// `undef`, which is every value of a type with no bytes.
fn remove_zero_sized_accesses(module: &Module<'_>, machine: &TargetMachine) {
    use inkwell::llvm_sys::core::{LLVMGetUndef, LLVMReplaceAllUsesWith, LLVMTypeOf};
    use inkwell::types::{AnyType, BasicType};
    use inkwell::values::{AsValueRef, InstructionOpcode};
    let data = machine.get_target_data();
    let zero_sized = |ty: inkwell::types::AnyTypeEnum<'_>| -> bool {
        inkwell::types::BasicTypeEnum::try_from(ty).is_ok_and(|ty| ty.is_sized() && data.get_store_size(&ty) == 0)
    };
    let mut dead = Vec::new();
    for function in module.get_functions() {
        for block in function.get_basic_blocks() {
            let mut next = block.get_first_instruction();
            while let Some(instruction) = next {
                next = instruction.get_next_instruction();
                let accessed = match instruction.get_opcode() {
                    InstructionOpcode::Load => Some(instruction.get_type()),
                    InstructionOpcode::Store => instruction
                        .get_operand(0)
                        .and_then(|operand| operand.value())
                        .map(|value| value.get_type().as_any_type_enum()),
                    _ => None,
                };
                if accessed.is_some_and(zero_sized) {
                    dead.push(instruction);
                }
            }
        }
    }
    for instruction in dead {
        if instruction.get_opcode() == InstructionOpcode::Load {
            let value = instruction.as_value_ref();
            // SAFETY: `value` is a live load whose type is a sized first-class type, so its `undef` exists and has
            // the same type as every use.
            unsafe { LLVMReplaceAllUsesWith(value, LLVMGetUndef(LLVMTypeOf(value))) };
        }
        instruction.erase_from_basic_block();
    }
}

/// The coverage libFuzzer reads:`-fsanitize=fuzzer`'s choice of inline 8-bit edge counters, the PC table, and
/// comparison tracing, set once per process through LLVM's command-line options.
fn set_coverage_options() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let flags = [
            "carrot",
            "-sanitizer-coverage-level=3",
            "-sanitizer-coverage-inline-8bit-counters",
            "-sanitizer-coverage-pc-table",
            "-sanitizer-coverage-trace-compares",
        ];
        let owned: Vec<std::ffi::CString> =
            flags.iter().map(|flag| std::ffi::CString::new(*flag).expect("no NUL in a literal")).collect();
        let argv: Vec<*const std::ffi::c_char> = owned.iter().map(|flag| flag.as_ptr()).collect();
        // SAFETY: `argv` holds NUL-terminated strings that outlive the call, and the overview is a null pointer.
        unsafe {
            inkwell::llvm_sys::support::LLVMParseCommandLineOptions(argv.len() as i32, argv.as_ptr(), std::ptr::null())
        };
    });
}

/// Starts the innermost loops of optimized x86-64 code at a multiple of 32 bytes. Processors fetch and cache decoded
/// instructions in blocks of 32 or 64 bytes, and LLVM aligns loops to 16, so a short loop crossed one more block or
/// one fewer depending on the size of whatever the linker put before it: the same machine code ran up to 15% slower
/// after an unrelated edit. With 64 bytes some loops always get their slower place. Code optimized for size keeps no
/// padding. The option is process-wide, so it is set once, before the first optimized target machine exists.
fn align_inner_loops() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // The value is a power of two: 2^5.
        let argv = [c"carrot".as_ptr(), c"-x86-experimental-pref-innermost-loop-alignment=5".as_ptr()];
        // SAFETY: `argv` holds NUL-terminated strings that outlive the call, and the overview is a null pointer.
        unsafe {
            inkwell::llvm_sys::support::LLVMParseCommandLineOptions(argv.len() as i32, argv.as_ptr(), std::ptr::null())
        };
    });
}

/// Selects the x86 assembly dialect through LLVM's own command-line option, which the x86 assembly printer reads
/// when the target machine is created. The option is process-wide, so it is set once, before the machine exists.
fn set_asm_syntax(syntax: AsmSyntax) -> Result<(), String> {
    let flag = match syntax {
        AsmSyntax::Default => return Ok(()),
        AsmSyntax::Intel => "-x86-asm-syntax=intel",
        AsmSyntax::Att => "-x86-asm-syntax=att",
    };
    if carrot_tir::target::current().arch != carrot_tir::target::Arch::X86_64 {
        return Err("`--intel` and `--att` choose between the two x86 assembly dialects; this processor has only one"
            .to_string());
    }
    let program = std::ffi::CString::new("carrot").expect("no NUL in a literal");
    let option = std::ffi::CString::new(flag).expect("no NUL in a literal");
    let argv = [program.as_ptr(), option.as_ptr()];
    // SAFETY: `argv` holds two NUL-terminated strings that outlive the call, and the overview is a null pointer,
    // which LLVM accepts.
    unsafe { inkwell::llvm_sys::support::LLVMParseCommandLineOptions(2, argv.as_ptr(), std::ptr::null()) };
    Ok(())
}

/// Marks every defined function `uwtable`: without it LLVM emits no `.eh_frame` entry for a generated function, and
/// a panic backtrace would stop at the first Carrot frame. On Darwin it also keeps the frame pointer, which
/// libSystem's `backtrace` needs; the target machine is not created with clang's debug-build frame-pointer policy.
fn add_unwind_tables(module: &Module<'_>, force_frame_pointers: bool) {
    let context = module.get_context();
    let uwtable = context.create_enum_attribute(Attribute::get_named_enum_kind_id("uwtable"), 1);
    let triple = module.get_triple();
    let name = triple.as_str().to_string_lossy();
    let darwin = name.contains("darwin") || name.contains("apple");
    let frame_pointer = context.create_string_attribute("frame-pointer", "all");
    for function in module.get_functions() {
        if function.count_basic_blocks() > 0 {
            function.add_attribute(AttributeLoc::Function, uwtable);
            if darwin || force_frame_pointers {
                function.add_attribute(AttributeLoc::Function, frame_pointer);
            }
        }
    }
}

#[cfg(test)]
mod archive_policy_tests {
    use super::archive_policy;
    use carrot_tir::target::Target;
    use std::ffi::OsStr;

    #[test]
    fn default_and_overrides_apply_to_the_destination_not_the_build_machine() {
        let linux = Target::parse("x86_64-unknown-linux-gnu").unwrap();
        for (target, _) in Target::SUPPORTED {
            assert!(archive_policy(target, target, false, None));
            assert!(archive_policy(target, target, false, Some(OsStr::new("1"))));
            for invalid_or_disabled in ["0", "", "typo"] {
                assert!(!archive_policy(target, target, false, Some(OsStr::new(invalid_or_disabled))));
            }
            assert!(!archive_policy(target, target, true, Some(OsStr::new("1"))));
            let portable = target == linux
                || target.is_wasm()
                || matches!(
                    target.os,
                    carrot_tir::target::Os::Android
                        | carrot_tir::target::Os::Ios
                        | carrot_tir::target::Os::IosSimulator
                );
            assert_eq!(archive_policy(target, linux, false, None), portable);
        }
    }
}

#[cfg(test)]
mod loop_alignment_tests {
    use super::{OptLevel, add_codegen_attributes, target_machine};
    use carrot_tir::target::{Arch, current};
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use inkwell::targets::{FileType, InitializationConfig, Target};

    const LOOP: &str = "define i64 @sum(ptr %p, i64 %n) {
entry:
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %next, %loop ]
  %total = phi i64 [ 0, %entry ], [ %sum, %loop ]
  %at = getelementptr i64, ptr %p, i64 %i
  %x = load volatile i64, ptr %at
  %sum = add i64 %total, %x
  %next = add i64 %i, 1
  %done = icmp eq i64 %next, %n
  br i1 %done, label %exit, label %loop
exit:
  ret i64 %sum
}
";

    /// The bytes to a multiple of which the assembly of [`LOOP`] at `level` aligns the loop.
    fn alignment(level: OptLevel) -> u32 {
        let context = Context::create();
        let text = format!("{LOOP}\0");
        let buffer = MemoryBuffer::create_from_memory_range_copy(&text.as_bytes()[..LOOP.len()], "loop");
        let module = context.create_module_from_ir(buffer).unwrap();
        let cpu = Default::default();
        add_codegen_attributes(&module, level, cpu);
        let machine = target_machine(level, cpu).unwrap();
        let assembly = machine.write_to_memory_buffer(&module, FileType::Assembly).unwrap();
        let assembly = String::from_utf8_lossy(assembly.as_slice()).into_owned();
        let body = assembly.split_once("sum:").expect("the function").1;
        let power = body.lines().filter_map(|line| line.trim().strip_prefix(".p2align")).map(|rest| {
            rest.trim().split(',').next().and_then(|power| power.trim().parse::<u32>().ok()).expect("a power of two")
        });
        1 << power.max().unwrap_or(0)
    }

    #[test]
    fn per_function_isa_survives_repeated_profile_application() {
        use inkwell::attributes::AttributeLoc;
        let cx = Context::create();
        let text = br#"define void @kernel() "target-features"="+pclmul,-avx2" { ret void }"#;
        let bytes = MemoryBuffer::create_from_memory_range_copy(text, "features");
        let module = cx.create_module_from_ir(bytes).unwrap();
        let cpu = super::CpuBaseline::GENERIC.with_features("+avx2,+sha,+pclmul").unwrap();
        for _ in 0..2 {
            add_codegen_attributes(&module, OptLevel::O2, cpu);
            let f = module.get_function("kernel").unwrap();
            let attr = f.get_string_attribute(AttributeLoc::Function, "target-features").unwrap();
            assert_eq!(attr.get_string_value().to_str().unwrap(), "+sha,+pclmul,-avx2");
        }
    }

    #[test]
    fn an_inner_loop_starts_a_block_unless_the_code_is_for_size() {
        if current().arch != Arch::X86_64 {
            return;
        }
        Target::initialize_all(&InitializationConfig::default());
        for level in [OptLevel::O1, OptLevel::O2, OptLevel::O3] {
            assert_eq!(alignment(level), 32, "{level:?}");
        }
        for level in [OptLevel::None, OptLevel::Os, OptLevel::Oz] {
            assert!(alignment(level) < 32, "{level:?}");
        }
    }
}
