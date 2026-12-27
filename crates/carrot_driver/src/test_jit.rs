//! Unlinked native test images, private to one runner invocation. The parent records a digest
//! before executing any example. A fresh child verifies the exact bytes before passing them
//! to the native JIT and inherits the same test sandbox, arguments and stdout/stderr as AOT.
use crate::{CompileOptions, dev_backend::TestSidecar, package::Workspace};
use carrot_diag::SourceMap;
use carrot_tir::Program;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
pub(crate) const CHILD: &str = "__carrot_native_test_jit";
#[cfg(any(test, all(feature = "cranelift", target_os = "linux")))]
const MAGIC: &[u8; 8] = b"CTJTEST1";
const LIMIT: u64 = 256 << 20;
const RESTORE: &str = "CARROT_INTERNAL_TEST_JIT_LOADER";
fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: native test JIT: {message}");
    ExitCode::from(2)
}
fn bounded(path: &Path) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > LIMIT {
        return Err("test JIT image exceeds 256 MiB".into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Err("oversized test JIT image".into());
    }
    Ok(bytes)
}
#[cfg(all(feature = "cranelift", target_os = "linux"))]
fn stage(out: &Path, bc: Option<&Path>, recipe: &Path) -> Result<(), ExitCode> {
    use std::io::Write;
    let bc = bc.map(bounded).transpose().map_err(fail)?.unwrap_or_default();
    let recipe = bounded(recipe).map_err(fail)?;
    if (bc.len() + recipe.len() + 16) as u64 > LIMIT {
        return Err(fail("JIT image exceeds 256 MiB"));
    }
    let mut f = std::fs::File::create(out).map_err(fail)?;
    f.write_all(MAGIC)
        .and_then(|()| f.write_all(&(bc.len() as u64).to_le_bytes()))
        .and_then(|()| f.write_all(&bc))
        .and_then(|()| f.write_all(&recipe))
        .map_err(fail)
}

/// Bind the path carried by the test plan to these exact bytes. Never execute an input selected
/// by a later user edit, cache hit or mutable manifest; this namespace lives under TempDir.
pub(crate) fn seal(out: &Path) -> Result<PathBuf, ExitCode> {
    let bytes = bounded(out).map_err(fail)?;
    let dir = out.with_extension("test-jit");
    std::fs::create_dir(&dir).map_err(fail)?;
    // Keep argv[0]'s conventional package/test name. The content address belongs to the
    // parent directory, not the program name observed by Carrot code.
    let receipt = dir.join(carrot_sha256::hex(&bytes));
    std::fs::create_dir(&receipt).map_err(fail)?;
    let dest = receipt.join(out.file_name().ok_or_else(|| fail("missing JIT image name"))?);
    std::fs::rename(out, &dest).map_err(fail)?;
    Ok(dest)
}

pub(crate) fn prepare(
    program: &Program,
    sources: &SourceMap,
    loaded: &Workspace,
    options: &CompileOptions,
    libs: &[String],
    sidecar: Option<&TestSidecar>,
    out: &Path,
) -> Result<(), ExitCode> {
    #[cfg(all(feature = "cranelift", target_os = "linux"))]
    {
        if !libs.is_empty() || crate::dev_backend::needs_native_build(loaded) {
            return Err(fail("native build scripts and external native libraries require AOT"));
        }
        let sidecar = sidecar.ok_or_else(|| fail("no eligible Cranelift functions"))?;
        let root = crate::TempDir::new().map_err(fail)?;
        let bc = root.path.join("harness.bc");
        let opts = carrot_codegen::Options {
            bitcode: true,
            units: Some(1),
            overflow_checks: options.profile.overflow_checks,
            debug_assertions: options.profile.debug_assertions,
            test_sidecar: sidecar.names.clone(),
            jit_test_dispatch: true,
            ..Default::default()
        };
        // Full checked LLVM module (never a linked executable); the child JIT owns materialization.
        carrot_codegen::emit_object(program, sources, &loaded.stem, &bc, &opts).map_err(fail)?;
        stage(out, Some(&bc), &sidecar.object)
    }
    #[cfg(not(all(feature = "cranelift", target_os = "linux")))]
    {
        let _ = (program, sources, loaded, options, libs, sidecar, out);
        Err(fail("requires a Cranelift-enabled native Linux compiler"))
    }
}

pub(crate) fn doc(
    program: &Program,
    sources: &SourceMap,
    loaded: &Workspace,
    options: &CompileOptions,
    libs: &[String],
    out: &Path,
) -> Result<PathBuf, ExitCode> {
    #[cfg(all(feature = "cranelift", target_os = "linux"))]
    {
        if !crate::dev_backend::doc_profile(options)
            || !libs.is_empty()
            || crate::dev_backend::needs_native_build(loaded)
        {
            return Err(fail("doc example requires an unsupported profile or an external native library"));
        }
        let root = crate::TempDir::new().map_err(fail)?;
        let input = root.path.join("checked-doc.tir");
        let settings = carrot_codegen::cranelift::CraneliftOptions {
            debug_assertions: options.profile.debug_assertions,
            overflow_checks: options.profile.overflow_checks,
        };
        let recipe = carrot_codegen::cranelift::jit_doc_recipe(program, sources, &settings).map_err(fail)?;
        std::fs::write(&input, recipe).map_err(fail)?;
        stage(out, None, &input)?;
        seal(out)
    }
    #[cfg(not(all(feature = "cranelift", target_os = "linux")))]
    {
        let _ = (program, sources, loaded, options, libs, out);
        Err(fail("test JIT not available on this build"))
    }
}

/// JIT the checked application in this *already isolated* run child. Unlike the scalar-only
/// main ABI the mixed runtime initializes argv, environment, stack guard and thread-local state
/// from the true native process entry. At least one real Cranelift body is required.
#[cfg(all(feature = "cranelift", target_os = "linux"))]
pub(crate) fn mixed_program(
    program: &Program,
    sources: &SourceMap,
    loaded: &Workspace,
    options: &CompileOptions,
    files: std::ops::Range<usize>,
    args: &crate::Args,
    original_refusal: &str,
) -> Result<i32, String> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let clif = carrot_codegen::cranelift::CraneliftOptions {
        debug_assertions: options.profile.debug_assertions,
        overflow_checks: options.profile.overflow_checks,
    };
    let (names, recipe) = carrot_codegen::cranelift::jit_test_recipe(program, sources, files, &clif)?;
    if names.is_empty() {
        return Err(original_refusal.into());
    }
    let work = crate::TempDir::new().map_err(|e| e.to_string())?;
    let bc = work.path.join("checked-app.bc");
    let opts = carrot_codegen::Options {
        bitcode: true,
        units: Some(1),
        overflow_checks: clif.overflow_checks,
        debug_assertions: clif.debug_assertions,
        test_sidecar: std::sync::Arc::new(names),
        ..Default::default()
    };
    carrot_codegen::emit_object(program, sources, &loaded.stem, &bc, &opts)?;
    let checked = bounded(&bc)?;
    let argv = std::iter::once(args.target.as_os_str().as_bytes())
        .chain(args.program_args.iter().map(|a| a.as_bytes()))
        .map(|s| CString::new(s).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    if options.verbose {
        eprintln!("Cranelift mixed JIT: native program arguments and canonical runtime");
    }
    // SAFETY: inputs came from this frontend and the driver is the private JIT worker.
    unsafe { carrot_codegen::clif_test_jit::run(Some(&checked), &recipe, &argv, || Ok(())) }
}

pub(crate) fn command(path: &Path, ready: &Path) -> Result<Command, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.arg(CHILD).arg(path).arg(ready);
    Ok(cmd)
}

/// Development installations may locate the compiler's own libLLVM via LD_LIBRARY_PATH. Keep
/// this bootstrap-only value out of the test environment unless its explicit pass_env requested it.
pub(crate) fn bootstrap_loader(cmd: &mut Command) {
    if cfg!(target_os = "linux")
        && cmd.get_envs().all(|(k, _)| k != "LD_LIBRARY_PATH")
        && let Some(v) = std::env::var_os("LD_LIBRARY_PATH")
    {
        cmd.env("LD_LIBRARY_PATH", v).env(RESTORE, "1");
    }
}
#[cfg(any(test, all(feature = "cranelift", target_os = "linux")))]
type Parts<'a> = (Option<&'a [u8]>, &'a [u8]);
#[cfg(any(test, all(feature = "cranelift", target_os = "linux")))]
fn parts(bytes: &[u8]) -> Result<Parts<'_>, String> {
    let Some(header) = bytes.get(..16) else {
        return Err("truncated test image".into());
    };
    if &header[..8] != MAGIC {
        return Err("invalid test image".into());
    }
    let n = usize::try_from(u64::from_le_bytes(header[8..].try_into().unwrap())).map_err(|_| "invalid harness size")?;
    let (bc, recipe) = bytes[16..].split_at_checked(n).ok_or("truncated test harness")?;
    if recipe.is_empty() {
        return Err("missing native test functions".into());
    }
    Ok(((!bc.is_empty()).then_some(bc), recipe))
}

pub(crate) fn child() -> ExitCode {
    #[cfg(all(feature = "cranelift", target_os = "linux"))]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        // SAFETY: this is called directly from main before any Rust/compiler worker threads.
        if std::env::var_os(RESTORE).as_deref() == Some(std::ffi::OsStr::new("1")) {
            unsafe {
                std::env::remove_var(RESTORE);
                std::env::remove_var("LD_LIBRARY_PATH");
            }
        }
        let run = || -> Result<i32, String> {
            // The input is checked TIR, not a user-facing bytecode format. Refuse direct CLI
            // invocation: only another instance of this very compiler can hand a plan to a child.
            use std::os::unix::fs::MetadataExt;
            let me = std::fs::metadata("/proc/self/exe").map_err(|e| e.to_string())?;
            let parent =
                std::fs::metadata(format!("/proc/{}/exe", unsafe { libc::getppid() })).map_err(|e| e.to_string())?;
            if (me.dev(), me.ino()) != (parent.dev(), parent.ino()) {
                return Err("test JIT requires a live parent compiler".into());
            }
            let mut args = std::env::args_os().skip(2);
            let image = PathBuf::from(args.next().ok_or("missing test image")?);
            let ready = PathBuf::from(args.next().ok_or("missing test startup receipt")?);
            let bytes = bounded(&image)?;
            if image.parent().and_then(Path::file_name).and_then(|s| s.to_str())
                != Some(carrot_sha256::hex(&bytes).as_str())
            {
                return Err("test image changed after compilation".into());
            }
            let (bc, recipe) = parts(&bytes)?;
            let argv = std::iter::once(image.into_os_string())
                .chain(args)
                .map(|s| CString::new(s.as_bytes()).map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, _>>()?;
            // SAFETY: only the verified image from this plan; we are the disposable test worker.
            unsafe {
                carrot_codegen::clif_test_jit::run(bc, recipe, &argv, || {
                    std::fs::File::create_new(&ready).map(|_| ()).map_err(|e| e.to_string())
                })
            }
        };
        match run() {
            Ok(code) => ExitCode::from(code as u8),
            Err(e) => fail(e),
        }
    }
    #[cfg(not(all(feature = "cranelift", target_os = "linux")))]
    {
        fail("test JIT not available on this build")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_image_framing_distinguishes_checked_recipe_from_optional_harness() {
        let image = |n: u64, tail: &[u8]| [MAGIC.as_slice(), &n.to_le_bytes(), tail].concat();
        assert_eq!(parts(&image(1, b"hr")).unwrap(), (Some(b"h".as_slice()), b"r".as_slice()));
        assert_eq!(parts(&image(0, b"r")).unwrap(), (None, b"r".as_slice()));
        assert!(parts(b"").is_err());
        assert!(parts(&image(1, b"h")).is_err());
        assert!(parts(&image(u64::MAX, b"r")).is_err());
        assert!(parts(b"badmagic\0\0\0\0\0\0\0\0x").is_err());
    }
}
