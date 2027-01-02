//! Resident, local analysis service. Requests use bounded newline-delimited JSON and reload the workspace
//! graph from disk before reusing a database. This initial protocol deliberately analyzes code only: build
//! scripts, code generation and running programs stay in the normal CLI path.
use carrot_lsp::json::Json;
use carrot_query::{Analysis, Budget, Db, EntryMode, Options, package};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod verdicts;

const MAX_REQUEST: u64 = 64 * 1024;
const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
const PROTOCOL: u32 = 1;
// Source graphs and syntax trees are not measured in bodies. Cap their count independently.
const MAX_WORKSPACES: usize = 2;

fn identity() -> String {
    format!("{}\nquery: {}", crate::version_text(), carrot_query::library::compiler_identity())
}

// Hash only the configuration values that affect a standalone frontend. No raw environment is sent.
fn config_stamp() -> String {
    let mut sha = carrot_sha256::Sha256::new();
    for key in [
        "CARROT_HOME",
        "CARROT_PACKAGES",
        "CARROT_CONFIG",
        "CARROT_STD_CACHE_DIR",
        "CARROT_TARGET_DIR",
        "CARROT_NO_STD_CACHE",
        "CARROT_STD_CACHE_BUILD_ID",
        "CARROT_NO_STD_ROUND",
        "CARROT_SNAPSHOT_ROUNDTRIP",
        "CARROT_MAKE_BUNDLE",
        "CARROT_JOBS",
        "CARROT_INCREMENTAL",
    ] {
        let value = std::env::var_os(key);
        let mut text = format!("{key}={value:?}");
        // The same relative spelling in two processes with different working directories does not
        // designate the same package, config, or cache. Make that case a clean fallback.
        if matches!(
            key,
            "CARROT_HOME" | "CARROT_PACKAGES" | "CARROT_CONFIG" | "CARROT_STD_CACHE_DIR" | "CARROT_TARGET_DIR"
        ) && let Some(path) = value.as_deref().filter(|v| !v.is_empty()).map(Path::new)
            && path.is_relative()
        {
            text.push_str(&format!(":{:?}", std::env::current_dir()));
        }
        sha.update(&(text.len() as u64).to_le_bytes());
        sha.update(text.as_bytes());
    }
    sha.finish_hex()
}

#[derive(Default)]
struct Resident {
    /// Least recently used first, at most one graph/configuration per canonical entry path.
    sessions: std::collections::VecDeque<Session>,
    verdicts: verdicts::Ledger,
}
struct Session {
    identity: String,
    path: PathBuf,
    profile: String,
    valid_revision: Option<u64>,
    published_revision: Option<u64>,
    db: Db,
    keep: Option<PathBuf>,
    // One checked program, for the memory-origin receipts when saving. Never retain a
    // previous revision's program after a failed analysis.
    last: Option<Analysis>,
}
impl Session {
    /// Saving an idle workspace must use the profile it was checked with, not the global profile
    /// of the last request. Restore the caller's profile before it continues its serialized request.
    fn publish(&mut self) -> Result<u64, &'static str> {
        let revision = self.valid_revision.ok_or("no successful resident revision")?;
        let file = self.keep.as_ref().ok_or("no private cache location")?;
        if self.published_revision != Some(revision) || !file.is_file() {
            let analysis = self.last.as_ref().ok_or("no resident checkpoint")?;
            let previous = carrot_tir::profile::name();
            carrot_tir::profile::set(&self.profile);
            let saved = self.db.checkpoint_resident(file, analysis);
            carrot_tir::profile::set(&previous);
            if !saved {
                return Err("checkpoint was not written");
            }
            self.published_revision = Some(revision);
        }
        Ok(revision)
    }

    fn park(&mut self) {
        let _ = self.publish();
        // Keep the reusable AST, checked bodies and origin cache, not a second full typed output.
        self.last = None;
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.park();
    }
}

/// The graph must match, even if the entry path did not change. Compare the structure that Db consumes,
/// including generated source text; ordinary disk source texts are refreshed independently. An edit that
/// adds or removes an import, file or package cannot reuse the old layout.
fn shape(path: &Path, mode: EntryMode, settings: &str, workspace: &package::Workspace) -> String {
    let mut sha = carrot_sha256::Sha256::new();
    let mut field = |s: &str| {
        sha.update(&(s.len() as u64).to_le_bytes());
        sha.update(s.as_bytes());
    };
    field(&format!("{:?}:{mode:?}:{settings}:{}:{}", path, workspace.entry_package, workspace.entry_module));
    for p in &workspace.packages {
        field(&format!(
            "{:?}",
            (
                &p.name,
                &p.version,
                &p.dir,
                &p.deps,
                &p.build_allow,
                &p.link_libs,
                p.root_module,
                &p.lint,
                &p.lib,
                &p.rust
            )
        ));
        field(&p.modules.len().to_string());
        for m in &p.modules {
            field(&format!("{:?}", (&m.path, &m.file)));
            // Generated and embedded source is part of the layout. Never retain a stale generated module.
            match &m.text {
                Some(std::borrow::Cow::Borrowed(_)) => field("compiler-embedded"),
                Some(std::borrow::Cow::Owned(text)) => {
                    field("generated");
                    field(text);
                }
                None => field("disk"),
            }
        }
    }
    sha.finish_hex()
}

/// A client may reduce retention and request a cooperative deadline. Never let a client grow
/// the default resident budget, or let its timer cancel a later request. The deadline covers
/// query execution (not manifest loading or source I/O), and is polled at compiler boundaries.
fn analyze_limited(db: &mut Db, timeout: Option<u32>) -> Result<Analysis, String> {
    let Some(ms) = timeout else { return db.analyze().map_err(|e| e.to_string()) };
    let cancel = db.cancel_handle();
    if ms == 0 {
        return Err("analysis deadline exceeded".into());
    }
    let expired = std::thread::scope(|scope| {
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let timer_cancel = cancel.clone();
        let timer = scope.spawn(move || {
            if wait.recv_timeout(std::time::Duration::from_millis(u64::from(ms)))
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                timer_cancel.cancel();
                true
            } else {
                false
            }
        });
        let result = db.analyze();
        let _ = done.send(());
        (result, timer.join().expect("deadline timer does not panic"))
    });
    cancel.reset();
    if expired.1 { Err("analysis deadline exceeded".into()) } else { expired.0.map_err(|e| e.to_string()) }
}

fn request_limit(req: &Json, key: &str, max: u32) -> Result<Option<u32>, String> {
    match req.get(key) {
        Json::Null => Ok(None),
        value => value
            .as_u32()
            .filter(|n| *n <= max)
            .map(Some)
            .ok_or_else(|| format!("{key} must be an integer between 0 and {max}")),
    }
}

impl Resident {
    fn analyze(&mut self, req: &Json) -> Result<Json, String> {
        let timeout = request_limit(req, "timeout_ms", 120_000)?;
        let max_bodies = Budget::default().bodies as u32;
        let bodies = request_limit(req, "retain_bodies", max_bodies)?.unwrap_or(max_bodies);
        let path = PathBuf::from(req.get("path").as_str().ok_or("path is required")?);
        if !path.is_absolute() {
            return Err("analysis path must be absolute".into());
        }
        let path = path.canonicalize().map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
        let mode = match req.get("mode").as_str().unwrap_or("check") {
            "check" => EntryMode::Build,
            "test" => EntryMode::Test,
            other => return Err(format!("unsupported analysis mode `{other}`")),
        };
        let strict_cli = req.get("strict_cli").as_bool() == Some(true);
        let release = req.get("release").as_bool().unwrap_or(false);
        let debug_assertions = if strict_cli {
            req.get("debug_assertions").as_bool().ok_or("missing resolved debug assertions")?
        } else {
            !release
        };
        let overflow_checks = if strict_cli {
            req.get("overflow_checks").as_bool().ok_or("missing resolved overflow policy")?
        } else {
            !release
        };
        let profile = if strict_cli {
            req.get("profile").as_str().filter(|s| !s.is_empty() && s.len() <= 255).ok_or("missing resolved profile")?
        } else if release {
            "release"
        } else {
            "dev"
        };
        let const_steps = if strict_cli {
            req.get("const_steps")
                .as_str()
                .map(|s| s.parse::<u64>())
                .transpose()
                .map_err(|_| "invalid constexpr step limit")?
        } else {
            None
        };
        let instantiation_depth = if strict_cli {
            req.get("instantiation_depth")
                .as_str()
                .map(|s| s.parse::<usize>())
                .transpose()
                .map_err(|_| "invalid instantiation depth")?
        } else {
            None
        };
        let jobs = if strict_cli { req.get("jobs").as_u32().ok_or("missing compile job count")? as usize } else { 1 };
        if strict_cli
            && (req.get("config").as_str() != Some(&config_stamp())
                || req.get("target").as_str() != Some(carrot_tir::target::current().triple())
                || jobs == 0
                || jobs > 1024)
        {
            return Err("unsupported resident configuration: use the standalone compiler".into());
        }
        carrot_tir::profile::set(profile);
        let workspace = package::load_selected(&path, mode, &Default::default())?;
        // Never execute build scripts or foreign tools in a long-lived analysis process. Validate
        // the entry's library declaration too: the ordinary driver does so even for source-only checks.
        if !workspace.foreign.aliases.is_empty()
            || workspace.foreign.issues.iter().any(|issue| issue.code != "foreign-note")
            || crate::library::validate(&workspace.packages[workspace.entry_package]).is_err()
            || workspace.packages.iter().any(|p| crate::build::has_script(p) || crate::rust_build::has_crates(p))
        {
            return Err("this package needs the standalone frontend".into());
        }
        let settings = format!(
            "{profile:?}:{release}:{overflow_checks}:{debug_assertions}:{const_steps:?}:{instantiation_depth:?}:{jobs}"
        );
        let identity = shape(&path, mode, &settings, &workspace);
        if let Some(active) = self.sessions.back_mut()
            && active.identity != identity
        {
            active.park();
        }
        let previous = self.sessions.iter().position(|s| s.path == path).and_then(|i| self.sessions.remove(i));
        let reused = previous.as_ref().is_some_and(|s| s.identity == identity);
        if let Some(previous) = previous.filter(|s| s.identity == identity) {
            self.sessions.push_back(previous);
        } else {
            // Evict before building a third graph; the victim's last successful revision was parked.
            if self.sessions.len() >= MAX_WORKSPACES {
                self.sessions.pop_front();
            }
            let options = Options {
                mode,
                release,
                overflow_checks,
                debug_assertions,
                const_steps,
                instantiation_depth,
                jobs,
                lazy_methods: true,
                ..Options::default()
            };
            let mut db = Db::from_workspace(&workspace, &Default::default(), options)?;
            let keep = package::home_dir()
                .filter(|_| std::env::var("CARROT_INCREMENTAL").as_deref() != Ok("0"))
                .and_then(|home| {
                    let directory = home.join("cache").join("daemon");
                    std::fs::create_dir_all(&directory).ok()?;
                    Some(directory.join(format!("{identity}.ctincr")))
                });
            if let Some(path) = &keep {
                db.restore_resident(path);
            }
            self.sessions.push_back(Session {
                identity,
                path,
                profile: profile.to_owned(),
                db,
                keep,
                valid_revision: None,
                published_revision: None,
                last: None,
            });
        }
        // Split the caller's budget, not the default budget per open workspace. Reserve the odd
        // final slot for the active workspace. Even a zero-budget/cancelled request trims idle DBs.
        let count = self.sessions.len();
        let quota = bodies as usize / count;
        let active_quota = quota + bodies as usize % count;
        for parked in self.sessions.iter_mut().take(count - 1) {
            parked.db.set_budget(Budget { bodies: quota });
        }
        let parked_bodies: usize = self.sessions.iter().take(count - 1).map(|s| s.db.remembered_bodies()).sum();
        let session = self.sessions.back_mut().expect("created resident database");
        let db = &mut session.db;
        session.valid_revision = None;
        session.last = None;
        db.set_budget(Budget { bodies: active_quota });
        if reused {
            // Read all ordinary sources before mutating any of them; an error must not leave a partial update.
            let changes = workspace
                .packages
                .iter()
                .flat_map(|p| &p.modules)
                .filter(|m| m.text.is_none())
                .map(|m| {
                    let file = m.file.display().to_string();
                    let text = std::fs::read_to_string(&m.file).map_err(|e| format!("cannot read {file}: {e}"))?;
                    Ok((package::source_path_text(&m.file), text))
                })
                .collect::<Result<Vec<_>, String>>()?;
            for (file, text) in changes {
                db.set_file(&file, &text);
            }
        }
        let analysis = analyze_limited(db, timeout).inspect_err(|_| {
            // Cancellation can leave entries created before the final ordinary eviction point.
            db.set_budget(Budget { bodies: active_quota });
        })?;
        let stats = db.stats();
        let mut response = Json::obj()
            .with("ok", !analysis.diagnostics.has_errors())
            .with("diagnostics", analysis.diagnostics.render(db.sources()))
            .with("revision", analysis.revision)
            .with("reused_workspace", reused)
            .with("resident_workspaces", count)
            .with("resident_bodies", parked_bodies + db.remembered_bodies())
            .with("files_parsed", stats.files_parsed.len())
            .with("body_checks", stats.body_checks)
            .with("bodies_reused", stats.bodies_reused)
            .with("memory_reused", stats.memory_reused);
        if strict_cli {
            let render = carrot_diag::RenderOptions {
                color: req.get("color").as_bool().unwrap_or(false),
                width: req.get("width").as_u32().unwrap_or(80) as usize,
                hyperlinks: req.get("hyperlinks").as_bool().unwrap_or(false),
                ..Default::default()
            };
            let display = analysis.diagnostics.render_with(db.sources(), &render);
            response = response.with("human", display.text).with("errors", display.total);
        }
        if !analysis.diagnostics.has_errors() {
            session.valid_revision = Some(analysis.revision);
            session.last = Some(analysis);
        }
        Ok(response)
    }

    // A cold code generator or editor can ask for the last analyzed revision of this root.
    // It supplies neither an output path nor a program to execute. The recipient validates
    // the memo against its own source texts; an edit racing this request remains visible.
    fn checkpoint(&mut self, req: &Json) -> Result<Json, String> {
        if req.get("config").as_str() != Some(&config_stamp()) {
            return Err("unsupported resident configuration".into());
        }
        let path = Path::new(req.get("path").as_str().ok_or("missing path")?);
        if !path.is_absolute() {
            return Err("checkpoint path must be absolute".into());
        }
        let root = path.canonicalize().map_err(|e| e.to_string())?;
        let session = self.sessions.iter_mut().find(|s| s.path == root).ok_or("no warm workspace")?;
        let revision = session.publish()?;
        Ok(Json::obj().with("key", session.identity.clone()).with("revision", revision))
    }

    fn respond(&mut self, req: &Json) -> (Json, bool) {
        let id = req.get("id").clone();
        let version = identity();
        let base = Json::obj().with("id", id).with("protocol", PROTOCOL).with("compiler", version.clone());
        let method = req.get("method").as_str().unwrap_or("");
        if method == "hello" {
            // Embedders can negotiate strict CLI parity without guessing a server's option stamp.
            let info = Json::obj()
                .with("ok", true)
                .with("config", config_stamp())
                .with("target", carrot_tir::target::current().triple());
            return (base.with("result", info), false);
        }
        if req.get("protocol").as_u32() != Some(PROTOCOL) || req.get("compiler").as_str() != Some(&version) {
            return (base.with("error", "incompatible compiler or protocol"), false);
        }
        match method {
            "verdicts" => {
                // In particular, CARROT_TARGET_DIR must resolve identically in both processes.
                // Never answer using another target's receipts, even when the source path matches.
                if req.get("config").as_str() != Some(&config_stamp()) {
                    return (base.with("error", "incompatible verdict configuration"), false);
                }
                match self.verdicts.evaluate(req) {
                    Ok(rows) => (base.with("result", rows), false),
                    Err(error) => (base.with("error", error), false),
                }
            }
            "checkpoint" => match self.checkpoint(req) {
                Ok(result) => (base.with("result", result), false),
                Err(error) => (base.with("error", error), false),
            },
            "analyze" => match self.analyze(req) {
                Ok(result) => (base.with("result", result), false),
                Err(error) => {
                    // A manifest, loader, or cancellation error must not leave the previous disk
                    // revision advertised as current. Do not disturb an unrelated project's DB.
                    if let Some(path) = req.get("path").as_str().map(Path::new).filter(|p| p.is_absolute())
                        && let Ok(path) = path.canonicalize()
                        && let Some(s) = self.sessions.iter_mut().find(|s| s.path == path)
                    {
                        s.valid_revision = None;
                        s.last = None;
                    }
                    (base.with("error", error), false)
                }
            },
            "stop" => {
                self.sessions.clear();
                (base.with("result", Json::obj().with("ok", true)), true)
            }
            _ => (base.with("error", "unknown daemon method"), false),
        }
    }
}

/// A request is at most 64 KiB, including its newline. Refuse a longer frame without allocating it.
fn line(input: &mut impl BufRead, limit: u64) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    let count = input.take(limit + 1).read_until(b'\n', &mut bytes)?;
    if count == 0 {
        return Ok(None);
    }
    if count as u64 > limit || bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid or oversized daemon frame"));
    }
    String::from_utf8(bytes).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn serve_stream(state: &mut Resident, input: &mut impl BufRead, output: &mut impl Write) -> io::Result<bool> {
    while let Some(text) = line(input, MAX_REQUEST)? {
        let (response, stop) = match Json::parse(&text) {
            Ok(req) => state.respond(&req),
            Err(error) => (Json::obj().with("error", error), false),
        };
        let text = response.to_text();
        if text.len() as u64 >= MAX_RESPONSE {
            writeln!(output, "{{\"error\":\"daemon response too large\"}}")?;
        } else {
            writeln!(output, "{text}")?;
        }
        output.flush()?;
        if stop {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(any(unix, windows))]
fn cli_request(base: Json, target: &Path, options: &crate::CompileOptions) -> Json {
    let render = crate::render_options(options.diagnostics, std::io::IsTerminal::is_terminal(&std::io::stderr()));
    let tests = options.mode == EntryMode::Test || crate::library::dir_is_any_library(target);
    let mut req = base
        .with("path", package::source_path_text(target))
        .with("mode", if tests { "test" } else { "check" })
        .with("strict_cli", true)
        .with("config", config_stamp())
        .with("target", carrot_tir::target::current().triple())
        .with("profile", options.profile.name.clone())
        .with("release", !options.profile.debug_assertions)
        .with("debug_assertions", options.profile.debug_assertions)
        .with("overflow_checks", options.profile.overflow_checks)
        .with("jobs", options.jobs)
        .with("color", render.color)
        .with("width", render.width)
        .with("hyperlinks", render.hyperlinks);
    if let Some(steps) = options.const_steps {
        req = req.with("const_steps", steps.to_string());
    }
    if let Some(depth) = options.instantiation_depth {
        req = req.with("instantiation_depth", depth.to_string());
    }
    req
}

#[cfg(windows)]
#[path = "daemon/windows.rs"]
mod local;

#[cfg(unix)]
mod local {
    use super::*;
    use std::fs::{self, DirBuilder};
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::{Duration, Instant};

    fn socket() -> Result<PathBuf, String> {
        let home = package::home_dir().ok_or("cannot find CARROT_HOME")?;
        let dir = home.join("daemon");
        fs::create_dir_all(&home).map_err(|e| e.to_string())?;
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
        let meta = fs::symlink_metadata(&dir).map_err(|e| e.to_string())?;
        if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
            return Err("daemon directory must be a real owner-only directory (0700)".into());
        }
        Ok(dir.join("analysis.sock"))
    }

    fn request(path: &Path, method: &str, target: Option<&Path>, test: bool) -> Result<Json, String> {
        let mut req =
            Json::obj().with("id", 1u32).with("method", method).with("protocol", PROTOCOL).with("compiler", identity());
        if let Some(target) = target {
            req = req.with("path", package::source_path_text(target)).with("mode", if test { "test" } else { "check" });
        }
        exchange(path, req)
    }

    fn exchange(path: &Path, req: Json) -> Result<Json, String> {
        exchange_with_timeout(path, req, Duration::from_secs(120))
    }

    fn exchange_with_timeout(path: &Path, req: Json, timeout: Duration) -> Result<Json, String> {
        let mut frame = req.to_text();
        frame.push('\n');
        if frame.len() as u64 > MAX_REQUEST {
            return Err("daemon request exceeds the protocol limit".into());
        }
        let mut stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
        stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        stream.set_write_timeout(Some(timeout.min(Duration::from_secs(10)))).map_err(|e| e.to_string())?;
        stream.write_all(frame.as_bytes()).map_err(|e| e.to_string())?;
        let text = line(&mut io::BufReader::new(&stream), MAX_RESPONSE)
            .map_err(|e| e.to_string())?
            .ok_or("daemon closed connection")?;
        let response = Json::parse(&text)?;
        if response.get("id").as_u32() != Some(1)
            || response.get("protocol").as_u32() != Some(PROTOCOL)
            || response.get("compiler").as_str() != Some(&identity())
        {
            return Err("daemon version or response ID mismatch".into());
        }
        if let Some(error) = response.get("error").as_str() {
            return Err(error.into());
        }
        Ok(response.get("result").clone())
    }

    pub(super) fn checkpoint(target: &Path) -> Option<String> {
        let req = Json::obj()
            .with("id", 1u32)
            .with("method", "checkpoint")
            .with("protocol", PROTOCOL)
            .with("compiler", identity())
            .with("config", config_stamp())
            .with("path", package::source_path_text(target));
        exchange(&socket().ok()?, req).ok()?.get("key").as_str().map(str::to_owned)
    }

    pub(super) fn verdicts(req: Json) -> Option<Json> {
        // Test execution may always read the same receipts locally instead of waiting for a busy daemon.
        exchange_with_timeout(&socket().ok()?, req, Duration::from_secs(2)).ok()
    }

    pub(super) fn check_cli(target: &Path, options: &crate::CompileOptions) -> Option<Json> {
        let base = Json::obj()
            .with("id", 1u32)
            .with("method", "analyze")
            .with("protocol", PROTOCOL)
            .with("compiler", identity());
        exchange(&socket().ok()?, cli_request(base, target, options)).ok()
    }

    fn serve(path: &Path) -> Result<(), String> {
        // Only a private directory is allowed; bind without unlinking an existing endpoint, even if stale.
        let listener = UnixListener::bind(path).map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_file(&self.0);
            }
        }
        let _cleanup = Cleanup(path.to_path_buf());
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
        let mut state = Resident::default();
        for connection in listener.incoming() {
            let mut connection = connection.map_err(|e| e.to_string())?;
            connection.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
            connection.set_write_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
            let mut reader = io::BufReader::new(connection.try_clone().map_err(|e| e.to_string())?);
            // A single client request is serialized; close after the reply so idle clients cannot hold the daemon.
            if let Ok(Some(text)) = line(&mut reader, MAX_REQUEST) {
                let (response, stop) = match Json::parse(&text) {
                    Ok(req) => state.respond(&req),
                    Err(error) => (Json::obj().with("error", error), false),
                };
                let text = response.to_text();
                if text.len() as u64 >= MAX_RESPONSE {
                    let _ = writeln!(connection, "{{\"error\":\"daemon response too large\"}}");
                } else {
                    let _ = writeln!(connection, "{text}");
                }
                if stop {
                    break;
                }
            }
        }
        Ok(())
    }

    pub(super) fn run(args: &[String]) -> Result<ExitCode, String> {
        let path = socket()?;
        match args {
            [cmd] if cmd == "serve" => {
                serve(&path)?;
                Ok(ExitCode::SUCCESS)
            }
            [cmd] if cmd == "start" => {
                if request(&path, "hello", None, false).is_ok() {
                    println!("daemon already running");
                    return Ok(ExitCode::SUCCESS);
                }
                // Clean only a verified socket left by a dead daemon in the private directory. Do not remove
                // another compiler's active/incompatible endpoint or arbitrary filesystem entries.
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.file_type().is_socket() => match UnixStream::connect(&path) {
                        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                            fs::remove_file(&path).map_err(|e| e.to_string())?
                        }
                        _ => return Err("daemon socket is active or inaccessible".into()),
                    },
                    Ok(_) => return Err("daemon path already exists and is not a socket".into()),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
                let log_path = path.with_file_name(format!("startup-{}.log", std::process::id()));
                let log = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&log_path)
                    .map_err(|e| e.to_string())?;
                struct RemoveLog(PathBuf);
                impl Drop for RemoveLog {
                    fn drop(&mut self) {
                        let _ = fs::remove_file(&self.0);
                    }
                }
                let _log = RemoveLog(log_path.clone());
                let mut child = std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
                    .args(["daemon", "serve"])
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(log)
                    .spawn()
                    .map_err(|e| e.to_string())?;
                let until = Instant::now() + Duration::from_secs(5);
                loop {
                    if request(&path, "hello", None, false).is_ok() {
                        println!("daemon started");
                        return Ok(ExitCode::SUCCESS);
                    }
                    if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                        let mut detail = String::new();
                        if let Ok(file) = fs::File::open(&log_path) {
                            let _ = file.take(16 * 1024).read_to_string(&mut detail);
                        }
                        return Err(format!("daemon exited during startup: {}", detail.trim()));
                    }
                    if Instant::now() >= until {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err("daemon startup timed out".into());
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
            [cmd] if cmd == "status" => {
                request(&path, "hello", None, false)?;
                println!("daemon running");
                Ok(ExitCode::SUCCESS)
            }
            [cmd] if cmd == "stop" => {
                request(&path, "stop", None, false)?;
                println!("daemon stopped");
                Ok(ExitCode::SUCCESS)
            }
            [cmd, target] if cmd == "check" || cmd == "test-check" => {
                let target = Path::new(target).canonicalize().map_err(|e| e.to_string())?;
                let result = request(&path, "analyze", Some(&target), cmd == "test-check")?;
                println!("{}", result.to_text());
                Ok(if result.get("ok").as_bool() == Some(true) { ExitCode::SUCCESS } else { ExitCode::from(1) })
            }
            _ => Err("usage: carrot daemon start|status|stop|serve [--stdio]|check PATH|test-check PATH".into()),
        }
    }
}

pub(crate) fn enabled() -> bool {
    cfg!(any(unix, windows)) && std::env::var("CARROT_DAEMON").as_deref() == Ok("1") && !crate::timings::is_active()
}

/// Probe one ordered batch of (test identity, cone/policy digest) in the optional resident ledger.
/// Failure is distinct from a verified `false`: the caller may fall back to its ordinary disk lookup.
/// Requests have no client-supplied output path and cannot manufacture or publish a passing verdict.
pub(crate) fn probe_verdicts(root: &Path, entries: &[(&str, &str)]) -> Option<Vec<bool>> {
    #[cfg(any(unix, windows))]
    if enabled() && !entries.is_empty() && entries.len() <= crate::test_runner::verdicts::MAX_BATCH {
        // JSON cannot represent non-UTF-8 OS paths losslessly; use the local receipt reader instead.
        let root = root.canonicalize().ok()?;
        root.to_str()?;
        let rows = entries
            .iter()
            .map(|&(id, digest)| Json::Arr(vec![Json::Str(id.into()), Json::Str(digest.into())]))
            .collect();
        let request = Json::obj()
            .with("id", 1u32)
            .with("method", "verdicts")
            .with("protocol", PROTOCOL)
            .with("compiler", identity())
            .with("config", config_stamp())
            .with("path", package::source_path_text(&root))
            .with("entries", Json::Arr(rows));
        let Json::Arr(result) = local::verdicts(request)? else { return None };
        if result.len() != entries.len() {
            return None;
        }
        let hits: Vec<bool> = result.iter().map(Json::as_bool).collect::<Option<_>>()?;
        if std::env::var("CARROT_TRACE_DAEMON").as_deref() == Ok("1") {
            eprintln!("daemon: verified test verdict batch");
        }
        return Some(hits);
    }
    let _ = (root, entries);
    None
}

/// Look up only a cache token from the authenticated local service; never accept an arbitrary
/// filesystem path from a response. Absence, incompatible versions, or no warm analysis is a miss.
pub(crate) fn seed(target: &Path) -> Option<PathBuf> {
    #[cfg(any(unix, windows))]
    if enabled() && std::env::var("CARROT_INCREMENTAL").as_deref() != Ok("0") {
        let key = local::checkpoint(&target.canonicalize().ok()?)?;
        if key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit()) {
            let path = package::home_dir()?.join("cache").join("daemon").join(format!("{key}.ctincr"));
            return std::fs::symlink_metadata(&path).ok()?.is_file().then_some(path);
        }
    }
    let _ = target;
    None
}

/// The caller has parsed the existing CLI flags, resolved the profile and synchronized the exact graph.
/// Normal package diagnostics use canonical source paths; preserve the caller's label in the summary.
pub(crate) fn try_check(target: &Path, label: &Path, options: &crate::CompileOptions) -> Option<ExitCode> {
    #[cfg(any(unix, windows))]
    {
        let canonical = target.canonicalize().ok()?;
        if !target.is_dir() {
            // A standalone file's display path is the caller's spelling. Preserve that exactly;
            // Windows alone adds a mechanical verbatim prefix during canonicalization.
            if !target.is_absolute() || !crate::library::standalone_source(target) {
                return None;
            }
            #[cfg(windows)]
            let same = target.to_str().is_some()
                && canonical.to_str().is_some()
                && package::source_path_text(&canonical) == package::source_path_text(target);
            #[cfg(not(windows))]
            let same = canonical.as_path() == target;
            if !same {
                return None;
            }
        }
        let result = local::check_cli(&canonical, options)?;
        let ok = result.get("ok").as_bool()?;
        let errors = result.get("errors").as_u32()?;
        let diagnostics = result.get("human").as_str()?;
        if std::env::var("CARROT_TRACE_DAEMON").as_deref() == Ok("1") {
            eprintln!("daemon: analyzed resident workspace");
        }
        eprint!("{diagnostics}");
        if !ok {
            let suffix = if errors == 1 { "" } else { "s" };
            eprintln!("error: could not check {} ({errors} error{suffix})", label.display());
            eprintln!("note: for an explanation of an error code, run `carrot explain <code>`");
        }
        Some(if ok { ExitCode::SUCCESS } else { ExitCode::from(1) })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, label, options);
        None
    }
}

pub(crate) fn run(args: &[String]) -> ExitCode {
    let result = if args == ["serve", "--stdio"] {
        serve_stream(&mut Resident::default(), &mut io::stdin().lock(), &mut io::stdout().lock())
            .map(|_| ExitCode::SUCCESS)
            .map_err(|e| e.to_string())
    } else {
        #[cfg(any(unix, windows))]
        {
            local::run(args)
        }
        #[cfg(not(any(unix, windows)))]
        {
            Err("this platform currently supports `carrot daemon serve --stdio` only".into())
        }
    };
    result.unwrap_or_else(|error| {
        eprintln!("daemon: {error}");
        ExitCode::from(1)
    })
}
