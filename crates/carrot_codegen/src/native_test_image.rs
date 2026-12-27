//! Test execution of the CPU dispatch IR. On Windows use the real COFF linker
//! and DLL loader: MCJIT cannot reliably resolve private weak/COMDAT relocations.
//! Keep the existing native JIT oracles on other platforms. Linux tests may opt
//! into the same linked-image route to exercise its object/link/load lifecycle.
use inkwell::{
    OptimizationLevel,
    execution_engine::ExecutionEngine,
    module::Module,
    targets::{CodeModel, FileType, RelocMode, Target, TargetTriple},
};
use std::{
    ffi::{CString, OsString, c_void},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) enum NativeTestImage<'ctx> {
    Jit(ExecutionEngine<'ctx>),
    Linked(LinkedImage),
}

impl<'ctx> NativeTestImage<'ctx> {
    pub(crate) fn new(module: Module<'ctx>, exports: &[&str]) -> Self {
        module.verify().unwrap();
        if cfg!(windows) || std::env::var_os("CARROT_TEST_LINKED_IMAGE").is_some() {
            Self::Linked(LinkedImage::new(&module, exports))
        } else {
            Self::Jit(module.create_jit_execution_engine(OptimizationLevel::Default).unwrap())
        }
    }

    /// SAFETY: F must be the exact native ABI function pointer type for the
    /// named export. The caller must keep this image alive for all calls.
    pub(crate) unsafe fn function<F: Copy>(&self, name: &str) -> F {
        let address = match self {
            Self::Jit(engine) => engine.get_function_address(name).unwrap(),
            Self::Linked(image) => platform::symbol(image.handle, name),
        };
        assert_ne!(address, 0, "missing native test export {name}");
        assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<usize>());
        // SAFETY: the caller supplies the signature; native supported targets
        // represent function pointers as one machine address.
        unsafe { std::mem::transmute_copy(&address) }
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("carrot-native-image-{}-{id}", std::process::id()));
            match std::fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test image directory: {error}"),
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Only this test's newly created directory is removed, after unloading the image.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn llvm_tool(name: &str) -> PathBuf {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    std::env::var_os("LLVM_SYS_231_PREFIX")
        .or_else(|| option_env!("LLVM_SYS_231_PREFIX").map(OsString::from))
        .map_or_else(|| PathBuf::from(&exe), |root| PathBuf::from(root).join("bin").join(exe.clone()))
}

pub(crate) struct LinkedImage {
    handle: *mut c_void,
    _scratch: Scratch,
}

impl LinkedImage {
    fn new(module: &Module<'_>, exports: &[&str]) -> Self {
        let scratch = Scratch::new();
        let triple = TargetTriple::create(carrot_tir::target::Target::host().backend_triple());
        let machine = Target::from_triple(&triple)
            .unwrap()
            .create_target_machine(
                &triple,
                "generic",
                "",
                OptimizationLevel::Default,
                RelocMode::PIC,
                CodeModel::Default,
            )
            .unwrap();
        module.set_triple(&triple);
        module.set_data_layout(&machine.get_target_data().get_data_layout());
        module.verify().unwrap();
        let object = scratch.0.join("fixture.o");
        machine.write_to_file(module, FileType::Object, &object).unwrap();
        let path = platform::link(&scratch.0, &object, exports);
        let handle = platform::open(&path);
        Self { handle, _scratch: scratch }
    }
}

impl Drop for LinkedImage {
    fn drop(&mut self) {
        platform::close(self.handle);
    }
}

fn checked_link(cmd: &mut std::process::Command) {
    let result = cmd.output().unwrap_or_else(|e| panic!("cannot run native test linker {cmd:?}: {e}"));
    assert!(
        result.status.success(),
        "native test linker {cmd:?}: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryW(path: *const u16) -> *mut c_void;
        fn GetProcAddress(handle: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(handle: *mut c_void) -> i32;
    }

    pub(super) fn link(dir: &Path, object: &Path, exports: &[&str]) -> PathBuf {
        // Distinct filenames as well as directories avoid module-name aliasing
        // while Rust executes these independent fixtures concurrently.
        let path = dir.join(dir.file_name().unwrap()).with_extension("dll");
        let mut out = OsString::from("/out:");
        out.push(&path);
        let def = dir.join("fixture.def");
        std::fs::write(&def, format!("EXPORTS\n{}\n", exports.join("\n"))).unwrap();
        let mut definition = OsString::from("/def:");
        definition.push(def);
        // No CRT entry point. The SDK import library resolves genuine feature
        // probes if a native kernel uses them. Pure fixtures have no imports.
        checked_link(
            std::process::Command::new(llvm_tool("lld-link"))
                .args(["/nologo", "/dll", "/noentry", "/nodefaultlib"])
                .arg(out)
                .arg(definition)
                .arg(object)
                .arg("kernel32.lib"),
        );
        path
    }

    pub(super) fn open(path: &Path) -> *mut c_void {
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: absolute NUL-terminated path to the newly linked test DLL.
        let handle = unsafe { LoadLibraryW(path.as_ptr()) };
        assert!(!handle.is_null(), "LoadLibraryW: {}", std::io::Error::last_os_error());
        handle
    }

    pub(super) fn symbol(handle: *mut c_void, name: &str) -> usize {
        let name = CString::new(name).unwrap();
        // SAFETY: image handle is still live and name is NUL terminated.
        unsafe { GetProcAddress(handle, name.as_ptr().cast()) as usize }
    }

    pub(super) fn close(handle: *mut c_void) {
        // SAFETY: one successful load, no active calls remain.
        assert_ne!(unsafe { FreeLibrary(handle) }, 0);
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    pub(super) fn link(dir: &Path, object: &Path, _exports: &[&str]) -> PathBuf {
        let path = dir.join(if cfg!(target_os = "macos") { "fixture.dylib" } else { "fixture.so" });
        let kind = if cfg!(target_os = "macos") { "-dynamiclib" } else { "-shared" };
        checked_link(std::process::Command::new(llvm_tool("clang")).arg(kind).arg(object).arg("-o").arg(&path));
        path
    }

    pub(super) fn open(path: &Path) -> *mut c_void {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: absolute NUL-terminated path to the newly linked fixture.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        assert!(!handle.is_null(), "could not load native test image");
        handle
    }

    pub(super) fn symbol(handle: *mut c_void, name: &str) -> usize {
        let name = CString::new(name).unwrap();
        // SAFETY: image handle is live and name is NUL terminated.
        unsafe { libc::dlsym(handle, name.as_ptr()) as usize }
    }

    pub(super) fn close(handle: *mut c_void) {
        // SAFETY: one successful load and no active calls remain.
        assert_eq!(unsafe { libc::dlclose(handle) }, 0);
    }
}
