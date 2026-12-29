//! The archives of the libraries' compiled code (`spec/ctlib.md`, CL14, CL16): one per library of a program, found in
//! the cache, or made once by compiling every function of the library.

use crate::progress::Status;
use crate::{TempDir, archive, build, format_ms, platform};
use carrot_codegen::LibraryCode;
use carrot_diag::{FileId, SourceMap};
use carrot_query::{Layer, library};
use carrot_sha256::Sha256;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

/// The checked libraries of one front-end run.
pub(crate) struct Libraries<'a> {
    pub(crate) checked: &'a carrot_query::Libraries,
    pub(crate) parsed: &'a [(FileId, carrot_syntax::ast::File)],
}

/// The archives a program links, and the functions they define for it.
pub(crate) struct Archives {
    /// In link order: each library before the ones it uses.
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) functions: HashSet<String>,
    /// The libraries they are of, in the order of the chain.
    pub(crate) layers: Vec<Layer>,
    /// Whether a library other than the first can start the scheduler of `std.task`.
    pub(crate) runs_tasks: bool,
    /// The files the libraries embed.
    pub(crate) embedded: Vec<String>,
    /// Per archive, the functions it defines followed by those of earlier ones it uses, and what each of the first
    /// uses ([`Manifest::uses`]).
    pub(crate) uses: Vec<(Vec<String>, Vec<Vec<usize>>)>,
    /// The functions they define under a plain C name.
    pub(crate) exported: HashSet<String>,
}

impl Archives {
    /// The linker version script of a program whose objects define `defines` and use the library functions `needs`.
    /// `-rdynamic` exports every function of every archive member the link takes, and the linker keeps what is
    /// exported; with the script it exports the Carrot functions the program reaches, as in a build from source, so
    /// a panic backtrace can name them.
    pub(crate) fn version_script(&self, defines: &[String], needs: &[String]) -> String {
        let mut places: HashMap<&str, (usize, usize)> = HashMap::new();
        for (archive, (names, uses)) in self.uses.iter().enumerate() {
            places.extend(names.iter().zip(uses).enumerate().map(|(i, (name, _))| (name.as_str(), (archive, i))));
        }
        let mut reached: BTreeSet<&str> = defines.iter().chain(needs).map(String::as_str).collect();
        let mut pending: Vec<&str> = needs.iter().map(String::as_str).collect();
        while let Some(name) = pending.pop() {
            let Some(&(archive, i)) = places.get(name) else { continue };
            let (names, uses) = &self.uses[archive];
            pending.extend(
                uses[i]
                    .iter()
                    .filter_map(|&to| names.get(to))
                    .filter(|name| reached.insert(name.as_str()))
                    .map(String::as_str),
            );
        }
        // A name between quotes is not a pattern. One with a quote has no spelling there, and is left out. So is a C
        // symbol, which the script does not hide: `lld` refuses a script that names a symbol nothing defines.
        let spelled =
            reached.iter().filter(|name| !name.contains(['"', '\\', '\n']) && !self.exported.contains(**name));
        let names: String = spelled.map(|name| format!("    \"carrot.{name}\";\n")).collect();
        let global = if names.is_empty() { String::new() } else { format!("  global:\n{names}") };
        format!("{{\n{global}  local:\n    carrot.*;\n}};\n")
    }
}

/// What an archive holds and what it was made from besides its key, kept in a text file beside it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Manifest {
    /// Digest of the bytes the linker will actually read, not just of their recipe.
    archive_digest: String,
    /// The library functions the archive defines, and those of earlier libraries it uses.
    defines: Vec<String>,
    needs: Vec<String>,
    /// What each function of `defines` uses, as indices of `defines` followed by `needs`. Only on Linux.
    uses: Vec<Vec<usize>>,
    /// The functions of `defines` whose symbol is a plain C name. Only on Linux.
    exported: Vec<String>,
    /// Each file an `embed` of the library read, and the hash of its contents.
    embedded: Vec<(String, String)>,
    /// The earlier libraries whose private bodies are in the archive, and the hash of their content: compile-time
    /// evaluation ran one, or the archive holds a copy of one that cannot be called from another object.
    copied: Vec<(String, String)>,
    /// Whether the library's code can start the scheduler of `std.task`.
    runs_tasks: bool,
}

impl Manifest {
    fn render(&self) -> String {
        let mut text = format!("sha256 {}\n", self.archive_digest);
        let pairs = |tag: char, list: &[(String, String)]| {
            list.iter().map(|(name, hash)| format!("{tag}{hash} {name}\n")).collect::<String>()
        };
        text.extend(self.defines.iter().map(|name| format!("+{name}\n")));
        text.extend(self.needs.iter().map(|name| format!("-{name}\n")));
        for uses in &self.uses {
            let places: Vec<String> = uses.iter().map(usize::to_string).collect();
            text.push_str(&format!(">{}\n", places.join(" ")));
        }
        text.extend(self.exported.iter().map(|name| format!("x{name}\n")));
        text.push_str(&pairs('e', &self.embedded));
        text.push_str(&pairs('c', &self.copied));
        if self.runs_tasks {
            text.push_str("tasks\n");
        }
        text
    }

    fn parse(text: &str) -> Option<Manifest> {
        let mut lines = text.lines();
        let digest = lines.next()?.strip_prefix("sha256 ")?;
        if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f')) {
            return None;
        }
        let mut manifest = Manifest { archive_digest: digest.into(), ..Default::default() };
        for line in lines {
            if line == "tasks" {
                manifest.runs_tasks = true;
                continue;
            }
            let rest = line.get(1..)?;
            let pair = || rest.split_once(' ').map(|(hash, name)| (name.to_string(), hash.to_string()));
            match line.as_bytes()[0] {
                b'+' => manifest.defines.push(rest.to_string()),
                b'-' => manifest.needs.push(rest.to_string()),
                b'>' => manifest.uses.push(rest.split_whitespace().map(str::parse).collect::<Result<_, _>>().ok()?),
                b'x' => manifest.exported.push(rest.to_string()),
                b'e' => manifest.embedded.push(pair()?),
                b'c' => manifest.copied.push(pair()?),
                _ => return None,
            }
        }
        Some(manifest)
    }

    /// Whether the archive is right for a program whose earlier libraries are `before`, of which `defined` are the
    /// functions of the ones the library depends on.
    fn fits(&self, before: &[Layer], defined: &[&HashSet<String>]) -> bool {
        self.needs.iter().all(|name| defined.iter().any(|functions| functions.contains(name)))
            && self.embedded.iter().all(|(path, hash)| library::content_hash(path).as_ref() == Some(hash))
            && self.copied.iter().all(|(name, hash)| before.iter().any(|l| l.package == *name && l.content == *hash))
    }
}

/// The functions among `names` that have their plain C symbol.
fn exported_functions(program: &carrot_tir::Program, names: &[String]) -> Vec<String> {
    let names: HashSet<&String> = names.iter().collect();
    program
        .functions
        .made()
        .filter(|(_, f)| f.exported && names.contains(&f.name))
        .map(|(_, f)| f.name.clone())
        .collect()
}

/// CPU instructions are part of both code-cache representations. Using a tuned
/// member when rebuilding a portable archive is as unsafe as reusing that archive.
fn archive_code_key(compiler: &str, flags: &str, layer: &Layer, before: &[Layer], cpu: &str, direct: bool) -> String {
    hash_parts(
        [compiler, flags, &layer.package, &layer.content]
            .into_iter()
            .chain(before.iter().flat_map(|l| [l.package.as_str(), &l.interface]))
            // Preserve the key for an unmodified generic profile.
            .chain((cpu != "generic").then_some(cpu))
            .chain(direct.then_some("direct-archive-v2")),
    )
}

fn archive_member_key(compiler: &str, flags: &str, cpu: &str, triple: &str) -> String {
    hash_parts(["archive-member-v1", compiler, flags, cpu, triple])
}

/// An archive in the cache.
struct Stored {
    path: PathBuf,
    manifest: Manifest,
}

type SavedArchive = Result<(Stored, std::time::Duration), String>;

/// What the cache has under a key.
enum Lookup {
    Missing,
    /// The library does not compile on its own: a program compiles what it uses of it.
    Refused,
    Found(Box<Stored>),
}

/// The first line of the manifest of a library that does not compile on its own.
const REFUSED: &str = "refused";

/// Stream instead of reading a potentially very large official archive into compiler memory.
fn archive_digest(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("expected an archive file"));
    }
    let mut hash = Sha256::new();
    let mut bytes = vec![0; 64 * 1024];
    loop {
        match file.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => hash.update(&bytes[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(hash.finish_hex())
}

fn lookup_at(path: &std::path::Path, stem: &str, writable: bool) -> Lookup {
    let Some(text) = std::fs::read_to_string(path).ok() else { return Lookup::Missing };
    if text == REFUSED {
        return Lookup::Refused;
    }
    let Some(manifest) = Manifest::parse(&text) else { return Lookup::Missing };
    let archive_path = path.with_file_name(archive_name(stem, &text));
    if archive_digest(&archive_path).ok().as_ref() != Some(&manifest.archive_digest) {
        return Lookup::Missing;
    }
    if writable {
        library::mark_used(&archive_path);
        library::mark_used(path);
    }
    Lookup::Found(Box::new(Stored { path: archive_path, manifest }))
}

fn lookup(stem: &str) -> Lookup {
    let Some((packaged, user)) = library::code_archive_paths(&format!("{stem}.code")) else { return Lookup::Missing };
    if let Some(path) = packaged {
        match lookup_at(&path, stem, false) {
            Lookup::Missing => {}
            found => return found,
        }
    }
    lookup_at(&user, stem, true)
}

fn cache_destination(name: &str) -> Result<PathBuf, String> {
    library::code_archive_paths(name).map(|(_, user)| user).ok_or_else(|| "the library cache is off".into())
}

/// The name of the archive the manifest `text` is of. Two builds can make different archives for one key at the same
/// time, so each has a name of its own, and the manifest that is stored last decides.
fn archive_name(stem: &str, text: &str) -> String {
    let extension = if platform::windows() { "lib" } else { "a" };
    format!("{stem}-{}.{extension}", &carrot_sha256::hex(text.as_bytes())[..8])
}

fn hash_parts<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let mut key = Sha256::new();
    for part in parts {
        key.update(part.as_bytes());
        key.update(b"\0");
    }
    key.finish_hex()
}

/// One library archive scheduled for parallel compilation.
struct PlannedLibrary {
    layer_index: usize,
    stem: String,
    program: carrot_tir::Program,
    options: carrot_codegen::Options,
    _dir: TempDir,
    object: PathBuf,
    started: std::time::Instant,
}

enum LayerPlan {
    Extra,
    Cached(Stored),
    Build(usize),
}

struct ArchivePlan {
    layers: Vec<Layer>,
    entries: Vec<LayerPlan>,
    pending: Vec<PlannedLibrary>,
    predicted_functions: HashSet<String>,
}

/// Writes `manifest` and the archive of `emitted.objects` into the library cache for `stem`.
fn store_archive(
    checked: &carrot_query::Libraries,
    parsed: &[(FileId, carrot_syntax::ast::File)],
    before: &[Layer],
    stem: &str,
    program: &carrot_tir::Program,
    emitted: &carrot_codegen::Emitted,
) -> Result<Stored, String> {
    let store = |stem: &str, text: &str| {
        let path = cache_destination(&format!("{stem}.code"))?;
        library::store(&path, |staged| std::fs::write(staged, text).map_err(|e| e.to_string()))
    };
    let bodies = emitted.compiled.iter().copied().chain(program.evaluated.iter().map(|f| f.0));
    let copied = checked.private_bodies(program, bodies, parsed);
    let embedded = program.build_inputs.iter();
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let built = tmp.path.join(if platform::windows() { "library.lib" } else { "library.a" });
    archive(&emitted.objects, &built)?;
    let digest = archive_digest(&built).map_err(|e| e.to_string())?;
    let manifest = Manifest {
        archive_digest: digest,
        needs: emitted.library_needs.clone(),
        uses: emitted.library_uses.clone(),
        exported: match platform::linux() {
            true => exported_functions(program, &emitted.library_functions),
            false => Vec::new(),
        },
        // By portable name, so an archive made elsewhere still fits (`spec/ctlib.md`, CL19).
        embedded: embedded
            .filter_map(|p| Some((carrot_diag::portable_path(p).into_owned(), library::content_hash(p)?)))
            .collect(),
        copied: (before.iter().filter(|l| copied.contains(&l.package)))
            .map(|l| (l.package.clone(), l.content.clone()))
            .collect(),
        runs_tasks: emitted.runs_tasks,
        defines: emitted.library_functions.clone(),
    };
    let text = manifest.render();
    let path = cache_destination(&archive_name(stem, &text))?;
    // The manifest goes last. Renaming avoids copying large objects when the
    // temporary directory and cache share a filesystem.
    let published = library::store_or_raced(&path, |staged| {
        std::fs::rename(&built, staged)
            .or_else(|_| std::fs::copy(&built, staged).map(|_| ()))
            .map_err(|e| e.to_string())
    })?;
    // store() tolerates competing writers, but not a damaged object with a matching name.
    if !published && archive_digest(&path).ok().as_ref() != Some(&manifest.archive_digest) {
        return Err("could not publish verified archive in the user cache".into());
    }
    store(stem, &text)?;
    Ok(Stored { path, manifest })
}

impl Libraries<'_> {
    /// Plans the archives for the first `count` libraries of the chain in chain order without running LLVM.
    fn plan_archives(
        &self,
        count: usize,
        checking: bool,
        sources: &SourceMap,
        opts: &carrot_codegen::Options,
        verbose: bool,
    ) -> ArchivePlan {
        let mut layers = self.checked.layers(sources);
        let mut defined: Vec<HashSet<String>> = Vec::new();
        let mut entries: Vec<LayerPlan> = Vec::new();
        let mut pending: Vec<PlannedLibrary> = Vec::new();
        let mut predicted_functions: HashSet<String> = HashSet::new();
        let mut through = 0;

        let store_refused = |stem: &str| {
            if let Ok(path) = cache_destination(&format!("{stem}.code")) {
                let _ = library::store(&path, |staged| std::fs::write(staged, REFUSED).map_err(|e| e.to_string()));
            }
        };

        // The key of `std` stands for the target and everything else every library is checked under.
        let flags = format!(
            "{} {} {checking} {} {}",
            layers.first().map_or("", |layer| layer.key.as_str()),
            opts.opt_level.spelling(),
            opts.debug_assertions,
            opts.overflow_checks
        );
        // A shared library cannot own an executable's thread-local allocator cache or its process-exit callback.
        // Include this choice in both the final archive and incremental member identities.
        let flags = if opts.library { format!("{flags} plain-library-heap") } else { flags };
        let fingerprint = build::compiler_fingerprint();
        let cpu = opts.target_cpu.cache_key();
        // The program does not link the archive of a library the bundle of the official packages gave it, which
        // nothing it uses depends on (CL17); the run that makes the bundle makes every archive.
        let extra = |layer: &Layer| layer.extra && !library::make_bundle();
        // The library itself, and what it can see of the ones before it: an edit inside a private body of one of
        // those leaves this archive as it is (CL16).
        let key_of = |index: usize| {
            let (layer, before) = (&layers[index], &layers[..index]);
            archive_code_key(&fingerprint, &flags, layer, before, &cpu, carrot_codegen::direct_archives_requested())
        };
        // A lookup reads and verifies the whole archive, so they run together. None depends on another.
        let wanted: Vec<usize> = (0..count.min(layers.len())).filter(|&index| !extra(&layers[index])).collect();
        let found = carrot_jobs::read_each(&wanted, |&index| {
            let key = key_of(index);
            let stem = library::file_stem(&layers[index].package, &key);
            let found = lookup(&stem);
            (key, stem, found)
        });
        let mut found = found.into_iter();
        // Each library's program holds the constants of the ones before it, which are evaluated once.
        let mut constants = carrot_interp::Evaluated::default();

        for index in 0..count.min(layers.len()) {
            if extra(&layers[index]) {
                defined.push(HashSet::new());
                entries.push(LayerPlan::Extra);
                through = index + 1;
                continue;
            }
            // An archive takes only from the libraries it depends on, so it is the same in every chain (CL14).
            let usable: Vec<&HashSet<String>> = layers[index].deps.iter().map(|&dep| &defined[dep]).collect();
            let (layer, before) = (&layers[index], &layers[..index]);
            let (key, stem, found) = found.next().expect("every library to link was looked up");
            let stale = match found {
                Lookup::Refused => break,
                Lookup::Found(stored) if stored.manifest.fits(before, &usable) => {
                    let defs: HashSet<String> = stored.manifest.defines.iter().cloned().collect();
                    predicted_functions.extend(defs.iter().cloned());
                    defined.push(defs);
                    entries.push(LayerPlan::Cached(*stored));
                    through = index + 1;
                    continue;
                }
                Lookup::Found(_) => true,
                Lookup::Missing => false,
            };
            let started = std::time::Instant::now();
            if library::state_only_in_bundle(&layer.package, &layer.key) {
                if verbose {
                    eprintln!(
                        "phase library code `{}`: not kept: its checked state is only in the bundle of the official packages",
                        layer.package
                    );
                }
                break;
            }
            let program = match self.checked.program(before.len(), self.parsed, sources, &mut constants) {
                Ok(program) => program,
                Err(message) => {
                    store_refused(&stem);
                    if verbose {
                        eprintln!("phase library code `{}`: not kept: {message}", layer.package);
                    }
                    break;
                }
            };
            // An archive that is right for other versions of the earlier libraries keeps its place, and this one is
            // stored under everything it was made from.
            let stem = if stale {
                let embedded = library::Inputs::of(&layer.package, &layer.key).unwrap_or_default().embedded;
                let hashes = embedded.iter().map(|(_, hash)| hash.as_str());
                let key = hash_parts([key.as_str(), &layer.key].into_iter().chain(hashes));
                let stem = library::file_stem(&layer.package, &key);
                if let Lookup::Found(stored) = lookup(&stem)
                    && stored.manifest.fits(before, &usable)
                {
                    let defs: HashSet<String> = stored.manifest.defines.iter().cloned().collect();
                    predicted_functions.extend(defs.iter().cloned());
                    defined.push(defs);
                    entries.push(LayerPlan::Cached(*stored));
                    through = index + 1;
                    continue;
                }
                stem
            } else {
                stem
            };
            let dir = match TempDir::new() {
                Ok(dir) => dir,
                Err(e) => {
                    if verbose {
                        eprintln!("phase library code `{}`: not kept: {e}", layer.package);
                    }
                    break;
                }
            };
            let object = dir.path.join(if platform::windows() { "library.obj" } else { "library.o" });
            // The archive key contains the full source hash; member keys instead include the
            // exact per-unit bitcode. A stable *link-local* namespace lets unrelated units
            // survive a private-body edit. Duplicate names keep their unique archive prefix.
            let duplicate = layers.iter().enumerate().any(|(i, other)| i != index && other.package == layer.package);
            let share = !duplicate
                && (index > 0 || std::env::var_os("CARROT_STD").is_some())
                && carrot_codegen::direct_archives_requested()
                && !library::make_bundle()
                && std::env::var_os("CARROT_STD_CACHE_DIR").is_none();
            // Naming must not depend on writable cache availability: a shipped archive and a
            // source build under another installation must remain reproducible.
            let namespace = if duplicate {
                stem.clone()
            } else {
                library::file_stem(
                    &layer.package,
                    &hash_parts(["archive-namespace-v1", &layer.package, &layer.interface]),
                )
            };
            let object_cache = share
                .then(|| {
                    let root = cache_destination("archive-members-v1").ok()?;
                    let package_key = carrot_sha256::hex(layer.package.as_bytes());
                    let identity =
                        archive_member_key(&fingerprint, &flags, &cpu, carrot_tir::target::current().triple());
                    Some(carrot_codegen::ObjectCache::archive_members(root.join(&package_key[..16]), identity))
                })
                .flatten();
            let options = carrot_codegen::Options {
                opt_level: opts.opt_level,
                target_cpu: opts.target_cpu,
                debug_assertions: opts.debug_assertions,
                overflow_checks: opts.overflow_checks,
                jobs: opts.jobs,
                library_code: LibraryCode::Build { checking, layer: before.len() },
                shared_library_runtime: opts.library,
                library_functions: usable.iter().flat_map(|functions| functions.iter().cloned()).collect(),
                local_prefix: format!("carrot.lib.{namespace}"),
                object_cache,
                ..Default::default()
            };
            let defines: HashSet<String> = carrot_codegen::library_defines(&program, &options).into_iter().collect();
            predicted_functions.extend(defines.iter().cloned());
            defined.push(defines);
            let pending_idx = pending.len();
            pending.push(PlannedLibrary { layer_index: index, stem, program, options, _dir: dir, object, started });
            entries.push(LayerPlan::Build(pending_idx));
            through = index + 1;
        }
        layers.truncate(through);
        ArchivePlan { layers, entries, pending, predicted_functions }
    }

    /// Assembles [`Archives`] from `plan` and the built `stored` results for `plan.pending`.
    fn assemble_archives(plan: ArchivePlan, mut built: Vec<Option<Stored>>) -> Option<Archives> {
        let mut layers = plan.layers;
        let mut made = Archives {
            paths: Vec::new(),
            functions: HashSet::new(),
            layers: Vec::new(),
            runs_tasks: false,
            embedded: Vec::new(),
            uses: Vec::new(),
            exported: HashSet::new(),
        };
        let mut through = 0;
        for (index, entry) in plan.entries.into_iter().enumerate() {
            let stored = match entry {
                LayerPlan::Extra => {
                    through = index + 1;
                    continue;
                }
                LayerPlan::Cached(stored) => stored,
                LayerPlan::Build(pending_idx) => match built[pending_idx].take() {
                    Some(stored) => stored,
                    None => break,
                },
            };
            through = index + 1;
            made.paths.insert(0, stored.path);
            made.functions.extend(stored.manifest.defines.iter().cloned());
            made.runs_tasks |= index > 0 && stored.manifest.runs_tasks;
            let embedded = stored.manifest.embedded.into_iter();
            made.embedded.extend(embedded.map(|(path, _)| carrot_diag::resolve_portable(&path).display().to_string()));
            let names = stored.manifest.defines.into_iter().chain(stored.manifest.needs).collect();
            made.exported.extend(stored.manifest.exported);
            made.uses.push((names, stored.manifest.uses));
        }
        layers.truncate(through);
        made.layers = layers;
        (!made.paths.is_empty()).then_some(made)
    }

    /// The archives to link a program with that is checked on top of the first `count` libraries of the chain, each
    /// made now when this is the first build to need it, compiled in parallel in one shared thread pool (issue #1522).
    /// `None` when the build compiles the libraries' functions itself, because not even the first archive can be made
    /// or kept; `-v` says why.
    pub(crate) fn archives(
        &self,
        count: usize,
        checking: bool,
        sources: &SourceMap,
        opts: &carrot_codegen::Options,
        verbose: bool,
        status: Option<&Status>,
    ) -> Option<Archives> {
        let plan = self.plan_archives(count, checking, sources, opts, verbose);
        announce_pending(&plan, status);
        if let Some(status) = status {
            status.announce();
        }
        let built = self.compile_pending(&plan, sources, opts.jobs, verbose);
        Self::assemble_archives(plan, built)
    }

    /// Compiles every pending library in `plan` in one shared thread pool, writing each archive and manifest as it
    /// finishes.
    fn compile_pending(
        &self,
        plan: &ArchivePlan,
        sources: &SourceMap,
        threads: usize,
        verbose: bool,
    ) -> Vec<Option<Stored>> {
        if plan.pending.is_empty() {
            return Vec::new();
        }
        let jobs: Vec<carrot_codegen::CompileJob<'_>> = plan
            .pending
            .iter()
            .map(|p| carrot_codegen::CompileJob {
                program: &p.program,
                sources,
                module_name: "library",
                object: p.object.clone(),
                opts: &p.options,
            })
            .collect();
        let layers = &plan.layers;
        let meta: Vec<(usize, &str, std::time::Instant)> =
            plan.pending.iter().map(|p| (p.layer_index, p.stem.as_str(), p.started)).collect();
        let stored: std::sync::Mutex<Vec<Option<SavedArchive>>> =
            std::sync::Mutex::new((0..plan.pending.len()).map(|_| None).collect());
        let progress = library::make_bundle();
        let batch_result = crate::timings::codegen_batch(
            &jobs,
            threads,
            |idx| (layers[meta[idx].0].package.as_str(), "archive"),
            |idx, program, res| {
                let (layer_index, stem, started) = meta[idx];
                let before = &layers[..layer_index];
                let package = layers[layer_index].package.as_str();
                let saved = match res {
                    Ok(emitted) => {
                        if verbose {
                            report_direct_archive(package, emitted);
                        }
                        store_archive(self.checked, self.parsed, before, stem, program, emitted)
                            .map(|s| (s, started.elapsed()))
                    }
                    Err(e) => Err(e.clone()),
                };
                if progress && saved.is_ok() {
                    eprintln!("compiled package `{package}`");
                }
                stored.lock().expect("a codegen thread panicked")[idx] = Some(saved);
            },
        );
        if let Err(message) = batch_result
            && verbose
        {
            eprintln!("phase library code: not kept: {message}");
        }
        stored
            .into_inner()
            .expect("a codegen thread panicked")
            .into_iter()
            .enumerate()
            .map(|(idx, entry)| {
                let package = &plan.layers[plan.pending[idx].layer_index].package;
                match entry {
                    Some(Ok((s, took))) => {
                        if verbose {
                            eprintln!("phase library code `{package}`: {}", format_ms(took));
                        }
                        Some(s)
                    }
                    Some(Err(message)) => {
                        if verbose {
                            eprintln!("phase library code `{package}`: not kept: {message}");
                        }
                        None
                    }
                    None => None,
                }
            })
            .collect()
    }

    /// Plans the library archives for `program` and compiles any missing archives together with `program` in one
    /// shared thread pool (issue #1522). Returns `(archives, emitted, codegen_elapsed)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn archives_and_program(
        &self,
        count: usize,
        checking: bool,
        program: &carrot_tir::Program,
        sources: &SourceMap,
        stem: &str,
        object: &std::path::Path,
        opts: &mut carrot_codegen::Options,
        verbose: bool,
        status: Option<&Status>,
    ) -> Result<(Option<Archives>, carrot_codegen::Emitted, std::time::Duration), String> {
        let plan = self.plan_archives(count, checking, sources, opts, verbose);
        let has_archives = plan.entries.iter().any(|e| !matches!(e, LayerPlan::Extra));
        let can_link = has_archives && carrot_codegen::symbols_are_apart(program, &plan.predicted_functions);
        if !can_link {
            // Still build the archives if `make_bundle` is set (CL17), then compile the program inline.
            if library::make_bundle() {
                announce_pending(&plan, status);
                let _ = self.compile_pending(&plan, sources, opts.jobs, verbose);
            }
            if let Some(status) = status {
                status.announce();
            }
            let started = std::time::Instant::now();
            let emitted = carrot_codegen::emit_object_timed(program, sources, stem, object, opts)?;
            return Ok((None, emitted, started.elapsed()));
        }

        opts.library_code = LibraryCode::Link;
        opts.library_functions = plan.predicted_functions.clone();

        if plan.pending.is_empty() {
            if let Some(status) = status {
                status.announce();
            }
            let archives = Self::assemble_archives(plan, Vec::new());
            let started = std::time::Instant::now();
            let emitted = carrot_codegen::emit_object_timed(program, sources, stem, object, opts)?;
            return Ok((archives, emitted, started.elapsed()));
        }
        announce_pending(&plan, status);
        if let Some(status) = status {
            status.announce();
        }

        let prog_idx = plan.pending.len();
        let mut jobs: Vec<carrot_codegen::CompileJob<'_>> = plan
            .pending
            .iter()
            .map(|p| carrot_codegen::CompileJob {
                program: &p.program,
                sources,
                module_name: "library",
                object: p.object.clone(),
                opts: &p.options,
            })
            .collect();
        jobs.push(carrot_codegen::CompileJob {
            program,
            sources,
            module_name: stem,
            object: object.to_path_buf(),
            opts,
        });

        let layers = &plan.layers;
        let meta: Vec<(usize, &str, std::time::Instant)> =
            plan.pending.iter().map(|p| (p.layer_index, p.stem.as_str(), p.started)).collect();
        let stored: std::sync::Mutex<Vec<Option<SavedArchive>>> =
            std::sync::Mutex::new((0..plan.pending.len()).map(|_| None).collect());
        let prog_started = std::time::Instant::now();
        let prog_elapsed: std::sync::Mutex<Option<std::time::Duration>> = std::sync::Mutex::new(None);
        let progress = library::make_bundle();
        let mut results = crate::timings::codegen_batch(
            &jobs,
            opts.jobs,
            |idx| if idx == prog_idx { (stem, "program") } else { (layers[meta[idx].0].package.as_str(), "archive") },
            |idx, program, res| {
                if idx == prog_idx {
                    *prog_elapsed.lock().expect("a codegen thread panicked") = Some(prog_started.elapsed());
                    return;
                }
                let (layer_index, stem, started) = meta[idx];
                let before = &layers[..layer_index];
                let package = layers[layer_index].package.as_str();
                let saved = match res {
                    Ok(emitted) => {
                        if verbose {
                            report_direct_archive(package, emitted);
                        }
                        store_archive(self.checked, self.parsed, before, stem, program, emitted)
                            .map(|s| (s, started.elapsed()))
                    }
                    Err(e) => Err(e.clone()),
                };
                if progress && saved.is_ok() {
                    eprintln!("compiled package `{package}`");
                }
                stored.lock().expect("a codegen thread panicked")[idx] = Some(saved);
            },
        )?;
        let built: Vec<Option<Stored>> = stored
            .into_inner()
            .expect("a codegen thread panicked")
            .into_iter()
            .enumerate()
            .map(|(idx, entry)| {
                let package = &plan.layers[plan.pending[idx].layer_index].package;
                match entry {
                    Some(Ok((s, took))) => {
                        if verbose {
                            eprintln!("phase library code `{package}`: {}", format_ms(took));
                        }
                        Some(s)
                    }
                    Some(Err(message)) => {
                        if verbose {
                            eprintln!("phase library code `{package}`: not kept: {message}");
                        }
                        None
                    }
                    None => None,
                }
            })
            .collect();
        let all_ok = built.iter().all(Option::is_some);
        let archives = Self::assemble_archives(plan, built);
        if all_ok {
            let emitted = results.pop().expect("program job result")?;
            let elapsed =
                prog_elapsed.into_inner().expect("a codegen thread panicked").unwrap_or_else(|| prog_started.elapsed());
            return Ok((archives, emitted, elapsed));
        }
        // Rare fallback: a library archive failed to write, so recompile the program with only the archives that
        // succeeded (or inline if none did).
        if let Some(archives) = &archives {
            opts.library_code = LibraryCode::Link;
            opts.library_functions = archives.functions.clone();
        } else {
            opts.library_code = LibraryCode::Inline;
            opts.library_functions.clear();
        }
        let started = std::time::Instant::now();
        let emitted = carrot_codegen::emit_object_timed(program, sources, stem, object, opts)?;
        Ok((archives, emitted, started.elapsed()))
    }
}

/// Prints `Compiling <package>` for each library whose archive this build will make.
fn announce_pending(plan: &ArchivePlan, status: Option<&Status>) {
    let Some(status) = status else { return };
    for pending in &plan.pending {
        status.compiling(&plan.layers[pending.layer_index].package);
    }
}

/// Says how the archive of `package` was compiled, when its members were lowered apart.
fn report_direct_archive(package: &str, emitted: &carrot_codegen::Emitted) {
    if emitted.direct_archive_units > 0 {
        let shared = match emitted.shared_functions {
            0 => String::new(),
            n => format!(", {n} function(s) the same as another"),
        };
        eprintln!("  direct archive `{package}`: {} unit(s){shared}", emitted.direct_archive_units);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(package: &str, content: &str) -> Layer {
        let text = |s: &str| s.to_string();
        Layer {
            package: text(package),
            key: text("k"),
            content: text(content),
            interface: text("i"),
            deps: Vec::new(),
            extra: false,
        }
    }

    #[test]
    fn cpu_features_invalidate_both_the_archive_and_its_reusable_object_members() {
        let lib = layer("codec", "same-source");
        let generic = carrot_codegen::CpuBaseline::GENERIC;
        let old_archive_key = hash_parts(["cc", "flags", "codec", "same-source", "direct-archive-v2"]);
        let keys = |cpu: carrot_codegen::CpuBaseline| {
            let contract = cpu.cache_key();
            (
                archive_code_key("cc", "flags", &lib, &[], &contract, true),
                archive_member_key("cc", "flags", &contract, "x86_64-unknown-linux-gnu"),
            )
        };
        let portable = keys(generic);
        assert_eq!(portable.0, old_archive_key);
        let fleet = keys(generic.with_features("+sha,+sse4.1").unwrap());
        assert_ne!(portable.0, fleet.0, "archive lookup reused a tuned binary");
        assert_ne!(portable.1, fleet.1, "archive member lookup reused a tuned object");
        assert_eq!(fleet, keys(generic.with_features("+sse4.1,+sha").unwrap()));
        assert_ne!(fleet, keys(generic.with_features("+sse4.1").unwrap()));
    }

    #[test]
    fn corrupted_or_legacy_code_archives_are_misses_not_link_inputs() {
        let tmp = TempDir::new().unwrap();
        let stem = "fixture";
        let record = tmp.path.join("fixture.code");
        let bytes = vec![0xa5; 140_000]; // exercise multiple streaming reads and a final partial block
        let manifest = Manifest { archive_digest: carrot_sha256::hex(&bytes), ..Default::default() };
        let text = manifest.render();
        std::fs::write(&record, &text).unwrap();
        assert!(matches!(lookup_at(&record, stem, false), Lookup::Missing));
        let path = record.with_file_name(archive_name(stem, &text));
        std::fs::write(&path, &bytes).unwrap();
        assert!(matches!(lookup_at(&record, stem, false), Lookup::Found(_)));
        let mut corrupt = bytes.clone();
        corrupt[70_099] ^= 0x40;
        std::fs::write(&path, corrupt).unwrap();
        assert!(matches!(lookup_at(&record, stem, false), Lookup::Missing));
        std::fs::write(&path, &bytes[..17]).unwrap();
        assert!(matches!(lookup_at(&record, stem, false), Lookup::Missing));
        std::fs::write(&record, "+f\n").unwrap();
        assert!(matches!(lookup_at(&record, stem, false), Lookup::Missing));
    }

    #[test]
    fn a_manifest_reads_back_and_fits_only_the_libraries_it_was_made_with() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let manifest = Manifest {
            archive_digest: "4".repeat(64),
            defines: vec!["app.f".to_string(), "std.vec.List<(i32, str)>.push".to_string()],
            needs: vec!["std.vec.grow".to_string()],
            uses: vec![vec![1, 2], Vec::new()],
            exported: vec!["app.f".to_string()],
            embedded: Vec::new(),
            copied: vec![pair("geometry", "abc")],
            runs_tasks: true,
        };
        assert_eq!(Manifest::parse(&manifest.render()), Some(manifest.clone()));
        let with_input = Manifest { embedded: vec![pair("no such file", "def")], ..manifest.clone() };
        assert_eq!(Manifest::parse(&with_input.render()), Some(with_input.clone()));
        assert_eq!(Manifest::parse("what is this"), None);

        let defined: HashSet<String> = ["std.vec.grow".to_string()].into();
        let before = [layer("std", "s"), layer("geometry", "abc")];
        assert!(manifest.fits(&before, &[&defined]));
        assert!(!manifest.fits(&before, &[&HashSet::new()]), "a function it uses is gone");
        assert!(!manifest.fits(&[layer("geometry", "other")], &[&defined]), "a body it holds a copy of changed");
        assert!(!with_input.fits(&before, &[&defined]), "a file it embeds changed");
    }

    #[test]
    fn a_program_exports_its_functions_and_what_it_reaches_in_the_archives() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let archives = Archives {
            paths: Vec::new(),
            functions: HashSet::new(),
            layers: Vec::new(),
            runs_tasks: false,
            embedded: Vec::new(),
            uses: vec![
                (names(&["std.a", "std.b", "std.unused", "std.c"]), vec![vec![1], vec![0], vec![3], Vec::new()]),
                (names(&["dep.f", "dep.g", "std.b", "c_name"]), vec![vec![2, 3], vec![0]]),
            ],
            exported: ["c_name".to_string()].into(),
        };
        let script = archives.version_script(&names(&["main"]), &names(&["dep.f"]));
        let expected = ["main", "dep.f", "std.a", "std.b"];
        for name in expected {
            assert!(script.contains(&format!("\"carrot.{name}\";")), "{name} is not in {script}");
        }
        assert_eq!(script.matches('"').count(), expected.len() * 2, "{script}");
        assert!(script.contains("local:\n    carrot.*;"), "{script}");
    }
}
