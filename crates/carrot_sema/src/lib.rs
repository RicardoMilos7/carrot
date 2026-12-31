//! Name resolution and type checking. Produces the typed tree in [`carrot_tir`].
//!
//! The checker covers the stage 0 language up to milestone 9: every file is a module, packages import each other
//! with `use`, `priv` items are package-private, and `c` declarations plus `unsafe` blocks expose the C
//! ABI (see `modules.rs` and `unsafe.rs`). Everything else is reported with `Code::UNSUPPORTED` until its milestone;
//! `spec/e9000-audit.md` lists every remaining site with the milestone and issue that remove it.
//!
//! Generics are monomorphized here, so the memory checks (`carrot_check`) and code generation only ever see
//! concrete types. The work is organized in phases over one `Sema` (`session.rs`):
//!
//! 1. `declare`: names of types, interfaces, functions, constants, and extern functions.
//! 2. `imports`: `use` items, copied into each module's namespace; `impls` registers the impl blocks.
//! 3. `resolve` and `bodies`: written types and function bodies (`fncx` checks one body), repeated with
//!    `instances` until no generic instance is missing.
//! 4. `validate` and `derives`: checks that need the whole program.

mod aliases;
mod annotations;
mod any;
mod bodies;
mod builtins;
mod cache;
mod consteval;
mod consts;
mod declare;
mod derives;
mod portable_body;
mod test_expand;
use carrot_tir::exhaust;
mod extensions;
mod fncx;
mod generics;
mod globals;
mod impl_match;
#[cfg(test)]
mod impl_tests;
mod impls;
mod imports;
mod instances;
mod iterators;
#[cfg(test)]
mod lazy_method_tests;
pub mod library;
mod library_test_helpers;
mod markers;
mod materialize;
mod methods;
mod opaque;
mod prelude;
#[cfg(test)]
mod realtime_tests;
mod resolve;
#[cfg(test)]
mod round_tests;
mod serial;
mod session;
#[cfg(test)]
mod simd_tests;
mod snapshot;
mod std_cache;
mod stored;
#[cfg(test)]
mod testutil;
mod types;
mod user_derives;
mod validate;
mod view_types;

pub use cache::{BodyKeys, CheckCache, CheckStats, Edit};
pub use exhaust::{missing_patterns, missing_patterns_in};
pub use globals::{ITERATOR_ADAPTER_FNS, ITERATOR_ITEM_FNS, ITERATOR_NUMBER_FNS};
pub use stored::Stored;

use carrot_diag::{Diagnostics, FileId, SourceMap};
use carrot_syntax::ast;
use carrot_tir::{MemoryCheck, Program};
use session::Sema;

/// One module of a package: a source file and the path it is known by. A single-file target is one module with an
/// empty path.
pub struct Module<'a> {
    pub file: FileId,
    /// The path inside the package's `src`, for example `["geometry", "shapes"]`.
    pub path: Vec<String>,
    pub ast: &'a ast::File,
}

/// One package of the compilation. The package being built is marked `is_root`; its dependencies are the rest.
pub struct Package<'a> {
    pub name: String,
    pub is_root: bool,
    /// The packages this one may import from, by the name its `use` items write.
    pub deps: Vec<(String, usize)>,
    /// The module other packages reach as `use <package>` (an index into `modules`).
    pub root_module: Option<usize>,
    /// The official packages this package could declare but does not. A `use` of one of them that finds nothing
    /// says how to add it (`spec/packages.md`, PKG18); empty for a package that has no manifest to add it to.
    pub official: Vec<String>,
    /// Whether a build checks the package once, as a library, and keeps the result for later builds
    /// (`spec/ctlib.md`, CL11-CL13).
    pub library: library::Library,
    /// The native libraries the package links on this target, which its library records (CL9).
    pub link_libs: Vec<String>,
    /// The hash of the package's content (`library::Chain::contents`) when it is already known: a package that came
    /// from a shipped bundle of the official packages (`spec/ctlib.md`, CL17), whose text is the library's own.
    /// `None` hashes the modules.
    pub content: Option<String>,
    pub modules: Vec<Module<'a>>,
}

/// What the entry point of this build is: the program's `main`, its `test` items, or its `bench` items. `carrot
/// build` and `carrot run` check a program; `carrot test` checks the entry package's tests and needs no `main`;
/// `carrot bench` checks its benches the same way (`spec/bench.md`, BN2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EntryMode {
    /// The program's `main` function.
    #[default]
    Build,
    /// A native/static target (or a source-only library check) with no process
    /// entry point. Production declarations are checked, but test bodies and
    /// their target-specific dependencies are not part of this artifact.
    LibraryArtifact,
    /// The `test` items of the entry package (`carrot test`).
    Test,
    /// The `bench` items of the entry package (`carrot bench`).
    Bench,
    /// The `fuzz` targets of the entry package (`carrot fuzz`, `spec/fuzz.md`).
    Fuzz,
    /// Analyze ordinary code with build assertions and test-only declarations with test assertions
    /// (`lint`, `fix`, `doc` and the language server).
    Lint,
    /// An empty program over the library being built, the first dependency of the entry package (`carrot build` of a
    /// library, `spec/library.md`, LB2). The library is checked as a dependency is, once; the program's round then
    /// takes all of it, not only what the program uses, so everything the library's own round left out is reported.
    Library,
}

impl EntryMode {
    /// Both the runner and the linter check the entry package's tests, including nested groups.
    pub(crate) fn includes_tests(self) -> bool {
        matches!(self, EntryMode::Test | EntryMode::Lint)
    }

    /// Whether the entry package's development-only dependencies belong to
    /// this analysis. An ordinary library artifact is a production build too.
    pub fn uses_dev_dependencies(self) -> bool {
        matches!(self, EntryMode::Test | EntryMode::Bench | EntryMode::Fuzz | EntryMode::Lint)
    }

    /// Whether `main` is required and called. Test and bench builds replace the entry point with their own
    /// dispatcher, so a package whose items all live in other files needs none.
    pub fn wants_main(self) -> bool {
        matches!(self, EntryMode::Build | EntryMode::Library)
    }
}

pub use instances::DEFAULT_INSTANTIATION_DEPTH;

/// Type-checks a parsed program. `entry_package` and `entry_module` name the module whose `main` is the program's
/// entry point (the module index is relative to that package). With [`EntryMode::Test`], the `test` items of the
/// entry package are declared and checked too, and `main` is not required; that is what `carrot test` builds
/// ([`EntryMode::Bench`] is `carrot bench` over `bench` items, `spec/bench.md`). `traces` turns on the source
/// locations the dynamic `AnyError` records in a debug build (`spec/errors.md`, ERR7), and `sources` is the map those
/// locations (and the typed test assertions) are read from.
/// Errors go to `diags`; the program is returned either way, because the memory checks still run on it to report
/// every error in the file. Do not generate code when `diags` has errors.
pub fn check<'a>(
    packages: &'a [Package<'a>],
    entry_package: usize,
    entry_module: usize,
    mode: EntryMode,
    traces: bool,
    sources: &'a SourceMap,
    diags: &mut Diagnostics,
) -> Program {
    let mut cache = CheckCache::disabled();
    check_cached(packages, entry_package, entry_module, mode, traces, sources, diags, &mut cache)
        .expect("a check with no cancel flag finishes")
}

/// [`check`] through a cache of checked bodies: a body whose text, declarations, and registry state are unchanged
/// since a run the cache saw is not checked again. The result is the same program and the same diagnostics as
/// [`check`] gives (`spec/query.md`, QL4). Returns `None` when the cache's cancel flag was set before the run
/// finished; `diags` then holds nothing useful and the cache stays valid.
#[allow(clippy::too_many_arguments)]
pub fn check_cached<'a>(
    packages: &'a [Package<'a>],
    entry_package: usize,
    entry_module: usize,
    mode: EntryMode,
    traces: bool,
    sources: &'a SourceMap,
    diags: &mut Diagnostics,
    cache: &mut CheckCache,
) -> Option<Program> {
    check_cached_with(packages, entry_package, entry_module, mode, traces, sources, diags, cache, None)
}

/// [`check_cached`], on top of the checked libraries (`spec/ctlib.md`, CL11), with the methods of concrete `std` and
/// dependency instances created only when a body names them (`spec/query.md`, QL12), when `memory` is the memory checks, which a library passes
/// with its round. A run that reports an error inside a library is repeated without either: which of a library's bodies report a bad
/// instance depends on the methods that were created.
#[allow(clippy::too_many_arguments)]
pub fn check_cached_with<'a>(
    packages: &'a [Package<'a>],
    entry_package: usize,
    entry_module: usize,
    mode: EntryMode,
    traces: bool,
    sources: &'a SourceMap,
    diags: &mut Diagnostics,
    cache: &mut CheckCache,
    memory: Option<MemoryCheck>,
) -> Option<Program> {
    if let Some(memory) = memory {
        let mut lazy_diags = Diagnostics::default();
        let split = std::env::var_os("CARROT_NO_STD_ROUND").is_none();
        let mut program = None;
        if split {
            program = run_rounds(
                packages,
                entry_package,
                entry_module,
                mode,
                traces,
                sources,
                memory,
                &mut lazy_diags,
                cache,
            );
        }
        // No library to check first, or one that reports something: everything is checked in one round.
        if program.is_none() && !cache.cancelled() {
            lazy_diags = Diagnostics::default();
            let (reached, entry) = reached_only(packages, entry_package);
            program = run_check(&reached, entry, entry_module, mode, traces, sources, &mut lazy_diags, cache, true);
        }
        if cache.cancelled() {
            return None;
        }
        if let Some(program) = program
            && !reports_in_library(packages, entry_package, mode, &lazy_diags)
        {
            diags.absorb(lazy_diags);
            return Some(program);
        }
    }
    let (reached, entry) = reached_only(packages, entry_package);
    run_check(&reached, entry, entry_module, mode, traces, sources, diags, cache, false)
}

/// `packages` without the ones no root package reaches through its dependencies, and the new index of the entry
/// package: what a check in one round from source reads. Such a package is in the program only because the bundle of
/// the official packages has it (`spec/ctlib.md`, CL17), and checking it from source would only take time.
fn reached_only<'a>(packages: &[Package<'a>], entry_package: usize) -> (Vec<Package<'a>>, usize) {
    let mut reached: Vec<bool> = packages.iter().map(|p| p.is_root).collect();
    reached[entry_package] = true;
    let mut pending: Vec<usize> = (0..packages.len()).filter(|&i| reached[i]).collect();
    while let Some(package) = pending.pop() {
        for &(_, dep) in &packages[package].deps {
            if !reached[dep] {
                reached[dep] = true;
                pending.push(dep);
            }
        }
    }
    let mut new_index = vec![usize::MAX; packages.len()];
    for (new, old) in (0..packages.len()).filter(|&i| reached[i]).enumerate() {
        new_index[old] = new;
    }
    let kept = (0..packages.len())
        .filter(|&i| reached[i])
        .map(|i| {
            let p = &packages[i];
            Package {
                name: p.name.clone(),
                is_root: p.is_root,
                deps: p.deps.iter().map(|(name, dep)| (name.clone(), new_index[*dep])).collect(),
                root_module: p.root_module,
                official: p.official.clone(),
                library: p.library,
                link_libs: p.link_libs.clone(),
                content: p.content.clone(),
                modules: p.modules.iter().map(|m| Module { file: m.file, path: m.path.clone(), ast: m.ast }).collect(),
            }
        })
        .collect();
    (kept, new_index[entry_package])
}

/// The library an [`EntryMode::Library`] check is of: all of it is checked and reported.
fn built_library(packages: &[Package], entry_package: usize, mode: EntryMode) -> Option<usize> {
    if mode != EntryMode::Library {
        return None;
    }
    packages[entry_package].deps.first().map(|&(_, library)| library)
}

/// Whether an error of `diags` points into a package other than the one being built.
fn reports_in_library(packages: &[Package], entry_package: usize, mode: EntryMode, diags: &Diagnostics) -> bool {
    diags.has_errors() && {
        let built = built_library(packages, entry_package, mode).map(|library| &packages[library]);
        let own = |file| {
            (packages.iter().filter(|p| p.is_root).chain(built)).any(|p| p.modules.iter().any(|m| m.file == file))
        };
        diags.iter().any(|d| d.severity == carrot_diag::Severity::Error && !own(d.span.file))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_check<'a>(
    packages: &'a [Package<'a>],
    entry_package: usize,
    entry_module: usize,
    mode: EntryMode,
    traces: bool,
    sources: &'a SourceMap,
    diags: &mut Diagnostics,
    cache: &mut CheckCache,
    lazy_methods: bool,
) -> Option<Program> {
    let sema_start = std::time::Instant::now();
    let entry = (entry_package, entry_module);
    cache.begin(
        || cache::declaration_fingerprint(&[], packages, lazy_methods, entry, mode, traces, sources),
        || portable_body::domain(&[], packages, lazy_methods, entry, mode, traces, sources),
    );
    let mut sema = Sema::new(packages, entry_package, entry_module, mode, traces, sources);
    sema.lazy_methods = lazy_methods;
    sema.built_library = built_library(packages, entry_package, mode);
    sema.declare_all(diags);
    let (functions, consts, closures) = sema.settle(diags, cache)?;
    let r = sema.finish(functions, consts, closures, diags);
    let bodies_time = cache.stats().check_bodies_time;
    cache.record_timings(sema_start.elapsed().saturating_sub(bodies_time), bodies_time);
    Some(r)
}

/// The chain of the libraries among `packages` (`spec/ctlib.md`, CL13).
fn library_chain(packages: &[Package], sources: &SourceMap) -> library::Chain {
    let described: Vec<library::Described> = packages
        .iter()
        .map(|p| library::Described {
            name: &p.name,
            is_root: p.is_root,
            library: p.library,
            content: p.content.as_deref(),
            deps: &p.deps,
            root_module: p.root_module,
            modules: (p.modules.iter())
                .map(|m| {
                    let file = sources.get(m.file);
                    (m.path.as_slice(), file.path.as_str(), &*file.text)
                })
                .collect(),
        })
        .collect();
    library::chain(&described)
}

/// The packages with the libraries first, in the order of their chain, the new index of each package, and the chain.
/// `None` when no package is a library. The ids a library round gives do not depend on the program,
/// because what comes before a library depends only on the chain.
fn libraries_first<'a>(
    packages: &[Package<'a>],
    sources: &SourceMap,
) -> Option<(Vec<Package<'a>>, Vec<usize>, library::Chain)> {
    let chain = library_chain(packages, sources);
    if chain.order.is_empty() {
        return None;
    }
    let order: Vec<usize> =
        chain.order.iter().copied().chain((0..packages.len()).filter(|i| !chain.order.contains(i))).collect();
    let mut new_index = vec![0; packages.len()];
    for (new, &old) in order.iter().enumerate() {
        new_index[old] = new;
    }
    let reordered: Vec<Package<'a>> = order
        .iter()
        .map(|&old| {
            let p = &packages[old];
            Package {
                name: p.name.clone(),
                is_root: p.is_root,
                deps: p.deps.iter().map(|(name, dep)| (name.clone(), new_index[*dep])).collect(),
                root_module: p.root_module,
                official: p.official.clone(),
                library: p.library,
                content: p.content.clone(),
                link_libs: p.link_libs.clone(),
                modules: p.modules.iter().map(|m| Module { file: m.file, path: m.path.clone(), ast: m.ast }).collect(),
            }
        })
        .collect();
    Some((reordered, new_index, chain))
}

/// The state after the library rounds of the first `layers` packages of `packages`, one round per package (CL11): read from the
/// library stored last in the chain (CL12), then extended with the ones after it, each checked now and stored for the
/// next run. Returns the state and how many packages it has; a package that reports anything ends the chain, and the
/// program's own round checks it and the rest. `None` when not even the first checks, or the run was cancelled.
fn library_rounds<'a>(
    packages: &'a [Package<'a>],
    chain: &library::Chain,
    layers: usize,
    traces: bool,
    sources: &'a SourceMap,
    memory: MemoryCheck,
    cache: &mut CheckCache,
) -> Option<(Sema<'a>, usize)> {
    let keys = &chain.keys[..layers];
    let load = |count: usize, state: &library::State| {
        let modules = packages[..count].iter().flat_map(|p| &p.modules);
        let asts: Vec<&ast::File> = modules.clone().map(|m| m.ast).collect();
        let files: Vec<FileId> = modules.map(|m| m.file).collect();
        let mut sema = snapshot::load(&state.layers(), state.head(), asts, files, EntryMode::Build, traces, sources)?;
        sema.library_keys = keys[..count].to_vec();
        sema.library_consts = sema.const_decls.len();
        Some(sema)
    };
    let mut done: Option<(Sema<'a>, library::State)> = None;
    let mut count = keys.len();
    // The run that makes the bundle of the official packages checks again every package whose state it does not hold:
    // making a library's archive needs the state after it, and the bundle's files keep only the last (CL17).
    if library::make_bundle() {
        while count > 0 && !library::in_memory(&keys[count - 1]) {
            count -= 1;
        }
    }
    // Nothing after a package that is known not to check as a library can be one. The state after the last library
    // says that all of them do, without a look at each one's file.
    let all_checked = count > 0 && library::has_state(&packages[count - 1].name, &keys[count - 1]);
    for (i, key) in keys.iter().enumerate().filter(|_| !all_checked) {
        if library::refused(&packages[i].name, key) {
            count = count.min(i);
            break;
        }
    }
    while count > 0 && done.is_none() {
        done = library::load_state(&packages[count - 1].name, &keys[count - 1])
            .and_then(|state| Some((load(count, &state)?, state)));
        if done.is_none() {
            count -= 1;
        }
    }
    let round_trip = std::env::var_os("CARROT_SNAPSHOT_ROUNDTRIP").is_some();
    while count < keys.len() {
        let (package, key) = (&packages[count], &keys[count]);
        let _key_lock = (!library::is_disabled()).then(|| library::lock_key(key));
        let _held = _key_lock.as_ref().map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        if library::refused(&package.name, key) {
            break;
        }
        // Another thread may have checked and saved this layer while we waited for its lock (issue #2010).
        if let Some(state) = library::load_state(&package.name, key)
            && let Some(sema) = load(count + 1, &state)
        {
            count += 1;
            done = Some((sema, state));
            continue;
        }
        let (before, below) = match done.take() {
            Some((sema, state)) => (sema, Some(state)),
            None => (Sema::empty(EntryMode::Build, traces, sources), None),
        };
        if library::make_bundle() {
            eprintln!("compiling package `{}`", package.name);
        }
        match check_library(before, packages, count, memory, cache) {
            Some(mut sema) => {
                let embedded = sema.globals.embedded.borrow().clone();
                // A bundle of the official packages keeps one state, whole, after the last of them (CL17).
                let bundled = library::make_bundle() && package.library == library::Library::Bundled;
                let last = count + 1 == library::bundled_prefix(packages, keys.len());
                let keep_state = !bundled || count == 0 || last;
                let added =
                    below.filter(|_| !(bundled && last)).and_then(|below| Some((snapshot::save_on(&sema)?, below)));
                let round = match added {
                    Some((added, below)) => library::Round::Added(added, below),
                    None => library::Round::Whole(snapshot::save(&sema)),
                };
                let state = library::save(package, key, &chain.contents[count], sources, &embedded, round, keep_state);
                count += 1;
                if round_trip || count < keys.len() {
                    // Continue from the bytes, not from the state that wrote them: what a later run does, and what
                    // lets the next save leave out the entries its round did not change.
                    sema = load(count, &state).expect("a library's state reads back");
                }
                sema.library_keys = keys[..count].to_vec();
                sema.library_consts = sema.const_decls.len();
                sema.chains = Default::default();
                done = Some((sema, state));
            }
            None if cache.cancelled() => return None,
            None => {
                library::save(package, key, &chain.contents[count], sources, &[], library::Round::Refused, true);
                // The state before it was used up by the attempt; read it again.
                done = below.and_then(|state| Some((load(count, &state)?, state)));
                break;
            }
        }
    }
    // Only a run over the whole chain, every library of which checked, makes the bundle.
    if library::make_bundle() && count == keys.len() && keys.len() == chain.keys.len() {
        library::write_bundle(packages, chain, count);
    }
    done.map(|(sema, _)| (sema, count))
}

/// Checks package `index` of `packages` as a library, on top of the state `sema` of the packages before it, and
/// freezes what checked (CL11). `None` when it reports anything.
fn check_library<'a>(
    mut sema: Sema<'a>,
    packages: &'a [Package<'a>],
    index: usize,
    memory: MemoryCheck,
    cache: &mut CheckCache,
) -> Option<Sema<'a>> {
    sema.lazy_methods = true;
    sema.library = true;
    sema.start = sema.round_start();
    sema.reset_table_flags();
    sema.chains = Default::default();
    sema.add_packages(packages, index..index + 1);
    let mut library_diags = Diagnostics::default();
    sema.declare_all(&mut library_diags);
    let (mut functions, consts, mut closures) = sema.settle(&mut library_diags, cache)?;
    sema.check_declarations(&consts, &mut library_diags);
    sema.check_memory(memory, &mut functions, &consts, &mut closures, &mut library_diags);
    if !library_diags.is_empty() {
        return None;
    }
    sema.globals.derive_methods = sema.derive_methods();
    sema.globals.extended_types.clear();
    sema.freeze(functions, consts, closures);
    if packages[index].library == library::Library::Bundled {
        sema.bundled_consts = sema.const_decls.len();
    }
    Some(sema)
}

/// Which of `packages` the program only has because the bundle of the official packages does (`spec/ctlib.md`, CL17):
/// the ones that come with the compiler and that no other package reaches.
fn dormant(packages: &[Package]) -> Vec<bool> {
    let mut dormant = vec![true; packages.len()];
    let mut pending: Vec<usize> = (0..packages.len())
        .filter(|&i| packages[i].library != library::Library::Bundled || packages[i].name == "std")
        .collect();
    while let Some(i) = pending.pop() {
        if std::mem::replace(&mut dormant[i], false) {
            pending.extend(packages[i].deps.iter().map(|&(_, dep)| dep));
        }
    }
    dormant
}

/// The last round (CL11): the packages of `packages` after the libraries, on top of the library rounds' `sema`. With
/// the program, the first layer whose frozen bodies read annotations at run time of which a later package writes more
/// (`spec/reflection.md`, RFL18), if one does: that layer must be checked together with the package that writes them.
/// Nothing runs the bodies of a `dormant` layer, so what they read does not count.
fn program_round<'a>(
    mut sema: Sema<'a>,
    packages: &'a [Package<'a>],
    dormant: &[bool],
    (entry_package, entry_module): (usize, usize),
    mode: EntryMode,
    diags: &mut Diagnostics,
    cache: &mut CheckCache,
) -> Option<(Program, Option<usize>)> {
    sema.library = false;
    sema.mode = mode;
    sema.start = sema.round_start();
    sema.reset_table_flags();
    sema.chains = Default::default();
    let libraries = sema.globals.packages.len();
    sema.add_packages(packages, libraries..packages.len());
    sema.entry = sema.first_module_of(entry_package) + entry_module;
    sema.built_library = built_library(packages, entry_package, mode);
    sema.declare_all(diags);
    let (functions, consts, closures) = sema.settle(diags, cache)?;
    let stale = sema.stale_value_queries(dormant);
    Some((sema.finish(functions, consts, closures, diags), stale))
}

/// The check in rounds (`spec/ctlib.md`, CL11): each library of the program on top of the ones before it, its bodies
/// checked and frozen, then the other packages on top of them all, reusing those bodies. `None` when no package is a
/// library or `std` reports anything; the caller then checks the program in one round.
#[allow(clippy::too_many_arguments)]
fn run_rounds<'a>(
    packages: &'a [Package<'a>],
    entry_package: usize,
    entry_module: usize,
    mode: EntryMode,
    traces: bool,
    sources: &'a SourceMap,
    memory: MemoryCheck,
    diags: &mut Diagnostics,
    cache: &mut CheckCache,
) -> Option<Program> {
    // When library caching is disabled, skip library rounds so we don't leak `CHCK` snapshots that nothing can reuse
    // (issue #2010); single-round `run_check` reclaims all memory when dropped.
    if library::is_disabled() && std::env::var_os("CARROT_SNAPSHOT_ROUNDTRIP").is_none() {
        return None;
    }
    let sema_start = std::time::Instant::now();
    let (reordered, new_index, chain) = libraries_first(packages, sources)?;
    let entry = (new_index[entry_package], entry_module);
    let mut layers = chain.keys.len();
    let dormant = dormant(&reordered);
    let r = loop {
        let mut library_cache = cache.detached();
        let (sema, count) = library_rounds(&reordered, &chain, layers, traces, sources, memory, &mut library_cache)?;
        let (keys, rest) = (&chain.keys[..count], &reordered[count..]);
        cache.begin(
            || cache::declaration_fingerprint(keys, rest, true, entry, mode, traces, sources),
            || portable_body::domain(keys, rest, true, entry, mode, traces, sources),
        );
        let mut round_diags = Diagnostics::default();
        let (r, stale) = program_round(sema, &reordered, &dormant, entry, mode, &mut round_diags, cache)?;
        match stale {
            // A library reads at run time the annotations the program writes: its bodies are checked again with them.
            Some(layer) if layer < count && layer > 0 => layers = layer,
            // `std` declares no annotation and reads none, so there is always a layer to keep.
            Some(_) => return None,
            None => {
                diags.absorb(round_diags);
                break r;
            }
        }
    };
    let bodies_time = cache.stats().check_bodies_time;
    cache.record_timings(sema_start.elapsed().saturating_sub(bodies_time), bodies_time);
    Some(r)
}

/// The program of the library `layer` of `packages` alone (`spec/ctlib.md`, CL14), on top of the ones before it in
/// the chain: every body it adds, and no `main`. Its functions have the indices and the names they have in every
/// program checked on top of the same libraries, so code compiled from it serves them all. `None` when the chain is
/// shorter than that.
pub fn library_program(
    packages: &[Package],
    layer: usize,
    traces: bool,
    sources: &SourceMap,
    memory: MemoryCheck,
    instantiation_depth: Option<usize>,
    diags: &mut Diagnostics,
) -> Option<Program> {
    let (reordered, _, chain) = libraries_first(packages, sources)?;
    let mut cache = CheckCache::disabled();
    cache.set_instantiation_depth(instantiation_depth);
    if layer >= chain.keys.len() {
        return None;
    }
    let (sema, count) = library_rounds(&reordered, &chain, layer + 1, traces, sources, memory, &mut cache)?;
    if count != layer + 1 {
        return None;
    }
    library_only(sema, layer, diags, &mut cache)
}

/// The program of the last library of `sema`, with nothing added to it.
fn library_only(mut sema: Sema, layer: usize, diags: &mut Diagnostics, cache: &mut CheckCache) -> Option<Program> {
    sema.library = false;
    sema.library_program = Some(layer);
    sema.start = sema.round_start();
    sema.reset_table_flags();
    sema.chains = Default::default();
    sema.declare_all(diags);
    let (functions, consts, closures) = sema.settle(diags, cache)?;
    Some(sema.finish(functions, consts, closures, diags))
}
