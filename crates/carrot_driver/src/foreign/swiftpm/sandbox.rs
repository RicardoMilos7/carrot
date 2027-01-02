//! Run untrusted SwiftPM manifest programs in a narrow Linux mount/PID sandbox.
//! SwiftPM's own Sandbox.apply is a no-op on Linux (6.4); we never fall back to it.
//! Manifest output is treated as untrusted data and the original scripts are never built.

use carrot_lsp::json::Json;
#[cfg(target_os = "linux")]
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct Toolchain {
    bin: PathBuf,
    lib: PathBuf,
    #[cfg(target_os = "linux")]
    include: Option<PathBuf>,
    version: String,
}

fn find(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn exact_version(version: &str) -> bool {
    carrot_query::semver::Version::parse(version)
        .is_ok_and(|v| v.pre.is_empty() && v.build.is_empty() && v.to_string() == version)
}

impl Toolchain {
    pub(super) fn find(pin: Option<&str>, target: &str) -> Result<Self, String> {
        let version = pin.ok_or("add an exact [swift] toolchain pin (e.g. 6.4.4)")?;
        if !exact_version(version) {
            return Err(format!("Swift toolchain `{version}` must be an exact major.minor.patch pin"));
        }
        let host = carrot_tir::target::Target::host();
        if !cfg!(target_os = "linux") || host.triple() != target {
            return Err(format!("SwiftPM source bindings require a confined native Linux host, not {target}"));
        }
        let swift = match std::env::var_os("CARROT_SWIFT") {
            Some(path) => {
                let path = PathBuf::from(path);
                if !path.is_absolute() {
                    return Err(
                        "CARROT_SWIFT must be an absolute path to the selected Swift toolchain's swift executable"
                            .into(),
                    );
                }
                path
            }
            None => {
                find("swift").ok_or("Swift toolchain is missing: install the pinned release or set CARROT_SWIFT")?
            }
        };
        // Canonicalize the directory rather than the executable: swiftc and swift both
        // normally point at the driver, which dispatches based on argv[0].
        let bin = swift
            .parent()
            .ok_or("Swift toolchain path has no binary directory")?
            .canonicalize()
            .map_err(|e| format!("open Swift toolchain: {e}"))?;
        let root = bin.parent().ok_or("Swift toolchain binary directory has no parent")?;
        let lib = root.join("lib");
        if !lib.join("swift").is_dir() || !bin.join("swift-symbolgraph-extract").is_file() {
            return Err("Swift toolchain does not contain its standard library and symbol graph extractor".into());
        }
        #[cfg(target_os = "linux")]
        let include = root.join("include");
        let toolchain = Self {
            bin,
            lib,
            #[cfg(target_os = "linux")]
            include: include.is_dir().then_some(include),
            version: version.into(),
        };
        for name in ["swift", "swiftc"] {
            let exe = toolchain.bin.join(name);
            let mut command = Command::new(&exe);
            command.arg("--version");
            let out = capture(&mut command, Duration::from_secs(10), 64 * 1024)?;
            let found = String::from_utf8_lossy(&out);
            let observed = found.lines().find_map(|line| {
                line.split_once("Swift version ").and_then(|(_, tail)| tail.split_whitespace().next())
            });
            if observed != Some(version) {
                return Err(format!("Swift toolchain mismatch: expected exactly {version}; {name} reported {found:?}"));
            }
        }
        Ok(toolchain)
    }

    pub(super) fn runtime_lib(&self) -> PathBuf {
        self.lib.join("swift/linux")
    }
    pub(super) fn version(&self) -> &str {
        &self.version
    }

    /// The package is a verified plain source snapshot. It sees only its own
    /// immutable tree, the selected Swift installation and system tool files.
    /// No user home, working directory, credentials or network sockets enter.
    #[cfg(target_os = "linux")]
    pub(super) fn manifest(&self, source: &Path) -> Result<Json, String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;

        let bwrap = find("bwrap")
            .ok_or("controlled Swift manifest evaluation requires bubblewrap (bwrap); refusing unconfined execution")?;
        let source = source.canonicalize().map_err(|e| format!("open package snapshot: {e}"))?;
        let temp = crate::TempDir::new().map_err(|e| format!("create Swift manifest filter: {e}"))?;
        let filter_path = temp.path.join("swift-manifest.bpf");
        fs::write(&filter_path, no_network_filter()?)
            .map_err(|e| format!("write Swift manifest syscall filter: {e}"))?;
        let filter = fs::File::open(filter_path).map_err(|e| format!("open Swift manifest syscall filter: {e}"))?;
        let fd = filter.as_raw_fd();

        let mut command = Command::new(bwrap);
        command
            .args([
                "--unshare-user",
                "--unshare-pid",
                "--unshare-ipc",
                "--unshare-uts",
                "--unshare-cgroup",
                "--die-with-parent",
                "--new-session",
                "--cap-drop",
                "ALL",
                "--clearenv",
                "--seccomp",
            ])
            .arg(fd.to_string());
        // Mount only system paths needed by the compiler and loader, not /usr/local,
        // /etc or the actual user home. Missing required paths fail the sandbox.
        for path in ["/usr/bin", "/usr/lib", "/usr/include", "/usr/share", "/lib", "/lib64", "/etc/ld.so.cache"] {
            if Path::new(path).exists() {
                command.args(["--ro-bind", path, path]);
            }
        }
        command.arg("--ro-bind").arg(&self.bin).arg("/swift/usr/bin");
        command.arg("--ro-bind").arg(&self.lib).arg("/swift/usr/lib");
        if let Some(include) = &self.include {
            command.arg("--ro-bind").arg(include).arg("/swift/usr/include");
        }
        command.arg("--ro-bind").arg(&source).arg("/package");
        command.args([
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--size",
            "268435456",
            "--tmpfs",
            "/tmp",
            "--setenv",
            "HOME",
            "/tmp/home",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "PATH",
            "/swift/usr/bin:/usr/bin",
            "--chdir",
            "/tmp",
            "/swift/usr/bin/swift",
            "package",
            "--package-path",
            "/package",
            "--scratch-path",
            "/tmp/build",
            "--cache-path",
            "/tmp/cache",
            "--config-path",
            "/tmp/config",
            "--security-path",
            "/tmp/security",
            "dump-package",
        ]);
        // The parent's descriptor remains close-on-exec. Only this forked child
        // may carry that one filter fd across exec of bwrap. The syscall filter
        // is installed by bwrap after namespace setup, before Swift execution.
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for (resource, maximum) in [
                    (libc::RLIMIT_CPU, 60),
                    (libc::RLIMIT_AS, 4 * 1024 * 1024 * 1024),
                    (libc::RLIMIT_FSIZE, 64 * 1024 * 1024),
                    (libc::RLIMIT_CORE, 0),
                    (libc::RLIMIT_NPROC, 128),
                ] {
                    let limit = libc::rlimit { rlim_cur: maximum, rlim_max: maximum };
                    if libc::setrlimit(resource, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let output = capture(&mut command, Duration::from_secs(90), OUTPUT_LIMIT)?;
        Json::parse_strict(std::str::from_utf8(&output).map_err(|_| "Swift manifest returned invalid UTF-8")?)
            .map_err(|e| format!("invalid SwiftPM manifest output: {e}"))
    }

    /// Execute only sanitized native builds in the same private mount and
    /// syscall environment as manifest evaluation. Preserve absolute paths
    /// for the compiler's declaration coordinates.
    #[cfg(target_os = "linux")]
    pub(super) fn build(
        &self,
        work: &Path,
        args: &[&std::ffi::OsStr],
        timeout: Duration,
        cap: usize,
    ) -> Result<Vec<u8>, String> {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        let bwrap = find("bwrap").ok_or("SwiftPM native builds require bubblewrap")?;
        let temp = crate::TempDir::new().map_err(|e| e.to_string())?;
        let filter_path = temp.path.join("swift-build.bpf");
        fs::write(&filter_path, no_network_filter()?).map_err(|e| e.to_string())?;
        let filter = fs::File::open(filter_path).map_err(|e| e.to_string())?;
        let fd = filter.as_raw_fd();
        let home = super::super::cache_dir(work, Path::new("home"))?;
        let mut command = Command::new(bwrap);
        command
            .args([
                "--unshare-user",
                "--unshare-pid",
                "--unshare-ipc",
                "--unshare-uts",
                "--unshare-cgroup",
                "--die-with-parent",
                "--new-session",
                "--cap-drop",
                "ALL",
                "--clearenv",
                "--seccomp",
            ])
            .arg(fd.to_string());
        for path in ["/usr/bin", "/usr/lib", "/usr/include", "/usr/share", "/lib", "/lib64", "/etc/ld.so.cache"] {
            if Path::new(path).exists() {
                command.args(["--ro-bind", path, path]);
            }
        }
        command.args(["--proc", "/proc", "--dev", "/dev", "--size", "268435456", "--tmpfs", "/tmp"]);
        for path in [&self.bin, &self.lib].into_iter().chain(self.include.iter()) {
            command.arg("--ro-bind").arg(path).arg(path);
        }
        command.arg("--bind").arg(work).arg(work);
        for dir in ["packages", "shim"] {
            let path = work.join(dir);
            if path.is_dir() {
                command.arg("--ro-bind").arg(&path).arg(&path);
            }
        }
        command
            .arg("--setenv")
            .arg("HOME")
            .arg(&home)
            .arg("--setenv")
            .arg("PATH")
            .arg(format!("{}:/usr/bin:/bin", self.bin.display()))
            .arg("--setenv")
            .arg("TMPDIR")
            .arg("/tmp")
            .arg("--setenv")
            .arg("XDG_CACHE_HOME")
            .arg(home.join("cache"))
            .arg("--setenv")
            .arg("XDG_CONFIG_HOME")
            .arg(home.join("config"))
            .arg("--setenv")
            .arg("CLANG_MODULE_CACHE_PATH")
            .arg(home.join("clang"))
            .arg("--setenv")
            .arg("SWIFT_MODULECACHE_PATH")
            .arg(home.join("swift"))
            .arg("--chdir")
            .arg(work)
            .arg(self.bin.join("swift"))
            .args(args);
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for (resource, maximum) in [
                    (libc::RLIMIT_CPU, 300),
                    (libc::RLIMIT_AS, 8 * 1024 * 1024 * 1024),
                    (libc::RLIMIT_FSIZE, 256 * 1024 * 1024),
                    (libc::RLIMIT_CORE, 0),
                    (libc::RLIMIT_NPROC, 128),
                ] {
                    let limit = libc::rlimit { rlim_cur: maximum, rlim_max: maximum };
                    if libc::setrlimit(resource, &limit) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        capture(&mut command, timeout, cap)
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn build(&self, _: &Path, _: &[&std::ffi::OsStr], _: Duration, _: usize) -> Result<Vec<u8>, String> {
        Err("SwiftPM native build sandbox not supported on this host".into())
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn manifest(&self, _source: &Path) -> Result<Json, String> {
        Err("controlled SwiftPM manifest evaluation is not supported on this host".into())
    }
}

/// Deny network sockets even on Linux hosts where unprivileged network
/// namespaces are unavailable. Socketpair only creates an anonymous connected
/// pair; no other network handles are inherited by the sandbox. io_uring is
/// denied because it could otherwise perform socket operations behind a filter.
#[cfg(target_os = "linux")]
fn no_network_filter() -> Result<Vec<u8>, String> {
    let arch = if cfg!(target_arch = "x86_64") {
        0xc000003e // AUDIT_ARCH_X86_64
    } else if cfg!(target_arch = "aarch64") {
        0xc00000b7 // AUDIT_ARCH_AARCH64
    } else {
        return Err("Swift manifest sandbox has no syscall filter for this architecture".into());
    };
    let load = |offset| (0x20u16, 0u8, 0u8, offset); // BPF_LD | BPF_W | BPF_ABS
    let eq = |value, yes, no| (0x15, yes, no, value);
    let ret = |value| (0x06, 0, 0, value);
    let kill = ret(0x80000000); // SECCOMP_RET_KILL_PROCESS
    let deny = ret(0x00050000 | libc::EPERM as u32);
    let mut code = vec![
        load(4),
        eq(arch, 1, 0),
        kill,    // seccomp_data.arch
        load(0), // seccomp_data.nr
        (0x35, 0, 1, 0x40000000),
        kill, // refuse x32 syscall namespace
    ];
    for call in [
        libc::SYS_socket,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
    ] {
        code.push(eq(call as u32, 0, 1));
        code.push(deny);
    }
    code.push(ret(0x7fff0000)); // SECCOMP_RET_ALLOW
    let mut bytes = Vec::with_capacity(code.len() * 8);
    for (op, yes, no, value) in code {
        bytes.extend(op.to_ne_bytes());
        bytes.push(yes);
        bytes.push(no);
        bytes.extend(value.to_ne_bytes());
    }
    Ok(bytes)
}

/// Bounded child output and wall time; the two pipes are drained independently.
/// A separate process group gives a timeout a way to terminate descendants as
/// well as the immediate tool. For manifest evaluation bwrap also kills its
/// entire private PID namespace when its monitor exits.
pub(super) fn capture(command: &mut Command, timeout: Duration, cap: usize) -> Result<Vec<u8>, String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let tool = format!("{:?}", command.get_program());
    let mut child = command.spawn().map_err(|e| format!("cannot start {tool}: {e}"))?;
    let out = child.stdout.take().ok_or("tool output pipe missing")?;
    let err = child.stderr.take().ok_or("tool diagnostic pipe missing")?;
    let read = move |mut input: Box<dyn Read + Send>| -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        (&mut input).take(cap as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() > cap {
            return Err("tool output exceeds the size limit".into());
        }
        Ok(bytes)
    };
    let stdout = thread::spawn(move || read(Box::new(out)));
    let stderr = thread::spawn(move || read(Box::new(err)));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("wait for {tool}: {e}"))? {
            break status;
        }
        if start.elapsed() >= timeout {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{tool} exceeded its wall-clock budget"));
        }
        thread::sleep(Duration::from_millis(20));
    };
    let out = stdout.join().map_err(|_| "tool stdout reader panicked")??;
    let err = stderr.join().map_err(|_| "tool stderr reader panicked")??;
    if !status.success() {
        let text = String::from_utf8_lossy(&err);
        return Err(format!("{tool} failed ({status}): {}", text.chars().take(4000).collect::<String>().trim()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_pin_not_version_range() {
        assert!(exact_version("6.4.4"));
        for bad in ["6.4", "6.4.4+local", "6.4.4-dev", "^6.4.4", " 6.4.4 "] {
            assert!(!exact_version(bad), "{bad}");
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_host_rejects_swiftpm_before_toolchain_lookup() {
        let host = carrot_tir::target::Target::host();
        let err = Toolchain::find(Some("6.4.4"), host.triple()).unwrap_err();
        assert!(err.contains("confined native Linux host"), "{err}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn actual_swift_manifest_is_confined() {
        if std::env::var_os("CARROT_SWIFT_TEST").is_none() {
            return;
        }
        let swift = Toolchain::find(Some("6.4.4"), carrot_tir::target::Target::host().triple()).unwrap();
        let temp = crate::TempDir::new().unwrap();
        let hidden = temp.path.join("host-only.txt");
        fs::write(&hidden, "secret fixture").unwrap();
        let pkg = temp.path.join("pkg");
        fs::create_dir(&pkg).unwrap();
        let source = format!(
            r#"// swift-tools-version: 6.0
import PackageDescription
import Foundation
import Glibc
precondition(!FileManager.default.fileExists(atPath: {:?}))
let handle = Glibc.socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
precondition(handle == -1 && errno == EPERM)
let package = Package(name: "Fixture", products: [.library(name: "Fixture", targets: ["Fixture"])], targets: [.target(name: "Fixture")])
"#,
            hidden.to_str().unwrap()
        );
        fs::write(pkg.join("Package.swift"), source).unwrap();
        let manifest = swift.manifest(&pkg).unwrap();
        assert_eq!(manifest.get("name").as_str(), Some("Fixture"));
        assert_eq!(fs::read_to_string(hidden).unwrap(), "secret fixture");
    }
}
