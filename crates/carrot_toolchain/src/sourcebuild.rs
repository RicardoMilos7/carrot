//! The `main` toolchain (`spec/toolchain.md` TC16): the latest commit of the main branch, built from source with the
//! compiler's own release pipeline, then installed through the same verified archive path as a release.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::dist::{self, Location, Source};
use crate::home::io_error;
use crate::install::Context;
use crate::version::{EXE, ToolchainName, Version};

/// What `update main` did.
pub enum MainUpdate {
    UpToDate(Version),
    Updated { from: Version, to: Version },
}

/// Installs the latest `main` revision with `components`, replacing an installed `main`.
pub fn install_main(ctx: &Context, components: &[String]) -> Result<Version, String> {
    let revision = ctx.source.main_revision()?;
    install_revision(ctx, &revision, components)
}

/// Updates an installed `main` when the branch moved; the record's components are kept.
pub fn update_main(ctx: &Context, record: &crate::home::Record) -> Result<MainUpdate, String> {
    let revision = ctx.source.main_revision()?;
    if record.commit.as_deref() == Some(revision.as_str()) {
        clear_build_dirs(ctx, &ctx.home.sources().join("main"));
        return Ok(MainUpdate::UpToDate(record.version.clone()));
    }
    let version = install_revision(ctx, &revision, &record.components)?;
    Ok(MainUpdate::Updated { from: record.version.clone(), to: version })
}

/// The version a main build reports: the workspace version with a `dev.<short commit>` prerelease.
pub fn main_version(workspace: &Version, revision: &str) -> Result<Version, String> {
    let text = format!("{workspace}-dev.{}", short_revision(revision));
    Version::parse(&text).ok_or_else(|| format!("`{text}` is not a main version"))
}

fn short_revision(revision: &str) -> &str {
    if revision.len() > 12 { &revision[..12] } else { revision }
}

fn install_revision(ctx: &Context, revision: &str, components: &[String]) -> Result<Version, String> {
    let main_state = ctx.home.sources().join("main");
    fs::create_dir_all(&main_state).map_err(|e| io_error("create", &main_state, e))?;
    let src_dir = main_state.join("src");
    let target_dir = main_state.join("target");
    let archives = main_state.join("archives");
    let pid = std::process::id();
    let archive = archives.join(format!("{revision}.tar.gz"));
    let extract = main_state.join(format!(".extract-{pid}"));
    let new_src = main_state.join(format!(".src-{pid}"));
    let out_root = main_state.join(format!(".dist-{pid}"));
    let final_dist = main_state.join("dist");

    let result = (|| -> Result<Version, String> {
        let short = short_revision(revision);
        eprintln!("info: fetching main {short}");
        let location = ctx.source.main_source(revision);
        dist::fetch_to(&location, &archive)?;
        let _ = fs::remove_dir_all(&extract);
        dist::extract(&archive, &extract)?;
        let root = find_source_root(&extract)?;
        let _ = fs::remove_dir_all(&new_src);
        fs::rename(&root, &new_src).map_err(|e| io_error("unpack", &new_src, e))?;
        if extract.exists() {
            let _ = fs::remove_dir_all(&extract);
        }
        let workspace = read_workspace_version(&new_src.join("Cargo.toml"))?;
        let version = main_version(&workspace, revision)?;
        if src_dir.exists() {
            fs::remove_dir_all(&src_dir).map_err(|e| io_error("replace", &src_dir, e))?;
        }
        fs::rename(&new_src, &src_dir).map_err(|e| io_error("install", &src_dir, e))?;
        let _ = fs::remove_dir_all(&out_root);
        fs::create_dir_all(&out_root).map_err(|e| io_error("create", &out_root, e))?;
        eprintln!("info: building main {version}");
        build_source(ctx, &src_dir, &target_dir, &out_root, &version, revision)?;
        let release_dir = out_root.join(format!("v{version}"));
        let sums_target = release_dir.join(format!("SHA256SUMS.{}", ctx.target));
        if !sums_target.is_file() {
            return Err(format!("the build of main {version} did not write {}", sums_target.display()));
        }
        fs::copy(&sums_target, release_dir.join("SHA256SUMS"))
            .map_err(|e| io_error("write", &release_dir.join("SHA256SUMS"), e))?;
        let local = Source::Root(Location::Dir(out_root.clone()));
        ctx.install_from(&local, &ToolchainName::Main, &version, components, Some(revision))?;
        if final_dist.exists() {
            fs::remove_dir_all(&final_dist).map_err(|e| io_error("replace", &final_dist, e))?;
        }
        fs::rename(&out_root, &final_dist).map_err(|e| io_error("install", &final_dist, e))?;
        Ok(version)
    })();

    clear_build_dirs(ctx, &main_state);
    result
}

/// Removes the build state of a `main` install or update: the unpacked source, the Cargo target directory, the
/// compiler home used to build the test driver, downloaded archives, and staging directories. The local release root
/// `dist/` is kept for the installed toolchain's components (and, after a failed update, the old one is left as it
/// was). When no release root remains, the empty `sources/` tree is removed too.
fn clear_build_dirs(ctx: &Context, main_state: &Path) {
    for name in ["src", "target", "home", "archives"] {
        let _ = fs::remove_dir_all(main_state.join(name));
    }
    if let Ok(entries) = fs::read_dir(main_state) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".extract-") || name.starts_with(".src-") || name.starts_with(".dist-") {
                let path = entry.path();
                if path.is_dir() {
                    let _ = fs::remove_dir_all(path);
                } else {
                    let _ = fs::remove_file(path);
                }
            }
        }
    }
    if !main_state.join("dist").exists() {
        let _ = fs::remove_dir(main_state);
        let _ = fs::remove_dir(ctx.home.sources());
    }
}

/// The directory of the extracted source tree that holds `Cargo.toml`.
fn find_source_root(extracted: &Path) -> Result<PathBuf, String> {
    if extracted.join("Cargo.toml").is_file() {
        return Ok(extracted.to_path_buf());
    }
    let mut candidates = Vec::new();
    let entries = fs::read_dir(extracted).map_err(|e| io_error("read", extracted, e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error("read", extracted, e))?;
        let path = entry.path();
        if path.is_dir() && path.join("Cargo.toml").is_file() {
            candidates.push(path);
        }
    }
    candidates.sort();
    match candidates.as_slice() {
        [only] => Ok(only.clone()),
        [] => Err(format!("the main source archive has no Cargo.toml in {}", extracted.display())),
        _ => Err(format!("the main source archive has more than one Cargo.toml in {}", extracted.display())),
    }
}

/// The `version` in the `[workspace.package]` table of `manifest`.
pub fn read_workspace_version(manifest: &Path) -> Result<Version, String> {
    let text = fs::read_to_string(manifest).map_err(|e| io_error("read", manifest, e))?;
    let mut in_workspace_package = false;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            in_workspace_package = name.trim() == "workspace.package";
            continue;
        }
        if !in_workspace_package {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() != "version" {
            continue;
        }
        let value = value.trim();
        let Some(text) = value.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) else {
            return Err(format!("{}: [workspace.package] version is not a string", manifest.display()));
        };
        return Version::parse(text).ok_or_else(|| format!("{}: `{text}` is not a version", manifest.display()));
    }
    Err(format!("{} has no version in [workspace.package]", manifest.display()))
}

fn build_source(
    ctx: &Context,
    src: &Path,
    target_dir: &Path,
    out_root: &Path,
    version: &Version,
    revision: &str,
) -> Result<(), String> {
    if let Some(builder) = std::env::var("CARROT_MAIN_BUILDER").ok().filter(|value| !value.is_empty()) {
        let status = Command::new(&builder)
            .arg(src)
            .arg(out_root)
            .arg(version.to_string())
            .arg(ctx.target)
            .arg(revision)
            .stdin(Stdio::null())
            .status()
            .map_err(|e| format!("cannot run the main builder {builder}: {e}"))?;
        if !status.success() {
            return Err(format!("the main builder {} failed (exit {})", builder, status.code().unwrap_or(-1)));
        }
        return Ok(());
    }
    build_release_pipeline(src, target_dir, out_root, version, revision, ctx.target)
}

/// Builds and packages `main` with the same steps as `carrot_test_driver build_release`: the release compiler,
/// manager and language server, the test driver, then the compiler's standard library and official package bundle
/// (`spec/ctlib.md`, CL17), smoke tests, archives and checksums.
fn build_release_pipeline(
    src: &Path,
    target_dir: &Path,
    out_root: &Path,
    version: &Version,
    revision: &str,
    target: &str,
) -> Result<(), String> {
    let commit = short_revision(revision);
    let epoch = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "315532800".to_string());
    let static_llvm = match std::env::var("CARROT_STATIC_LLVM") {
        Ok(value) => !value.is_empty() && value != "0",
        Err(_) => !cfg!(windows),
    };
    let mut flags = format!(
        "--remap-path-prefix={}=/carrot --remap-path-prefix={}=/carrot/target",
        src.display(),
        target_dir.display()
    );
    if cfg!(windows) && static_llvm {
        flags.push_str(" -C target-feature=+crt-static");
    }
    let existing_flags = std::env::var("RUSTFLAGS").unwrap_or_default();
    if !existing_flags.is_empty() {
        flags = format!("{existing_flags} {flags}");
    }

    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(src)
        .args(["build", "--release", "--locked", "-p", "carrot_driver", "-p", "carrot_toolchain", "-p", "carrot_lsp"])
        .env("CARGO_INCREMENTAL", "0")
        .env("RUSTFLAGS", &flags)
        .env("CARGO_TARGET_DIR", target_dir)
        .env("CARROT_VERSION", version.to_string())
        .env("CARROT_CHANNEL", "dev")
        .env("CARROT_COMMIT", commit)
        .env("SOURCE_DATE_EPOCH", &epoch);
    if target == "x86_64-unknown-linux-gnu" {
        cargo.args(["--features", "carrot_driver/cranelift"]);
    }
    if static_llvm {
        cargo.env("CARROT_STATIC_LLVM", "1");
    }
    run_tool(&mut cargo, "cargo build")?;

    let compiler = target_dir.join("release").join(format!("carrot{EXE}"));
    if !compiler.is_file() {
        return Err(format!("cargo did not produce {}", compiler.display()));
    }
    let driver = target_dir.join(format!("carrot_test_driver{EXE}"));
    let build_home = target_dir.parent().unwrap_or(target_dir).join("home");
    let mut build_driver = Command::new(&compiler);
    build_driver
        .current_dir(src)
        .arg("build")
        .arg("tests/driver")
        .arg("-o")
        .arg(&driver)
        .env("CARROT_HOME", &build_home)
        .env("CARROT_PACKAGES", src.join("packages"));
    run_tool(&mut build_driver, "building the test driver")?;
    if !driver.is_file() {
        return Err(format!("the compiler did not produce the test driver {}", driver.display()));
    }

    let release_dir = out_root.join(format!("v{version}"));
    let mut release = Command::new(&driver);
    release
        .current_dir(src)
        .args(["build_release", "--version", &version.to_string(), "--channel", "dev", "--out"])
        .arg(&release_dir)
        .env("CARROT_HOME", &build_home)
        .env("CARROT_TESTS_DIR", src.join("tests"))
        .env("CARGO_TARGET_DIR", target_dir)
        .env("CARROT_VERSION", version.to_string())
        .env("CARROT_CHANNEL", "dev")
        .env("CARROT_COMMIT", commit)
        .env("SOURCE_DATE_EPOCH", &epoch);
    run_tool(&mut release, "build_release")
}

fn run_tool(command: &mut Command, what: &str) -> Result<(), String> {
    let status = command.status().map_err(|e| format!("cannot run {what}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{what} failed (exit {})", status.code().unwrap_or(-1))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_workspace_package_version() {
        let dir = std::env::temp_dir().join(format!("carrot-main-manifest-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("Cargo.toml");
        fs::write(
            &path,
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n\n[workspace.package]\nversion = \"0.13.1\" \
             # the manifest\nedition = \"2024\"\n\n[workspace.dependencies]\nversion = \"9.9.9\"\n",
        )
        .unwrap();
        assert_eq!(read_workspace_version(&path).unwrap().to_string(), "0.13.1");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn makes_a_dev_version_from_the_commit() {
        let workspace = Version::parse("0.13.1").unwrap();
        let revision = "9a1bbdf130000000000000000000000000000000";
        assert_eq!(main_version(&workspace, revision).unwrap().to_string(), "0.13.1-dev.9a1bbdf13000");
        assert!(Version::parse("0.13.1-dev.9a1bbdf13000").is_some());
    }
}
