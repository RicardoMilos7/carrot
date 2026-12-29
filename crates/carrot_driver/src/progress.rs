//! Cargo-style progress lines for the ordinary build, run, and check commands (`spec/build-tool.md`, BT8).
//!
//! The lines go to standard error and are only printed for human diagnostics without `-q` or `-v`. `-v` keeps the
//! detailed phase timings, and every non-human diagnostic format stays machine-readable without extra lines.

use crate::CompileOptions;
use crate::profile::Profile;
use carrot_diag::DiagnosticFormat;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The widest status word, so all status words end at the same column as in Cargo's output.
const STATUS_WIDTH: usize = 12;

/// One compilation unit's start time and profile.
struct Unit {
    verb: String,
    label: String,
    announced: bool,
    profile: String,
    flags: String,
    started: Instant,
}

/// Progress output state. A configured status has no active unit until a compilation begins; finish lines are
/// no-ops when no unit is active.
pub(crate) struct Status {
    color: bool,
    unit: Mutex<Option<Unit>>,
}

/// The configured progress reporter for `options`, or `None` when status lines are off. Default progress is for an
/// interactive terminal; `CARROT_PROGRESS=always` forces it and `never` turns it off.
pub(crate) fn settings(diagnostics: &crate::DiagnosticOptions, verbose: bool) -> Option<Arc<Status>> {
    if verbose || diagnostics.quiet || diagnostics.format != DiagnosticFormat::Human {
        return None;
    }
    let terminal = std::io::stderr().is_terminal();
    let show = match std::env::var("CARROT_PROGRESS").ok().as_deref().map(str::trim) {
        Some("always") => true,
        Some("never") => false,
        _ => terminal,
    };
    if !show {
        return None;
    }
    let color = crate::render_options(diagnostics, terminal).color;
    Some(Arc::new(Status { color, unit: Mutex::new(None) }))
}

impl Status {
    /// Whether this status belongs to one active compilation unit.
    pub(crate) fn is_unit(&self) -> bool {
        self.unit.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    fn emit(&self, verb: &str, detail: &str) {
        let padding = " ".repeat(STATUS_WIDTH.saturating_sub(verb.len()));
        let word = if self.color { format!("\x1b[1;32m{verb}\x1b[0m") } else { verb.to_string() };
        let mut stderr = std::io::stderr().lock();
        let _ = writeln!(stderr, "{padding}{word} {detail}");
        let _ = stderr.flush();
    }

    /// Starts a unit and remembers its start time and profile. Its `Compiling` line is printed by
    /// [`Status::announce`], after any dependency lines that come first.
    pub(crate) fn begin(settings: &Status, verb: &str, target: &Path, profile: &Profile, debug: bool) -> Arc<Status> {
        let unit = Unit {
            verb: verb.to_string(),
            label: target_label(target),
            announced: false,
            profile: profile.name.clone(),
            flags: profile_flags(profile, debug),
            started: Instant::now(),
        };
        Arc::new(Status { color: settings.color, unit: Mutex::new(Some(unit)) })
    }

    /// Prints the entry unit's `Compiling`/`Checking` line once, after any dependency lines before it.
    pub(crate) fn announce(&self) {
        let line = {
            let mut state = self.unit.lock().unwrap_or_else(|e| e.into_inner());
            let Some(unit) = state.as_mut() else { return };
            if unit.announced {
                return;
            }
            unit.announced = true;
            (unit.verb.clone(), unit.label.clone())
        };
        self.emit(&line.0, &line.1);
    }

    /// Prints the `Compiling <name>` line for a dependency whose code is being compiled now.
    pub(crate) fn compiling(&self, package: &str) {
        if self.is_unit() {
            self.emit("Compiling", package);
        }
    }

    /// Prints the final `Finished` line once and retires the unit.
    pub(crate) fn finish(&self) {
        let Some(unit) = self.unit.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        if !unit.announced {
            self.emit(&unit.verb, &unit.label);
        }
        let elapsed = unit.started.elapsed().as_secs_f64();
        self.emit("Finished", &format!("`{}` profile {} target(s) in {elapsed:.2}s", unit.profile, unit.flags));
    }
}

/// Prints the `Running \`program\`` line of `carrot run`.
pub(crate) fn running(settings: Option<&Status>, program: &str) {
    if let Some(status) = settings {
        status.emit("Running", &format!("`{program}`"));
    }
}

/// Starts a fresh per-unit status for `options` (when it has configured progress) and returns the options carrying
/// that unit. A configured status with no unit yet is the command-level configuration.
pub(crate) fn with_progress<'a>(options: &CompileOptions<'a>, verb: &str, target: &Path) -> CompileOptions<'a> {
    let mut local = options.clone();
    if !options.verbose
        && let Some(settings) = options.status.as_deref()
        && !settings.is_unit()
    {
        local.status = Some(Status::begin(settings, verb, target, &options.profile, options.debug));
    }
    local
}

/// Prints the `Finished` line for an active unit if `options` carries one.
pub(crate) fn finish(options: &CompileOptions) {
    if let Some(status) = options.status.as_deref() {
        status.finish();
    }
}

/// Prints the entry unit's `Compiling` line if it has not been printed yet.
pub(crate) fn announce(options: &CompileOptions) {
    if let Some(status) = options.status.as_deref() {
        status.announce();
    }
}

/// The label Cargo would print for a target: `name vX.Y.Z (path)` for a package, the path for a file.
fn target_label(target: &Path) -> String {
    if target.is_dir() && target.join("carrot.toml").is_file() {
        let manifest = target.join("carrot.toml");
        if let Ok(parsed) = crate::package::parse_manifest(&manifest) {
            let version = parsed.version.as_deref().map_or_else(String::new, |v| format!(" v{v}"));
            return format!("{}{version} ({})", parsed.name, crate::source_path_text(target));
        }
    }
    crate::source_path_text(target)
}

/// The profile settings Cargo reports in the `Finished` line.
fn profile_flags(profile: &Profile, debug: bool) -> String {
    let optimization = if profile.opt_level == carrot_codegen::OptLevel::None { "unoptimized" } else { "optimized" };
    if profile.debug || debug { format!("[{optimization} + debuginfo]") } else { format!("[{optimization}]") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_diag::DiagnosticFormat;

    #[test]
    fn status_is_disabled_for_quiet_verbose_and_machine_formats() {
        let mut diagnostics = crate::DiagnosticOptions { quiet: true, ..crate::DiagnosticOptions::default() };
        assert!(settings(&diagnostics, false).is_none());
        diagnostics.quiet = false;
        assert!(settings(&diagnostics, true).is_none());
        diagnostics.format = DiagnosticFormat::Json;
        assert!(settings(&diagnostics, false).is_none());
        diagnostics.format = DiagnosticFormat::Human;
        // The test process's stderr is captured, so progress is off unless forced.
        assert!(settings(&diagnostics, false).is_none());
        // SAFETY: this test only reads and writes its own process environment before checking one setting.
        unsafe { std::env::set_var("CARROT_PROGRESS", "always") };
        assert!(settings(&diagnostics, false).is_some());
        unsafe { std::env::remove_var("CARROT_PROGRESS") };
    }

    #[test]
    fn profile_flags_name_optimization_and_debug_info() {
        let mut profile = Profile::dev();
        assert_eq!(profile_flags(&profile, false), "[unoptimized]");
        assert_eq!(profile_flags(&profile, true), "[unoptimized + debuginfo]");
        profile.opt_level = carrot_codegen::OptLevel::O2;
        assert_eq!(profile_flags(&profile, false), "[optimized]");
    }

    #[test]
    fn a_configured_status_without_a_unit_ignores_finish_lines() {
        let status = Arc::new(Status { color: false, unit: Mutex::new(None) });
        assert!(!status.is_unit());
        status.announce();
        status.finish();
        assert!(!status.is_unit());
    }
}
