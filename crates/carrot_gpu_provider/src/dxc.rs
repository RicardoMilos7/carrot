//! Bounded, process-architecture DXC discovery. No DLL is loaded by the
//! selection stage; its pure file checks are exercised on every host.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Architecture {
    X86,
    X64,
    Arm64,
}

impl Architecture {
    fn pe_machine(self) -> u16 {
        match self {
            Self::X86 => 0x014c,
            Self::X64 => 0x8664,
            Self::Arm64 => 0xaa64,
        }
    }

    fn sdk_name(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X64 => "x64",
            Self::Arm64 => "arm64",
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn process() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Arm64
        } else if cfg!(target_arch = "x86") {
            Self::X86
        } else {
            Self::X64
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Candidate {
    pub compiler: PathBuf,
    pub validator: PathBuf,
    pub origin: &'static str,
}

#[derive(Default)]
pub(crate) struct Discovery {
    pub candidates: Vec<Candidate>,
    pub rejected: Vec<String>,
}

/// Check the DOS/PE header, expected machine and DLL bit without mapping or
/// executing anything. Bound the PE header seek even for adversarial files.
fn is_dll(path: &Path, architecture: Architecture) -> io::Result<bool> {
    let mut file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Ok(false);
    }
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Ok(false);
    }
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    if !(64..=1024 * 1024).contains(&offset) {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 26];
    file.read_exact(&mut pe)?;
    let machine = u16::from_le_bytes(pe[4..6].try_into().unwrap());
    let optional = u16::from_le_bytes(pe[20..22].try_into().unwrap());
    let characteristics = u16::from_le_bytes(pe[22..24].try_into().unwrap());
    let magic = u16::from_le_bytes(pe[24..26].try_into().unwrap());
    Ok(&pe[..4] == b"PE\0\0"
        && machine == architecture.pe_machine()
        && characteristics & 0x2000 != 0
        && optional >= 2
        && magic == if architecture == Architecture::X86 { 0x10b } else { 0x20b })
}

fn pair(path: &Path, origin: &'static str, architecture: Architecture) -> Result<Candidate, &'static str> {
    let path = if path.is_dir() { path.join("dxcompiler.dll") } else { path.to_owned() };
    let compiler = path.canonicalize().map_err(|_| "compiler absent")?;
    let directory = compiler.parent().ok_or("compiler has no directory")?;
    let validator = directory.join("dxil.dll").canonicalize().map_err(|_| "matching dxil.dll absent")?;
    if validator.parent() != Some(directory) {
        return Err("validator resolves outside the compiler directory");
    }
    if !is_dll(&compiler, architecture).unwrap_or(false) {
        return Err("compiler is not a DLL for this process architecture");
    }
    if !is_dll(&validator, architecture).unwrap_or(false) {
        return Err("validator is not a DLL for this process architecture");
    }
    Ok(Candidate { compiler, validator, origin })
}

fn version(name: &str) -> Option<[u32; 4]> {
    let mut parts = name.split('.');
    let result = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    if parts.next().is_some() { None } else { Some(result) }
}

fn sdk_paths(roots: &[PathBuf], architecture: Architecture) -> Vec<PathBuf> {
    let mut versioned = Vec::new();
    for root in roots.iter().filter(|root| root.is_absolute()) {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                if let Some(number) = entry.file_name().to_str().and_then(version) {
                    versioned.push((number, entry.path().join(architecture.sdk_name())));
                }
            }
        }
    }
    // Compare components numerically, not lexicographically (10.0.10.0
    // must precede 10.0.9.0), even across both Program Files roots.
    versioned.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut paths: Vec<_> = versioned.into_iter().map(|(_, path)| path).collect();
    paths.extend(roots.iter().filter(|root| root.is_absolute()).map(|root| root.join(architecture.sdk_name())));
    paths
}

/// Explicit paths can be files or directories and may be relative by intent;
/// automatic directories must be absolute. Never implicitly inspect the CWD.
/// `sdk_roots` are the Windows Kits/10/bin directories, `system` System32.
pub(crate) fn discover(
    explicit: &[PathBuf],
    executable: Option<&Path>,
    path_dirs: &[PathBuf],
    sdk_roots: &[PathBuf],
    system: Option<&Path>,
    architecture: Architecture,
) -> Discovery {
    let mut out = Discovery::default();
    let mut seen = HashSet::new();
    let mut consider = |path: &Path, origin: &'static str| {
        if out.candidates.len() >= 64 {
            return;
        }
        match pair(path, origin, architecture) {
            Ok(candidate) => {
                if seen.insert(candidate.compiler.clone()) {
                    out.candidates.push(candidate);
                }
            }
            Err(reason) => {
                // Avoid a log entry for every unrelated ordinary PATH dir.
                let present = if path.is_dir() { path.join("dxcompiler.dll").is_file() } else { path.is_file() };
                if out.rejected.len() < 128 && (origin == "explicit override" || present) {
                    out.rejected.push(format!("{origin} {}: {reason}", path.display()));
                }
            }
        }
    };
    for path in explicit.iter().filter(|p| !p.as_os_str().is_empty()) {
        consider(path, "explicit override");
    }
    let cwd = std::env::current_dir().ok().and_then(|path| path.canonicalize().ok());
    if let Some(dir) = executable.filter(|path| path.is_absolute()).and_then(Path::parent) {
        consider(dir, "application directory");
    }
    for dir in path_dirs.iter().filter(|dir| dir.is_absolute()) {
        // A PATH entry naming the working directory is still an implicit
        // current-directory load. The executable directory, if equal, was
        // explicitly considered above.
        if cwd.as_ref().is_some_and(|cwd| dir.canonicalize().ok().as_ref() == Some(cwd)) {
            continue;
        }
        consider(dir, "absolute PATH directory");
    }
    for dir in sdk_paths(sdk_roots, architecture) {
        consider(&dir, "Windows SDK");
    }
    if let Some(dir) = system.filter(|dir| dir.is_absolute()) {
        consider(dir, "System32");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);
    static NEXT: AtomicU64 = AtomicU64::new(0);
    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "carrot-dxc-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
        fn dir(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn dll(dir: &Path, name: &str, machine: Architecture) {
        fs::create_dir_all(dir).unwrap();
        let mut bytes = vec![0; 90];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
        bytes[64..68].copy_from_slice(b"PE\0\0");
        bytes[68..70].copy_from_slice(&machine.pe_machine().to_le_bytes());
        bytes[84..86].copy_from_slice(&2u16.to_le_bytes());
        bytes[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
        let magic = if machine == Architecture::X86 { 0x10bu16 } else { 0x20bu16 };
        bytes[88..90].copy_from_slice(&magic.to_le_bytes());
        fs::write(dir.join(name), bytes).unwrap();
    }
    fn dxc_pair(dir: &Path, machine: Architecture) {
        dll(dir, "dxcompiler.dll", machine);
        dll(dir, "dxil.dll", machine);
    }
    #[test]
    fn executable_pair_precedes_path_and_sdk_with_explicit_override_first() {
        let f = Fixture::new();
        let app = f.dir("app");
        let other = f.dir("other");
        let kit = f.dir("sdk");
        let system = f.dir("system");
        for dir in [&app, &other, &system, &kit.join("10.0.10.0/x64")] {
            dxc_pair(dir, Architecture::X64);
        }
        let exe = app.join("game.exe");
        let found = discover(
            &[],
            Some(&exe),
            &[PathBuf::new(), PathBuf::from("relative"), other.clone()],
            std::slice::from_ref(&kit),
            Some(&system),
            Architecture::X64,
        );
        assert_eq!(
            found.candidates.iter().map(|c| c.origin).collect::<Vec<_>>(),
            ["application directory", "absolute PATH directory", "Windows SDK", "System32"]
        );
        let explicit =
            discover(&[other.join("dxcompiler.dll")], Some(&exe), &[other], &[kit], Some(&system), Architecture::X64);
        assert_eq!(explicit.candidates[0].origin, "explicit override");
        assert_eq!(explicit.candidates.len(), 4); // no duplicate load
    }
    #[test]
    fn wrong_machine_missing_validator_and_bad_pe_yield_to_valid_arm64_sdk() {
        let f = Fixture::new();
        let app = f.dir("app");
        let other = f.dir("other");
        let wrong = f.dir("wrong");
        let kit = f.dir("sdk");
        dxc_pair(&app, Architecture::X64);
        dll(&other, "dxcompiler.dll", Architecture::Arm64);
        dll(&wrong, "dxcompiler.dll", Architecture::Arm64);
        dll(&wrong, "dxil.dll", Architecture::X64);
        dxc_pair(&kit.join("10.0.100.0/x64"), Architecture::X64);
        dxc_pair(&kit.join("10.0.9.0/arm64"), Architecture::Arm64);
        dxc_pair(&kit.join("10.0.10.0/arm64"), Architecture::Arm64);
        let found = discover(&[other], Some(&app.join("game.exe")), &[wrong], &[kit], None, Architecture::Arm64);
        assert_eq!(found.candidates.len(), 2);
        assert!(found.candidates[0].compiler.ends_with("10.0.10.0/arm64/dxcompiler.dll"));
        assert!(found.candidates[1].compiler.ends_with("10.0.9.0/arm64/dxcompiler.dll"));
        assert!(found.rejected.iter().any(|e| e.contains("matching dxil.dll absent")));
        assert!(found.rejected.iter().any(|e| e.contains("compiler is not a DLL")));
        assert!(found.rejected.iter().any(|e| e.contains("validator is not a DLL")));
    }
    #[test]
    fn truncated_non_dll_and_unbounded_header_are_not_loadable_candidates() {
        let f = Fixture::new();
        let app = f.dir("app");
        dxc_pair(&app, Architecture::X86);
        let file = app.join("dxcompiler.dll");
        let original = fs::read(&file).unwrap();
        for bad in [
            vec![0; 63],
            vec![0; 90],
            {
                let mut b = original.clone();
                b[86] = 0;
                b[87] = 0;
                b
            },
            {
                let mut b = original.clone();
                b[60..64].copy_from_slice(&u32::MAX.to_le_bytes());
                b
            },
        ] {
            fs::write(&file, bad).unwrap();
            assert!(
                discover(std::slice::from_ref(&file), None, &[], &[], None, Architecture::X86).candidates.is_empty()
            );
        }
        fs::write(&file, original).unwrap();
        assert_eq!(discover(&[file], None, &[], &[], None, Architecture::X86).candidates.len(), 1);
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn process_candidates(explicit_path: Option<&str>) -> Discovery {
    let mut explicit = Vec::new();
    if let Some(path) = explicit_path.filter(|path| !path.is_empty()) {
        explicit.push(PathBuf::from(path));
    }
    for key in ["WGPU_DXC_PATH", "CARROT_DXC_PATH"] {
        if let Some(path) = std::env::var_os(key).filter(|path| !path.is_empty()) {
            explicit.push(PathBuf::from(path));
        }
    }
    let executable = std::env::current_exe().ok();
    let path_dirs =
        std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>()).unwrap_or_default();
    let sdk_roots: Vec<_> = ["ProgramFiles(x86)", "ProgramFiles"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|root| PathBuf::from(root).join("Windows Kits").join("10").join("bin"))
        .collect();
    let system = std::env::var_os("SystemRoot").map(|path| PathBuf::from(path).join("System32"));
    discover(&explicit, executable.as_deref(), &path_dirs, &sdk_roots, system.as_deref(), Architecture::process())
}

/// Restrict the dependency search while probing the identified absolute
/// pair. Keep both references live through wgpu's own compiler creation.
/// Neither of these handles is an application-facing GPU resource.
#[cfg(target_os = "windows")]
pub(crate) mod windows_loader {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }
    struct Module(*mut c_void);
    impl Drop for Module {
        fn drop(&mut self) {
            unsafe { FreeLibrary(self.0) };
        }
    }
    fn load(path: &Path) -> io::Result<Module> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "interior NUL in DXC path"));
        }
        wide.push(0);
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32:
        // no current-directory, ambient PATH or arbitrary user-directory
        // dependency search when initially loading this compiler pair.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x100 | 0x800) };
        if module.is_null() { Err(io::Error::last_os_error()) } else { Ok(Module(module)) }
    }
    pub(crate) struct Pair {
        _compiler: Module,
        _validator: Module,
    }
    pub(crate) fn probe(candidate: &Candidate) -> io::Result<Pair> {
        let validator = load(&candidate.validator)?;
        let compiler = load(&candidate.compiler)?;
        if unsafe { GetProcAddress(compiler.0, c"DxcCreateInstance".as_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Pair { _compiler: compiler, _validator: validator })
    }
}
