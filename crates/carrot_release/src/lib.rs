//! Release packager for the Carrot compiler (issues #452-#456): builds, smoke-tests, packages, and checksums
//! one release archive. This is the product command `carrot release`; `carrot toolchain`'s `main` channel and
//! the release workflow both run it, so packaging does not depend on the Carrot test driver.

mod archive;

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use archive::{TarEntry, write_tar_gz};
use carrot_sha256::Sha256;

pub const USAGE: &str = "Builds, smoke-tests, packages, and checksums one Carrot compiler release archive.\n\nUsage: carrot release [options]\n  --target <triple>       target triple for the archive name (default: the host triple)\n  --version <x.y.z>       version (default: the workspace version in Cargo.toml)\n  --channel <channel>     dev, nightly, or stable (default: CARROT_CHANNEL, else dev)\n  --out <dir>             output directory (default: dist/)\n  --prebuilt              package the compiler already built in the target directory instead of rebuilding it\n  --binary <path>         package this binary instead of building; its --version must match\n  --llvm-dll <path>       Windows: bundle this LLVM-C.dll beside carrot.exe (default for a build: LLVM-C.dll in\n                          LLVM_SYS_231_PREFIX/bin, else on PATH; --binary bundles one only when this is given)\n  --wgpu-lib <path>       bundle this wgpu-native library as lib/<name> (--binary bundles one only when this is\n                          given; a full build fetches the pinned v29.0.1.1 library unless --skip-wgpu)\n  --skip-wgpu             do not bundle the pinned wgpu-native library in a full build\n  --draco-lib <path>      bundle this native Draco provider (--binary bundles one only when given;\n                          full builds compile the locked provider with the compiler)\n  --manager <path>        with --binary: bundle this toolchain manager as carrot-toolchain (a build bundles its own)\n  --lsp <path>            with --binary: package this carrot-lsp as the lsp component (a build packages its own)\n  --components            with --binary: also package the std-src, docs, and debuggers components (a build always does)\n  --skip-smoke            do not run build/run/test with the binary\n  --verify-reproducible   build twice from two copies and require identical archives\n  --print-version         print the workspace version and exit\n  -h, --help              show this help";

fn env_var(name: &str) -> String {
    env::var(name).unwrap_or_default()
}

fn is_supported_target(target: &str) -> bool {
    matches!(
        target,
        "x86_64-unknown-linux-gnu"
            | "aarch64-unknown-linux-gnu"
            | "aarch64-apple-darwin"
            | "x86_64-pc-windows-msvc"
            | "aarch64-pc-windows-msvc"
    )
}

fn exe_suffix(target: &str) -> &'static str {
    if target.ends_with("-pc-windows-msvc") { ".exe" } else { "" }
}

fn wgpu_lib_name(target: &str) -> &'static str {
    if target.ends_with("-pc-windows-msvc") {
        "wgpu_native.dll"
    } else if target.ends_with("-apple-darwin") {
        "libwgpu_native.dylib"
    } else {
        "libwgpu_native.so"
    }
}

fn draco_lib_name(target: &str) -> &'static str {
    if target.ends_with("-pc-windows-msvc") {
        "carrot_draco.dll"
    } else if target.ends_with("-apple-darwin") {
        "libcarrot_draco.dylib"
    } else {
        "libcarrot_draco.so"
    }
}

fn uses_static_llvm(target: &str) -> bool {
    match env::var("CARROT_STATIC_LLVM") {
        Ok(value) => !value.is_empty() && value != "0",
        Err(_) => !target.ends_with("-pc-windows-msvc"),
    }
}

fn includes_cranelift(target: &str) -> bool {
    target == "x86_64-unknown-linux-gnu"
}

fn strip_cr(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "")
}

fn rstrip_nl(text: &str) -> String {
    text.trim_end_matches(['\n', '\r']).to_string()
}

fn is_file(path: &str) -> bool {
    Path::new(path).is_file()
}

fn dir_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn base_name(path: &str) -> String {
    Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

fn repo_root() -> PathBuf {
    if let Some(tests) = env::var_os("CARROT_TESTS_DIR").filter(|v| !v.is_empty())
        && let Some(parent) = Path::new(&tests).parent()
    {
        return parent.to_path_buf();
    }
    let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut starts = vec![cwd.clone()];
    if let Ok(exe) = env::current_exe()
        && let Some(parent) = exe.parent()
    {
        starts.push(parent.to_path_buf());
    }
    for start in starts {
        let mut dir = start;
        loop {
            if dir.join("tests/driver/src/main.ct").is_file() {
                return dir;
            }
            match dir.parent() {
                Some(parent) if parent != dir => dir = parent.to_path_buf(),
                _ => break,
            }
        }
    }
    cwd
}

fn manifest_version(root: &Path) -> String {
    let text = match fs::read_to_string(root.join("Cargo.toml")) {
        Ok(text) => text,
        Err(_) => return String::new(),
    };
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.starts_with("version = \"") && line.ends_with('"') && line.len() >= 12 {
            return line[11..line.len() - 1].to_string();
        }
    }
    String::new()
}

fn host_target() -> String {
    match Command::new("rustc").arg("-vV").output() {
        Ok(out) => {
            let text = strip_cr(&String::from_utf8_lossy(&out.stdout));
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("host: ") {
                    return rest.trim().to_string();
                }
            }
            String::new()
        }
        Err(_) => String::new(),
    }
}

fn is_valid_version(version: &str) -> bool {
    let bytes = version.as_bytes();
    let n = bytes.len();
    let mut i = 0;
    let mut dots = 0;
    while dots < 3 {
        let start = i;
        while i < n && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
        if dots < 2 {
            if i >= n || bytes[i] != b'.' {
                return false;
            }
            i += 1;
        }
        dots += 1;
    }
    if i == n {
        return true;
    }
    if bytes[i] != b'-' && bytes[i] != b'+' {
        return false;
    }
    i += 1;
    if i >= n {
        return false;
    }
    while i < n {
        let b = bytes[i];
        let ok = b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
        if !ok {
            return false;
        }
        i += 1;
    }
    true
}

fn sha256_file(path: &str) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = std::io::Read::read(&mut file, &mut buffer).map_err(|e| format!("cannot read {path}: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finish_hex())
}

fn which(tool: &str) -> String {
    let Some(path) = env::var_os("PATH") else { return String::new() };
    for entry in env::split_paths(&path) {
        let candidate = entry.join(tool);
        if candidate.is_file() {
            return dir_string(&candidate);
        }
        if cfg!(windows) && !tool.to_lowercase().ends_with(".exe") {
            let with_exe = entry.join(format!("{tool}.exe"));
            if with_exe.is_file() {
                return dir_string(&with_exe);
            }
        }
    }
    String::new()
}

struct ProcOut {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_capture(
    program: &str,
    args: &[String],
    cwd: &str,
    envs: &[(String, String)],
    removals: &[String],
    merge: bool,
) -> ProcOut {
    let mut command = Command::new(program);
    command.args(args);
    if !cwd.is_empty() {
        command.current_dir(cwd);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    for key in removals {
        command.env_remove(key);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    match command.output() {
        Ok(out) => {
            let mut stdout = strip_cr(&String::from_utf8_lossy(&out.stdout));
            let mut stderr = strip_cr(&String::from_utf8_lossy(&out.stderr));
            if merge {
                stdout.push_str(&stderr);
                stderr.clear();
            }
            ProcOut { code: out.status.code(), stdout, stderr }
        }
        Err(e) => ProcOut { code: None, stdout: String::new(), stderr: format!("{e}") },
    }
}

fn binary_command(path: &str) -> (String, Vec<String>) {
    if path.ends_with(".py") {
        let mut python = which("python3");
        if python.is_empty() {
            python = which("python");
        }
        if python.is_empty() {
            python = "python3".to_string();
        }
        return (python, vec![path.to_string()]);
    }
    if cfg!(windows) && !path.to_lowercase().ends_with(".exe") {
        return ("sh".to_string(), vec![path.to_string()]);
    }
    (path.to_string(), Vec::new())
}

fn run_binary(path: &str, args: &[String], cwd: &str, merge: bool) -> ProcOut {
    let (program, mut full) = binary_command(path);
    full.extend(args.iter().cloned());
    run_capture(&program, &full, cwd, &[], &[], merge)
}

fn check_binary_version(binary: &str, version: &str, channel: &str, target: &str) -> Result<(), String> {
    let out = run_binary(binary, &["--version".to_string()], "", true);
    let output = rstrip_nl(&strip_cr(&out.stdout));
    if out.code != Some(0) {
        return Err(format!("{binary} --version failed: {output}"));
    }
    let lines: Vec<&str> = output.lines().collect();
    for expected in [format!("carrot {version}"), format!("channel: {channel}"), format!("target: {target}")] {
        if !lines.iter().any(|line| *line == expected) {
            return Err(format!("{binary} --version does not report {expected}: {output}"));
        }
    }
    Ok(())
}

fn check_no_llvm_library(binary: &str) -> Result<(), String> {
    let is_mac = env::consts::OS == "macos";
    let tool = if is_mac { "otool" } else { "ldd" };
    let mut args = Vec::new();
    if is_mac {
        args.push("-L".to_string());
    }
    args.push(binary.to_string());
    let out = run_capture(tool, &args, "", &[], &[], false);
    let listing = strip_cr(&format!("{}{}", out.stdout, out.stderr));
    if out.code != Some(0) {
        return Err(format!("{tool} {binary} failed: {listing}"));
    }
    for line in listing.lines() {
        if line.contains("libLLVM") || line.contains("LLVM-C") {
            return Err(format!("{binary} still depends on an LLVM shared library: {}", line.trim()));
        }
    }
    Ok(())
}

fn is_abs_path(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with('\\') {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[1] == b':'
}

fn resolve_path(base: &Path, path: &str) -> PathBuf {
    if is_abs_path(path) { PathBuf::from(path) } else { base.join(path) }
}

fn companions(binary: &str, target: &str) -> (String, String) {
    let path = Path::new(binary);
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    let suffix = exe_suffix(target);
    (
        dir_string(&parent.join(format!("carrot-toolchain{suffix}"))),
        dir_string(&parent.join(format!("carrot-lsp{suffix}"))),
    )
}

fn build_binary(
    source_root: &Path,
    target_dir_in: &str,
    version: &str,
    channel: &str,
    target: &str,
    commit: &str,
    epoch_text: &str,
) -> Result<String, String> {
    let target_dir = resolve_path(source_root, target_dir_in);
    let source_root_text = dir_string(source_root);
    let target_dir_text = dir_string(&target_dir);
    let mut flags =
        format!("--remap-path-prefix={source_root_text}=/carrot --remap-path-prefix={target_dir_text}=/carrot/target");
    if target.ends_with("-pc-windows-msvc") && uses_static_llvm(target) {
        flags.push_str(" -C target-feature=+crt-static");
    }
    let existing = env_var("RUSTFLAGS");
    if !existing.is_empty() {
        flags = format!("{existing} {flags}");
    }
    eprintln!("building {version} ({channel}) for {target} from {source_root_text}");
    let mut envs = vec![
        ("CARGO_INCREMENTAL".to_string(), "0".to_string()),
        ("RUSTFLAGS".to_string(), flags),
        ("CARGO_TARGET_DIR".to_string(), target_dir_text.clone()),
        ("CARROT_VERSION".to_string(), version.to_string()),
        ("CARROT_CHANNEL".to_string(), channel.to_string()),
        ("CARROT_COMMIT".to_string(), commit.to_string()),
        ("SOURCE_DATE_EPOCH".to_string(), epoch_text.to_string()),
    ];
    if uses_static_llvm(target) {
        envs.push(("CARROT_STATIC_LLVM".to_string(), "1".to_string()));
    }
    let mut cargo_args = vec![
        "build".to_string(),
        "--release".to_string(),
        "--locked".to_string(),
        "-p".to_string(),
        "carrot_driver".to_string(),
        "-p".to_string(),
        "carrot_toolchain".to_string(),
        "-p".to_string(),
        "carrot_lsp".to_string(),
        "-p".to_string(),
        "carrot_draco_provider".to_string(),
    ];
    if includes_cranelift(target) {
        cargo_args.push("--features".to_string());
        cargo_args.push("carrot_driver/cranelift".to_string());
    }
    let out = run_capture("cargo", &cargo_args, &source_root_text, &envs, &[], false);
    if !out.stdout.is_empty() {
        eprint!("{}", strip_cr(&out.stdout));
    }
    if !out.stderr.is_empty() {
        eprint!("{}", strip_cr(&out.stderr));
    }
    if out.code != Some(0) {
        return Err("cargo build failed".to_string());
    }
    let binary = dir_string(&target_dir.join("release").join(format!("carrot{}", exe_suffix(target))));
    if !is_file(&binary) {
        return Err(format!("cargo did not produce {binary}"));
    }
    if uses_static_llvm(target) && !target.ends_with("-pc-windows-msvc") {
        check_no_llvm_library(&binary)?;
    }
    let (manager, lsp) = companions(&binary, target);
    if !is_file(&manager) {
        return Err(format!("cargo did not produce {manager}"));
    }
    if !is_file(&lsp) {
        return Err(format!("cargo did not produce {lsp}"));
    }
    Ok(binary)
}

fn prebuilt_binary(source_root: &Path, target_dir_in: &str, target: &str) -> Result<String, String> {
    let target_dir = resolve_path(source_root, target_dir_in);
    let binary = dir_string(&target_dir.join("release").join(format!("carrot{}", exe_suffix(target))));
    if !is_file(&binary) {
        return Err(format!("the prebuilt compiler is missing: {binary}"));
    }
    if uses_static_llvm(target) && !target.ends_with("-pc-windows-msvc") {
        check_no_llvm_library(&binary)?;
    }
    let (manager, lsp) = companions(&binary, target);
    if !is_file(&manager) {
        return Err(format!("the prebuilt manager is missing: {manager}"));
    }
    if !is_file(&lsp) {
        return Err(format!("the prebuilt language server is missing: {lsp}"));
    }
    Ok(binary)
}

fn smoke_test_manager(manager: &str) -> Result<(), String> {
    eprintln!("smoke-testing the toolchain manager");
    let out = run_binary(manager, &["toolchain".to_string(), "--help".to_string()], "", true);
    let text = strip_cr(&out.stdout);
    if out.code != Some(0) || !text.contains("carrot [+<toolchain>] toolchain") {
        return Err(format!("carrot-toolchain toolchain --help failed: {text}"));
    }
    Ok(())
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn smoke_test(binary: &str, work: &Path, target: &str) -> Result<(), String> {
    let work_text = dir_string(work);
    write_text(&work.join("smoke_main.ct"), "fn main() {\n    println(\"release smoke\")\n}\n")?;
    write_text(&work.join("smoke_test.ct"), "test \"release smoke\" {\n    assert_eq(1 + 1, 2)?\n}\n")?;
    eprintln!("smoke-testing build, run, and test");
    let built = run_binary(
        binary,
        &["build".to_string(), "smoke_main.ct".to_string(), "-o".to_string(), "smoke_program".to_string()],
        &work_text,
        false,
    );
    if built.code != Some(0) {
        return Err("carrot build failed in the smoke test".to_string());
    }
    let mut program = work.join("smoke_program");
    if !program.is_file() {
        program = work.join("smoke_program.exe");
    }
    if !program.is_file() {
        return Err("carrot build did not produce a program".to_string());
    }
    let ran = run_capture(&dir_string(&program), &[], &work_text, &[], &[], false);
    if rstrip_nl(&strip_cr(&ran.stdout)) != "release smoke" {
        return Err("the smoke program printed the wrong output".to_string());
    }
    let executed = run_binary(binary, &["run".to_string(), "smoke_main.ct".to_string()], &work_text, false);
    if rstrip_nl(&strip_cr(&executed.stdout)) != "release smoke" {
        return Err("carrot run printed the wrong output".to_string());
    }
    if includes_cranelift(target) {
        for option in ["--backend=cranelift", "--jit"] {
            let out = run_binary(
                binary,
                &["run".to_string(), "--offline".to_string(), option.to_string(), "smoke_main.ct".to_string()],
                &work_text,
                false,
            );
            let printed = rstrip_nl(&strip_cr(&out.stdout));
            if out.code != Some(0) || printed != "release smoke" {
                return Err(format!("carrot run {option} failed in the smoke test: {}", out.stderr));
            }
        }
    }
    let tested = run_binary(binary, &["test".to_string(), "smoke_test.ct".to_string()], &work_text, true);
    let log = strip_cr(&tested.stdout);
    if tested.code != Some(0) {
        return Err(format!("carrot test failed: {log}"));
    }
    if !log.contains("test result: 1 passed, 0 failed") {
        return Err(format!("carrot test printed an unexpected summary: {log}"));
    }
    Ok(())
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Result<TempDir, String> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = env::temp_dir();
        for _ in 0..100 {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("carrot-release-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(TempDir { path }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("cannot create a temporary directory: {e}")),
            }
        }
        Err("cannot create a temporary directory".to_string())
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn stage_library_compiler(binary: &str, stage: &Path, llvm_dll: &str, target: &str) -> Result<String, String> {
    fs::create_dir_all(stage).map_err(|e| format!("cannot create {}: {e}", stage.display()))?;
    let compiler = stage.join(format!("carrot{}", exe_suffix(target)));
    fs::copy(binary, &compiler).map_err(|e| format!("cannot stage the compiler: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("cannot make the staged compiler executable: {e}"))?;
    }
    if !llvm_dll.is_empty() {
        fs::copy(llvm_dll, stage.join("LLVM-C.dll"))
            .map_err(|e| format!("cannot stage LLVM-C.dll beside the compiler: {e}"))?;
    }
    Ok(dir_string(&compiler))
}

fn bundle_env(stage: &Path, packages: &str) -> Vec<(String, String)> {
    vec![
        ("CARROT_STD_CACHE_DIR".to_string(), dir_string(&stage.join("lib/carrot"))),
        ("CARROT_HOME".to_string(), dir_string(&stage.join("home"))),
        ("ZERO_AR_DATE".to_string(), "1".to_string()),
        ("CARROT_MAKE_BUNDLE".to_string(), "1".to_string()),
        ("CARROT_PACKAGES".to_string(), packages.to_string()),
    ]
}

fn is_official_bundle_package(packages: &str, name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let first = bytes[0];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    if !bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        return false;
    }
    Path::new(packages).join(name).join("carrot.toml").is_file()
        && Path::new(packages).join(name).join("src").join(format!("{name}.ct")).is_file()
}

fn compile_libraries(
    compiler: &str,
    line: &str,
    work: &Path,
    envs: &[(String, String)],
    timeout: u64,
) -> Result<(), String> {
    let mut command = Command::new(compiler);
    for word in line.split(' ') {
        command.arg(word);
    }
    command.current_dir(work);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.stdin(Stdio::null()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    let mut child = command.spawn().map_err(|e| format!("cannot run carrot {line}: {e}"))?;
    let limit = Duration::from_secs(if timeout < 1 { 600 } else { timeout });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(format!("carrot {line} failed"));
                }
                return Ok(());
            }
            Ok(None) => {
                if started.elapsed() >= limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "carrot {line} timed out after {} seconds",
                        if timeout < 1 { 600 } else { timeout }
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("carrot {line} failed: {e}")),
        }
    }
}

fn bundle_program(uses: &str) -> String {
    format!("{uses}\nfn main() {{\n    println(\"bundle\")\n}}\n")
}

fn std_libraries(binary: &str, stage: &Path, llvm_dll: &str, target: &str, packages: &str) -> Result<String, String> {
    let library_dir = stage.join("lib/carrot");
    let work = stage.join("work");
    fs::create_dir_all(&library_dir)
        .and_then(|_| fs::create_dir_all(&work))
        .map_err(|_| "cannot create the standard library staging directories".to_string())?;
    let compiler = stage_library_compiler(binary, stage, llvm_dll, target)?;
    let size = fs::metadata(binary).map_err(|e| format!("cannot read {binary}: {e}"))?.len();
    let digest = sha256_file(binary)?;
    write_text(&library_dir.join("compiler"), &format!("{size} {digest}\n"))?;
    write_text(&work.join("main.ct"), "fn main() {\n    println(\"std\")\n}\n")?;
    let envs = vec![
        ("CARROT_STD_CACHE_DIR".to_string(), dir_string(&library_dir)),
        ("CARROT_HOME".to_string(), dir_string(&stage.join("home"))),
        ("ZERO_AR_DATE".to_string(), "1".to_string()),
    ];
    eprintln!("compiling the standard library");
    compile_libraries(&compiler, "build --backend=llvm --release main.ct -o main", &work, &envs, 300)?;
    eprintln!("compiled the standard library");

    let mut names: Vec<String> = match fs::read_dir(packages) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    let mut uses = String::new();
    for name in &names {
        if is_official_bundle_package(packages, name) {
            uses.push_str(&format!("use {name}\n"));
        }
    }
    if uses.is_empty() {
        return Err(format!("no official packages in {packages}"));
    }
    write_text(&work.join("bundle.ct"), &bundle_program(&uses))?;
    let bundle_envs = bundle_env(stage, packages);
    eprintln!("compiling the official packages");
    compile_libraries(&compiler, "build --backend=llvm --release bundle.ct -o bundle", &work, &bundle_envs, 3600)?;
    eprintln!("compiled the official packages");
    Ok(dir_string(&library_dir))
}

fn fetch_wgpu_lib(repo: &Path, stage: &Path, target: &str) -> Result<String, String> {
    let out = stage.join("wgpu");
    let provider = dir_string(&repo.join("packages/gpu/tools/provider.py"));
    let python = {
        let mut python = which("python3");
        if python.is_empty() {
            python = which("python");
        }
        if python.is_empty() {
            python = "python3".to_string();
        }
        python
    };
    eprintln!("fetching wgpu-native for {target}");
    let out_text = dir_string(&out);
    let args = vec![provider, "--target".to_string(), target.to_string(), out_text];
    let result = run_capture(&python, &args, "", &[], &[], false);
    if result.code != Some(0) {
        return Err(format!("wgpu-native provider failed: {}{}", result.stdout, result.stderr));
    }
    let lib = dir_string(&out.join(wgpu_lib_name(target)));
    if !is_file(&lib) {
        return Err(format!("wgpu-native provider did not produce {lib}"));
    }
    Ok(lib)
}

fn walk_collect(
    base_dir: &Path,
    arc_prefix: &str,
    ignore_target_git: bool,
    dirs: &mut Vec<String>,
    files: &mut Vec<(String, String)>,
) {
    let entries = match fs::read_dir(base_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut names: Vec<String> =
        entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    for name in names {
        if ignore_target_git && (name == "target" || name == ".git" || name == "dist") {
            continue;
        }
        let full = base_dir.join(&name);
        let arc = format!("{arc_prefix}/{name}");
        if full.is_dir() {
            dirs.push(arc.clone());
            walk_collect(&full, &arc, ignore_target_git, dirs, files);
        } else if full.is_file() {
            files.push((arc, dir_string(&full)));
        }
    }
}

fn ensure_parent_dirs(arc_path: &str, seen_dirs: &mut BTreeSet<String>) {
    let parts: Vec<&str> = arc_path.split('/').collect();
    let mut current = String::new();
    for part in parts.iter().take(parts.len().saturating_sub(1)) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(part);
        seen_dirs.insert(current.clone());
    }
}

fn build_entries_from_pairs(root: &str, dir_list: &[String], file_pairs: &[(String, String, u32)]) -> Vec<TarEntry> {
    let mut dir_map = BTreeSet::new();
    dir_map.insert(root.to_string());
    for dir in dir_list {
        dir_map.insert(dir.clone());
    }
    for (arc, _, _) in file_pairs {
        ensure_parent_dirs(arc, &mut dir_map);
    }
    let mut keys = BTreeSet::new();
    for dir in &dir_map {
        keys.insert(dir.clone());
    }
    let mut file_map = BTreeMap::new();
    for (index, (arc, _, _)) in file_pairs.iter().enumerate() {
        keys.insert(arc.clone());
        file_map.insert(arc.clone(), index);
    }
    let mut entries = Vec::new();
    for key in keys {
        if let Some(&index) = file_map.get(&key) {
            let (arc, src, mode) = &file_pairs[index];
            entries.push(TarEntry { arcname: arc.clone(), source: Some(PathBuf::from(src)), mode: *mode });
        } else {
            entries.push(TarEntry { arcname: key, source: None, mode: 493 });
        }
    }
    entries
}

struct Archive {
    path: String,
    digest: String,
}

fn package_component(
    repo: &Path,
    component: &str,
    out: &str,
    version: &str,
    target: &str,
    lsp: &str,
    epoch: u64,
) -> Result<Archive, String> {
    let root = format!("carrot-{component}-{version}-{target}");
    let archive = dir_string(&Path::new(out).join(format!("{root}.tar.gz")));
    let mut dirs = Vec::new();
    let mut pairs =
        vec![(format!("{root}/share/licenses/{component}/LICENSE"), dir_string(&repo.join("LICENSE")), 420)];
    if component == "lsp" {
        let name = format!("{root}/carrot-lsp{}", exe_suffix(target));
        pairs.push((name, lsp.to_string(), 493));
    } else {
        let mut sources: Vec<(PathBuf, String)> = Vec::new();
        if component == "std-src" {
            sources.push((repo.join("std/src"), format!("{root}/lib/std/src")));
        } else if component == "docs" {
            sources.push((repo.join("docs"), format!("{root}/share/doc/docs")));
            sources.push((repo.join("spec"), format!("{root}/share/doc/spec")));
        } else if component == "debuggers" {
            sources.push((repo.join("debuggers"), format!("{root}/debuggers")));
        }
        for (source, arc_prefix) in sources {
            let mut raw_files = Vec::new();
            walk_collect(&source, &arc_prefix, false, &mut dirs, &mut raw_files);
            for (arc, full) in raw_files {
                pairs.push((arc, full, 420));
            }
        }
    }
    eprintln!("packaging component {component} ({} files)", pairs.len());
    let entries = build_entries_from_pairs(&root, &dirs, &pairs);
    let digest = write_tar_gz(&entries, Path::new(&archive), epoch)?;
    Ok(Archive { path: archive, digest })
}

struct PackageOptions<'a> {
    repo: &'a Path,
    binary: &'a str,
    out: &'a str,
    version: &'a str,
    target: &'a str,
    epoch: u64,
    llvm_dll: &'a str,
    manager: &'a str,
    lsp: &'a str,
    components: bool,
    std_libraries: bool,
    wgpu_lib: &'a str,
    draco_lib: &'a str,
    skip_wgpu: bool,
    full_build: bool,
}

fn package_binary(options: &PackageOptions<'_>) -> Result<Archive, String> {
    let PackageOptions {
        repo,
        binary,
        out,
        version,
        target,
        epoch,
        llvm_dll,
        manager,
        lsp,
        components,
        std_libraries: want_std_libraries,
        wgpu_lib,
        draco_lib,
        skip_wgpu,
        full_build,
    } = *options;
    let root = format!("carrot-{version}-{target}");
    let name = format!("{root}.tar.gz");
    let archive = dir_string(&Path::new(out).join(&name));
    let _ = fs::create_dir_all(out);

    let mut dirs = vec![format!("{root}/docs")];
    let mut pairs: Vec<(String, String, u32)> = Vec::new();
    pairs.push((format!("{root}/carrot{}", exe_suffix(target)), binary.to_string(), 493));
    if !manager.is_empty() {
        pairs.push((format!("{root}/carrot-toolchain{}", exe_suffix(target)), manager.to_string(), 493));
    }
    if !llvm_dll.is_empty() {
        pairs.push((format!("{root}/LLVM-C.dll"), llvm_dll.to_string(), 420));
    }
    pairs.push((format!("{root}/LICENSE"), dir_string(&repo.join("LICENSE")), 420));
    pairs.push((format!("{root}/README.md"), dir_string(&repo.join("README.md")), 420));
    pairs.push((format!("{root}/docs/error-codes.md"), dir_string(&repo.join("docs/error-codes.md")), 420));
    pairs.push((format!("{root}/docs/lints.md"), dir_string(&repo.join("docs/lints.md")), 420));

    let mut pkg_files = Vec::new();
    walk_collect(&repo.join("packages"), &format!("{root}/packages"), true, &mut dirs, &mut pkg_files);
    for (arc, full) in pkg_files {
        pairs.push((arc, full, 420));
    }

    let stage = TempDir::new()?;
    let mut wgpu_path = String::new();
    if !wgpu_lib.is_empty() {
        wgpu_path = wgpu_lib.to_string();
    } else if full_build && !skip_wgpu {
        wgpu_path = fetch_wgpu_lib(repo, stage.path(), target)?;
    }
    if !wgpu_path.is_empty() {
        dirs.push(format!("{root}/lib"));
        let wgpu_mode = if target.ends_with("-pc-windows-msvc") { 420 } else { 493 };
        pairs.push((format!("{root}/lib/{}", wgpu_lib_name(target)), wgpu_path, wgpu_mode));
    }
    // The full build compiles this provider alongside the compiler with the same locked
    // dependency graph and path remapping. A raw --binary archive opts in explicitly.
    let draco_path = if !draco_lib.is_empty() {
        draco_lib.to_string()
    } else if full_build {
        let parent = Path::new(binary).parent().unwrap_or_else(|| Path::new("."));
        dir_string(&parent.join(draco_lib_name(target)))
    } else {
        String::new()
    };
    if !draco_path.is_empty() {
        if !is_file(&draco_path) {
            return Err(format!(
                "native Draco provider missing: {draco_path}; build carrot_draco_provider or pass --draco-lib"
            ));
        }
        let mode = if target.ends_with("-pc-windows-msvc") { 420 } else { 493 };
        dirs.push(format!("{root}/lib"));
        pairs.push((format!("{root}/lib/{}", draco_lib_name(target)), draco_path, mode));
        for (arc, file) in [("LICENSE-DRACO", "LICENSE-DRACO"), ("NOTICE-DRACO.md", "NOTICE.md")] {
            pairs.push((
                format!("{root}/lib/{arc}"),
                dir_string(&repo.join("crates/carrot_draco_provider").join(file)),
                420,
            ));
        }
    }
    if want_std_libraries {
        let library_dir = std_libraries(binary, stage.path(), llvm_dll, target, &dir_string(&repo.join("packages")))?;
        let mut library_files = Vec::new();
        walk_collect(Path::new(&library_dir), &format!("{root}/lib/carrot"), false, &mut dirs, &mut library_files);
        for (arc, full) in library_files {
            pairs.push((arc, full, 420));
        }
    }

    eprintln!("packaging {name} ({} files)", pairs.len());
    let entries = build_entries_from_pairs(&root, &dirs, &pairs);
    let digest = write_tar_gz(&entries, Path::new(&archive), epoch)?;

    if !is_file(&archive) {
        return Err(format!("the archive is empty: {archive}"));
    }

    let main_archive = Archive { path: archive, digest };
    let mut archives = Vec::new();
    let mut selected = Vec::new();
    if components {
        selected.push("debuggers".to_string());
        selected.push("docs".to_string());
        selected.push("std-src".to_string());
    }
    if !lsp.is_empty() {
        selected.push("lsp".to_string());
    }
    selected.sort();
    for component in &selected {
        archives.push(package_component(repo, component, out, version, target, lsp, epoch)?);
    }

    let mut by_name: BTreeMap<String, &Archive> = BTreeMap::new();
    for archive in std::iter::once(&main_archive).chain(&archives) {
        by_name.insert(base_name(&archive.path), archive);
    }
    let mut sums_lines = String::new();
    for (bn, archive) in &by_name {
        let Archive { path, digest } = archive;
        let line = format!("{digest}  {bn}\n");
        write_text(&Path::new(out).join(format!("{bn}.sha256")), &line)?;
        sums_lines.push_str(&line);
        eprintln!("archive: {path}");
        eprintln!("sha256:  {digest}");
    }
    write_text(&Path::new(out).join(format!("SHA256SUMS.{target}")), &sums_lines)?;
    Ok(main_archive)
}

fn find_llvm_dll() -> String {
    let prefix = env_var("LLVM_SYS_231_PREFIX");
    if !prefix.is_empty() {
        let candidate = dir_string(&Path::new(&prefix).join("bin/LLVM-C.dll"));
        if is_file(&candidate) {
            return candidate;
        }
    }
    which("LLVM-C.dll")
}

fn copy_tree_filtered(src: &Path, dst: &Path) {
    let _ = fs::create_dir_all(dst);
    let entries = match fs::read_dir(src) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "target" || name == "dist" || name == ".git" {
            continue;
        }
        let from = src.join(&name);
        let to = dst.join(&name);
        if from.is_dir() {
            copy_tree_filtered(&from, &to);
        } else if from.is_file() {
            let _ = fs::copy(&from, &to);
        }
    }
}

fn error(message: &str) {
    eprintln!("error: {message}");
}

/// Entry point for `carrot release [options]`. Returns the process exit status.
pub fn run(args: &[String]) -> i32 {
    let root = repo_root();
    let mut target = String::new();
    let mut version = String::new();
    let mut channel = String::new();
    let mut out = dir_string(&root.join("dist"));
    let mut binary = String::new();
    let mut llvm_dll = String::new();
    let mut manager = String::new();
    let mut lsp = String::new();
    let mut components = false;
    let mut prebuilt = false;
    let mut skip_smoke = false;
    let mut skip_wgpu = false;
    let mut wgpu_lib = String::new();
    let mut draco_lib = String::new();
    let mut reproducible = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--print-version" {
            println!("{}", manifest_version(&root));
            return 0;
        }
        if arg == "-h" || arg == "--help" {
            println!("{USAGE}");
            return 0;
        }
        if arg == "--skip-smoke" {
            skip_smoke = true;
            i += 1;
            continue;
        }
        if arg == "--skip-wgpu" {
            skip_wgpu = true;
            i += 1;
            continue;
        }
        if arg == "--verify-reproducible" {
            reproducible = true;
            i += 1;
            continue;
        }
        if arg == "--components" {
            components = true;
            i += 1;
            continue;
        }
        if arg == "--prebuilt" {
            prebuilt = true;
            i += 1;
            continue;
        }
        if matches!(
            arg,
            "--target"
                | "--version"
                | "--channel"
                | "--out"
                | "--binary"
                | "--llvm-dll"
                | "--wgpu-lib"
                | "--draco-lib"
                | "--manager"
                | "--lsp"
        ) {
            if i + 1 >= args.len() {
                error(&format!("{arg} needs a value"));
                return 1;
            }
            let value = args[i + 1].clone();
            match arg {
                "--target" => target = value,
                "--version" => version = value,
                "--channel" => channel = value,
                "--out" => out = value,
                "--binary" => binary = value,
                "--llvm-dll" => llvm_dll = value,
                "--wgpu-lib" => wgpu_lib = value,
                "--draco-lib" => draco_lib = value,
                "--manager" => manager = value,
                "--lsp" => lsp = value,
                _ => {}
            }
            i += 2;
            continue;
        }
        error(&format!("unknown option: {arg} (try --help)"));
        return 1;
    }

    let mut result = || -> Result<Option<i32>, String> {
        if target.is_empty() {
            target = host_target();
        }
        if target.is_empty() {
            return Err("cannot determine the host triple; pass --target".to_string());
        }
        if !is_supported_target(&target) {
            return Err(format!("unsupported release target: {target} (see docs/releasing.md)"));
        }
        if version.is_empty() {
            version = env_var("CARROT_VERSION");
        }
        if version.is_empty() {
            version = manifest_version(&root);
        }
        if version.is_empty() {
            return Err("cannot read the workspace version from Cargo.toml; pass --version".to_string());
        }
        if channel.is_empty() {
            channel = env_var("CARROT_CHANNEL");
        }
        if channel.is_empty() {
            channel = "dev".to_string();
        }
        if channel != "dev" && channel != "nightly" && channel != "stable" {
            return Err(format!("the channel must be dev, nightly, or stable, not: {channel}"));
        }
        if !is_valid_version(&version) {
            return Err(format!("not a MAJOR.MINOR.PATCH version: {version}"));
        }
        if prebuilt && !binary.is_empty() {
            return Err("--prebuilt packages the built compiler; it cannot be combined with --binary".to_string());
        }
        if prebuilt && reproducible {
            return Err("--prebuilt cannot be combined with --verify-reproducible".to_string());
        }
        if reproducible && !binary.is_empty() {
            return Err("--verify-reproducible builds the compiler; it cannot be combined with --binary".to_string());
        }
        if !llvm_dll.is_empty() && !target.ends_with("-pc-windows-msvc") {
            return Err("--llvm-dll only applies to a Windows target".to_string());
        }
        if !llvm_dll.is_empty() && !is_file(&llvm_dll) {
            return Err(format!("--llvm-dll is not a file: {llvm_dll}"));
        }
        if !wgpu_lib.is_empty() && !is_file(&wgpu_lib) {
            return Err(format!("--wgpu-lib is not a file: {wgpu_lib}"));
        }
        if !binary.is_empty() && !is_file(&binary) {
            return Err(format!("the binary is missing or not executable: {binary}"));
        }
        if (!manager.is_empty() || !lsp.is_empty() || components) && binary.is_empty() {
            return Err("--manager, --lsp, and --components apply to --binary; a build packages its own".to_string());
        }
        if !manager.is_empty() && !is_file(&manager) {
            return Err(format!("--manager is not a file: {manager}"));
        }
        if !lsp.is_empty() && !is_file(&lsp) {
            return Err(format!("--lsp is not a file: {lsp}"));
        }

        let mut commit = env_var("CARROT_COMMIT");
        if commit.is_empty() {
            let root_text = dir_string(&root);
            let out = run_capture(
                "git",
                &["-C".to_string(), root_text, "rev-parse".to_string(), "--short=12".to_string(), "HEAD".to_string()],
                "",
                &[],
                &[],
                false,
            );
            if out.code == Some(0) {
                commit = out.stdout.trim().to_string();
            }
        }
        if commit.is_empty() {
            commit = "unknown".to_string();
        }
        let mut epoch_text = env_var("SOURCE_DATE_EPOCH");
        if epoch_text.is_empty() {
            let root_text = dir_string(&root);
            let out = run_capture(
                "git",
                &["-C".to_string(), root_text, "log".to_string(), "-1".to_string(), "--format=%ct".to_string()],
                "",
                &[],
                &[],
                false,
            );
            if out.code == Some(0) {
                epoch_text = out.stdout.trim().to_string();
            }
        }
        if epoch_text.is_empty() {
            epoch_text = "315532800".to_string();
        }
        let epoch: u64 = match epoch_text.parse::<i64>() {
            Ok(n) if n >= 0 => n as u64,
            _ => 315532800,
        };

        if !binary.is_empty() {
            check_binary_version(&binary, &version, &channel, &target)?;
            let options = PackageOptions {
                repo: &root,
                binary: &binary,
                out: &out,
                version: &version,
                target: &target,
                epoch,
                llvm_dll: &llvm_dll,
                manager: &manager,
                lsp: &lsp,
                components,
                std_libraries: false,
                wgpu_lib: &wgpu_lib,
                draco_lib: &draco_lib,
                skip_wgpu,
                full_build: false,
            };
            package_binary(&options)?;
            return Ok(Some(0));
        }

        if llvm_dll.is_empty() && target.ends_with("-pc-windows-msvc") && !uses_static_llvm(&target) {
            llvm_dll = find_llvm_dll();
            if llvm_dll.is_empty() {
                return Err("LLVM-C.dll not found; set LLVM_SYS_231_PREFIX to the LLVM 23 install or pass --llvm-dll"
                    .to_string());
            }
        }

        if reproducible {
            let holder = TempDir::new()?;
            let work = holder.path();
            let work_text = dir_string(work);
            let copy = work.join("source");
            copy_tree_filtered(&root, &copy);
            eprintln!("reproducibility run 1");
            let binary_a = build_binary(
                &root,
                &format!("{work_text}/target-a"),
                &version,
                &channel,
                &target,
                &commit,
                &epoch_text,
            )?;
            check_binary_version(&binary_a, &version, &channel, &target)?;
            if !skip_smoke {
                smoke_test(&binary_a, work, &target)?;
            }
            let (manager_a, lsp_a) = companions(&binary_a, &target);
            let options_a = PackageOptions {
                repo: &root,
                binary: &binary_a,
                out: &format!("{work_text}/out-a"),
                version: &version,
                target: &target,
                epoch,
                llvm_dll: &llvm_dll,
                manager: &manager_a,
                lsp: &lsp_a,
                components: true,
                std_libraries: true,
                wgpu_lib: &wgpu_lib,
                draco_lib: &draco_lib,
                skip_wgpu,
                full_build: true,
            };
            let archive_a = package_binary(&options_a)?;

            eprintln!("reproducibility run 2 (different checkout path)");
            let binary_b = build_binary(
                &copy,
                &format!("{work_text}/target-b"),
                &version,
                &channel,
                &target,
                &commit,
                &epoch_text,
            )?;
            check_binary_version(&binary_b, &version, &channel, &target)?;
            if !skip_smoke {
                smoke_test(&binary_b, work, &target)?;
            }
            let (manager_b, lsp_b) = companions(&binary_b, &target);
            let options_b = PackageOptions {
                repo: &copy,
                binary: &binary_b,
                out: &format!("{work_text}/out-b"),
                version: &version,
                target: &target,
                epoch,
                llvm_dll: &llvm_dll,
                manager: &manager_b,
                lsp: &lsp_b,
                components: true,
                std_libraries: true,
                wgpu_lib: &wgpu_lib,
                draco_lib: &draco_lib,
                skip_wgpu,
                full_build: true,
            };
            let archive_b = package_binary(&options_b)?;

            if archive_a.digest != archive_b.digest {
                return Err(format!(
                    "archives differ: {} ({}) vs {} ({})",
                    archive_a.digest, archive_a.path, archive_b.digest, archive_b.path
                ));
            }
            println!("reproducible: {}", archive_a.digest);
            return Ok(Some(0));
        }

        let native = host_target();
        if target != native {
            return Err(format!(
                "--target {target} is not the host triple ({native}); release jobs use a native runner per target"
            ));
        }
        let mut target_dir = env_var("CARGO_TARGET_DIR");
        if target_dir.is_empty() {
            target_dir = format!("{}/target", dir_string(&root));
        }
        let binary_built = if prebuilt {
            prebuilt_binary(&root, &target_dir, &target)?
        } else {
            build_binary(&root, &target_dir, &version, &channel, &target, &commit, &epoch_text)?
        };
        check_binary_version(&binary_built, &version, &channel, &target)?;
        let (mgr, lsp_built) = companions(&binary_built, &target);
        if !skip_smoke {
            let holder = TempDir::new()?;
            smoke_test(&binary_built, holder.path(), &target)?;
            smoke_test_manager(&mgr)?;
        }
        let options = PackageOptions {
            repo: &root,
            binary: &binary_built,
            out: &out,
            version: &version,
            target: &target,
            epoch,
            llvm_dll: &llvm_dll,
            manager: &mgr,
            lsp: &lsp_built,
            components: true,
            std_libraries: true,
            wgpu_lib: &wgpu_lib,
            draco_lib: &draco_lib,
            skip_wgpu,
            full_build: true,
        };
        package_binary(&options)?;
        Ok(Some(0))
    };

    match result() {
        Ok(Some(code)) => code,
        Ok(None) => 0,
        Err(message) => {
            error(&message);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_workspace_version() {
        let dir = TempDir::new().unwrap();
        write_text(
            &dir.path().join("Cargo.toml"),
            "[workspace]\n\n[workspace.package]\nversion = \"0.13.1\" # the manifest\n",
        )
        .unwrap();
        assert_eq!(manifest_version(dir.path()), "0.13.1");
    }

    #[test]
    fn bundle_program_is_carrot_source() {
        let source = bundle_program("use json\nuse toml\n");
        assert!(source.contains("println(\"bundle\")"), "{source}");
        assert!(!source.contains("println!"), "{source}");
    }

    #[test]
    fn validates_versions() {
        assert!(is_valid_version("0.13.2"));
        assert!(is_valid_version("0.13.2-dev.abc"));
        assert!(!is_valid_version("0.13"));
        assert!(!is_valid_version("0.13.2+build_1"));
    }

    /// Rehearsal-sized archive memory probe; run at two library counts and compare max RSS.
    /// Real official source packages plus synthetic 8 MiB library artifacts (each with one MiB
    /// of deterministic high-entropy bytes followed by a sparse, zero-filled tail).
    #[test]
    #[ignore = "release-sized packaging memory rehearsal"]
    fn release_sized_archive_memory_probe() {
        use std::io::Write;
        let count =
            env::var("CARROT_RELEASE_PROBE_LIBRARIES").unwrap_or_else(|_| "128".into()).parse::<usize>().unwrap();
        assert!((1..=128).contains(&count));
        let dir = TempDir::new().unwrap();
        let library_dir = dir.path().join("lib");
        fs::create_dir(&library_dir).unwrap();
        let mut data = vec![0u8; 1024 * 1024];
        let mut state = 0x1234_5678u32;
        for byte in &mut data {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        for i in 0..count {
            let mut file = fs::File::create(library_dir.join(format!("library-{i:03}.ctlib"))).unwrap();
            file.write_all(&data).unwrap();
            file.set_len(8 * 1024 * 1024).unwrap();
        }
        drop(data);
        let mut dirs = Vec::new();
        let mut raw = Vec::new();
        let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages");
        walk_collect(&packages, "root/packages", true, &mut dirs, &mut raw);
        walk_collect(&library_dir, "root/lib/carrot", false, &mut dirs, &mut raw);
        assert!(raw.len() > count);
        let pairs = raw.into_iter().map(|(arc, file)| (arc, file, 420)).collect::<Vec<_>>();
        let entries = build_entries_from_pairs("root", &dirs, &pairs);
        let archive = dir.path().join("release-sized.tar.gz");
        let digest = write_tar_gz(&entries, &archive, 315532800).unwrap();
        assert_eq!(digest, sha256_file(&dir_string(&archive)).unwrap());
        eprintln!("{count} libraries, {} entries, sha256: {digest}", entries.len());
    }

    // Spawn in a fresh test process so fixture PATH and release environment never affect
    // unrelated tests (process environment mutation is unsafe in a multithreaded Rust program).
    #[cfg(unix)]
    #[test]
    fn release_reproducibility_child() {
        let Ok(expected) = env::var("CARROT_RELEASE_FIXTURE_EXPECTED") else { return };
        let args = [
            "--verify-reproducible",
            "--target",
            "x86_64-unknown-linux-gnu",
            "--version",
            "9.9.9",
            "--channel",
            "dev",
            "--skip-wgpu",
            "--skip-smoke",
        ]
        .map(str::to_string);
        assert_eq!(run(&args), expected.parse::<i32>().unwrap());
    }

    /// Run the actual reproducibility command, staging, compiler checksum, package bundle and
    /// archive writer twice on differently rooted fixture checkouts. Only the costly compiler
    /// build and compiler-produced library bytes are replaced by deterministic fixture tools.
    #[cfg(unix)]
    #[test]
    fn release_reproducibility_command_accepts_equal_archives_and_rejects_differences() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path().join("checkout-1");
        let path_dir = tmp.path().join("tools");
        fs::create_dir_all(&path_dir).unwrap();
        let files = [
            "LICENSE",
            "README.md",
            "docs/error-codes.md",
            "docs/lints.md",
            "spec/toolchain.md",
            "std/src/list.ct",
            "debuggers/gdb/carrot_printers.py",
            "packages/sample/carrot.toml",
            "packages/sample/src/sample.ct",
            "crates/carrot_draco_provider/LICENSE-DRACO",
            "crates/carrot_draco_provider/NOTICE.md",
            "tests/driver/src/main.ct",
        ];
        for path in files {
            let dest = repo.join(path);
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            write_text(&dest, path).unwrap();
        }
        let fixture_compiler = r#"#!/bin/sh
set -eu
if [ "$*" = '--version' ]; then
    printf 'carrot 9.9.9\nchannel: dev\ntarget: x86_64-unknown-linux-gnu\n'
    exit 0
fi
[ -s "$CARROT_STD_CACHE_DIR/compiler" ]
if [ "$*" = 'build --backend=llvm --release main.ct -o main' ]; then
    printf 'fixture std' > "$CARROT_STD_CACHE_DIR/std.ctlib"
elif [ "$*" = 'build --backend=llvm --release bundle.ct -o bundle' ]; then
    [ "$(cat "$CARROT_STD_CACHE_DIR/std.ctlib")" = 'fixture std' ]
    grep -qx 'use sample' bundle.ct
    printf 'fixture official package' > "$CARROT_STD_CACHE_DIR/official.ctlib"
else
    exit 3
fi
"#;
        write_text(&repo.join("fixture-compiler"), fixture_compiler).unwrap();
        let fixture_cargo = r#"#!/bin/sh
set -eu
[ "$CARROT_VERSION" = 9.9.9 ]
[ "$CARROT_CHANNEL" = dev ]
[ "$SOURCE_DATE_EPOCH" = 315532800 ]
[ "$CARGO_INCREMENTAL" = 0 ]
case "$RUSTFLAGS" in
    *"--remap-path-prefix="*"=/carrot "*"--remap-path-prefix=$CARGO_TARGET_DIR=/carrot/target"*) ;;
    *) exit 4 ;;
esac
[ "$1" = build ]
[ "$2" = --release ]
[ "$3" = --locked ]
out="$CARGO_TARGET_DIR/release"
mkdir -p "$out"
cp fixture-compiler "$out/carrot"
chmod +x "$out/carrot"
printf 'fixture manager' > "$out/carrot-toolchain"
printf 'fixture lsp' > "$out/carrot-lsp"
printf 'fixture draco' > "$out/libcarrot_draco.so"
if [ "${CARROT_RELEASE_FIXTURE_DIVERGE:-0}" = 1 ] && [ "${PWD##*/}" = source ]; then
    printf 'different second checkout' >> "$out/libcarrot_draco.so"
fi
"#;
        let cargo = path_dir.join("cargo");
        write_text(&cargo, fixture_cargo).unwrap();
        fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755)).unwrap();
        let mut paths = vec![path_dir];
        paths.extend(env::split_paths(&env::var_os("PATH").unwrap()));
        let path = env::join_paths(paths).unwrap();
        for expected in ["0", "1"] {
            let output = Command::new(env::current_exe().unwrap())
                .args(["--exact", "tests::release_reproducibility_child", "--nocapture"])
                .env("CARROT_RELEASE_FIXTURE_EXPECTED", expected)
                .env("CARROT_RELEASE_FIXTURE_DIVERGE", expected)
                .env("CARROT_TESTS_DIR", repo.join("tests"))
                .env("CARROT_STATIC_LLVM", "0")
                .env("CARROT_COMMIT", "fixture")
                .env("SOURCE_DATE_EPOCH", "315532800")
                .env("PATH", &path)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stdout}\n{stderr}");
            assert!(stderr.contains("reproducibility run 2 (different checkout path)"), "{stderr}");
            if expected == "0" {
                let hash = stdout.lines().find_map(|line| line.strip_prefix("reproducible: ")).unwrap();
                assert_eq!(hash.len(), 64);
                assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
                assert_eq!(stderr.matches(&format!("sha256:  {hash}")).count(), 2);
            } else {
                assert!(stderr.contains("archives differ:"), "{stderr}");
                assert!(!stdout.contains("reproducible:"), "{stdout}");
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn standard_library_and_bundle_compile_once_each_in_release() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let packages = dir.path().join("packages");
        fs::create_dir_all(packages.join("sample/src")).unwrap();
        write_text(&packages.join("sample/carrot.toml"), "[package]\n").unwrap();
        write_text(&packages.join("sample/src/sample.ct"), "fn value(): i32 { 1 }\n").unwrap();

        let fake = dir.path().join("fake-compiler");
        let script = r#"#!/bin/sh
set -eu
[ -s "$CARROT_STD_CACHE_DIR/compiler" ]
if [ "${CARROT_MAKE_BUNDLE:-}" != 1 ]; then
    [ "$*" = 'build --backend=llvm --release main.ct -o main' ]
    printf warmed > "$CARROT_STD_CACHE_DIR/std-marker"
    exit 0
fi
[ "$(cat "$CARROT_STD_CACHE_DIR/std-marker")" = warmed ]
[ "$*" = 'build --backend=llvm --release bundle.ct -o bundle' ]
grep -qx 'use sample' bundle.ct
case "$CARROT_PACKAGES" in
    */failure-official) exit 17 ;;
esac
mkdir -p "$CARROT_STD_CACHE_DIR/libraries"
printf stable > "$CARROT_STD_CACHE_DIR/libraries/shared.ctlib"
printf '%s' optimized > "$CARROT_STD_CACHE_DIR/libraries/optimized.code"
"#;
        write_text(&fake, script).unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

        for mode in ["serial", "failure"] {
            let mode_packages = dir.path().join(format!("{mode}-official"));
            fs::create_dir_all(mode_packages.join("sample/src")).unwrap();
            write_text(&mode_packages.join("sample/carrot.toml"), "[package]\n").unwrap();
            write_text(&mode_packages.join("sample/src/sample.ct"), "fn value(): i32 { 1 }\n").unwrap();
            let stage = dir.path().join(format!("{mode}-stage"));
            let result = std_libraries(&dir_string(&fake), &stage, "", "fixture", &dir_string(&mode_packages));
            if mode == "failure" {
                assert!(result.is_err());
                continue;
            }
            let cache = PathBuf::from(result.unwrap());
            let mut names: Vec<String> = fs::read_dir(cache.join("libraries"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            assert_eq!(names, vec!["optimized.code".to_string(), "shared.ctlib".to_string()]);
            assert_eq!(fs::read_to_string(cache.join("libraries/shared.ctlib")).unwrap(), "stable");
        }
    }
}
