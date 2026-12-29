//! `carrot build` of a shared library: its statics belong to it (`spec/globals.md`, GL2), and builds that run at once
//! do not disturb each other (`spec/library.md`, LB3).

use std::path::PathBuf;
use std::process::{Command, Output};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("carrot-shared-library-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("counter/src")).expect("create a temporary directory");
        let dir = TempDir(path);
        dir.write(
            "counter/carrot.toml",
            "[package]\nname = \"counter\"\nversion = \"0.1.0\"\n\n[lib]\nkind = \"shared\"\n",
        );
        dir.write("counter/src/lib.ct", COUNTER);
        dir
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.0.join(path), text).expect("write a file");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
        command.args(args).current_dir(&self.0).env("CARROT_HOME", self.0.join("home"));
        command
    }

    fn carrot(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run carrot")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// A simple counter needs no thread-local variables in its image. A thread-local allocator cache
// forces a Darwin loader to retain state and can leave process/thread callbacks after the library
// is closed. Check the actual linked Mach-O, not only pre-archive LLVM IR.
fn assert_unloadable_counter(path: &std::path::Path) {
    if cfg!(target_os = "macos") {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[..4], &[0xcf, 0xfa, 0xed, 0xfe], "expected 64-bit Mach-O");
        const MH_HAS_TLV_DESCRIPTORS: u32 = 0x0080_0000;
        let flags = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
        assert_eq!(flags & MH_HAS_TLV_DESCRIPTORS, 0, "counter retained the executable's TLS heap cache");
    }
}

fn log(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

const COUNTER: &str = "\
use std.atomic.AtomicI32

static COUNT: AtomicI32 = AtomicI32.new(40)

c fn bump(): i32 {
    let mut scratch = List<i32>.new()
    scratch.push(COUNT.fetch_add(1) + 1)
    scratch[0]
}
";

const HOST: &str = "\
use std.dylib.Library

fn main(): Result<()> {
    for _ in 0..3 {
        let library = Library.open(\"PATH\")?
        unsafe {
            let bump = library.symbol(\"bump\")? as c fn(): i32
            print(\"{bump()} {bump()};\")
        }
    }
    Result.Ok(())
}
";

/// Issue #2154: the cell of a static atomic is data of the library, so an unload takes it away. No heap cell is left
/// behind, which the IR shows, and each load starts from the declared value.
#[test]
fn a_static_atomic_lives_in_the_library() {
    let dir = TempDir::new("atomic");
    let out = dir.carrot(&["build", "counter", "-o", "counter.lib-under-test", "--emit", "llvm-ir"]);
    assert!(out.status.success(), "{}", log(&out));
    let ir = std::fs::read_dir(dir.0.join("counter/target/carrot/debug/bin"))
        .expect("list the directory")
        .map(|entry| entry.expect("read an entry").path())
        .find(|path| path.extension().is_some_and(|extension| extension == "ll"))
        .expect("the IR beside the staged library");
    let ir = std::fs::read_to_string(ir).expect("read the IR");
    assert!(ir.contains("@carrot.static_cell = internal global i32 0, align 8"), "{ir}");
    assert!(ir.contains("store ptr @carrot.static_cell, ptr @"), "{ir}");

    let library = dir.0.join("counter.lib-under-test");
    assert_unloadable_counter(&library);
    dir.write("host.ct", &HOST.replace("PATH", &library.display().to_string().replace('\\', "/")));
    let out = dir.carrot(&["run", "host.ct"]);
    assert!(out.status.success(), "{}", log(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "41 42;41 42;41 42;");
}

/// A changed export links the same dependency archive, including its access to static storage.
#[test]
fn shared_library_reuses_dependency_code_after_an_edit() {
    let dir = TempDir::new("archives");
    std::fs::create_dir_all(dir.0.join("dep/src")).unwrap();
    dir.write("dep/carrot.toml", "[package]\nname = \"dep\"\nversion = \"0.1.0\"\n");
    dir.write("dep/src/lib.ct", &COUNTER.replace("c fn bump", "fn bump"));
    dir.write(
        "counter/carrot.toml",
        "[package]\nname = \"counter\"\nversion = \"0.1.0\"\n[lib]\nkind = \"shared\"\n[dependencies]\ndep = { path = \"../dep\" }\n",
    );
    // Populate the ordinary executable archive first. It must not be used by the shared image.
    dir.write(
        "prime.ct",
        "fn main() {\n    let mut values = List<i32>.new()\n    values.push(42)\n    println(\"{}\", values[0])\n}\n",
    );
    let prime = dir.carrot(&["run", "prime.ct", "--backend", "llvm"]);
    assert!(prime.status.success(), "{}", log(&prime));
    assert_eq!(String::from_utf8_lossy(&prime.stdout), "42\n");
    let library = dir.0.join("counter.out").display().to_string().replace('\\', "/");
    dir.write("host.ct", &HOST.replace("PATH", &library));
    for (add, expected) in [(0, "41 42;41 42;41 42;"), (1, "42 43;42 43;42 43;")] {
        dir.write("counter/src/lib.ct", &format!("priv use dep\nc fn bump(): i32 {{ dep.bump() + {add} }}\n"));
        let out = dir.carrot(&["build", "-v", "counter", "-o", "counter.out"]);
        assert!(out.status.success(), "{}", log(&out));
        assert_eq!(log(&out).contains("phase library code `dep`:"), add == 0, "{}", log(&out));
        assert_unloadable_counter(&dir.0.join("counter.out"));
        let out = dir.carrot(&["run", "host.ct"]);
        assert!(out.status.success(), "{}", log(&out));
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    }
}

/// Issue #2159: each build stages the library in the target directory under the same name.
#[test]
fn builds_of_one_library_at_once_all_write_it() {
    let dir = TempDir::new("race");
    let names: Vec<String> = (0..6).map(|i| format!("counter-{i}.out")).collect();
    let builds: Vec<_> = names
        .iter()
        .map(|name| {
            let mut command = dir.command(&["build", "counter", "-o", name]);
            command.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
            command.spawn().expect("start carrot")
        })
        .collect();
    for (build, name) in builds.into_iter().zip(&names) {
        let out = build.wait_with_output().expect("wait for carrot");
        assert!(out.status.success(), "{name}: {}", log(&out));
        assert_unloadable_counter(&dir.0.join(name));
        let library = dir.0.join(name).display().to_string().replace('\\', "/");
        dir.write("host.ct", &HOST.replace("PATH", &library));
        let out = dir.carrot(&["run", "host.ct"]);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "41 42;41 42;41 42;", "{name}: {}", log(&out));
    }
}
