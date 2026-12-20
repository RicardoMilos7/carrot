use carrot_rustgen::{Instantiation, Options, Output, generate_instantiated};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output as Process};
use std::sync::atomic::{AtomicU64, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Temp {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rustgen-concrete-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Temp(dir)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cargo_tool(dir: &Path, name: &str) -> Command {
    let mut command = Command::new(name);
    command.current_dir(dir);
    command
}

fn assert_ok(result: Process) {
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

fn fixture(dir: &Path, source: &str) -> String {
    fs::write(dir.join("fixture.rs"), source).unwrap();
    assert_ok(
        cargo_tool(dir, "rustc")
            .args(["--crate-name", "fixture", "--edition", "2024", "--crate-type=rlib", "fixture.rs"])
            .output()
            .unwrap(),
    );
    assert_ok(
        cargo_tool(dir, "rustdoc")
            .args([
                "--crate-name",
                "fixture",
                "--edition",
                "2024",
                "-Z",
                "unstable-options",
                "--output-format",
                "json",
                "fixture.rs",
            ])
            .env("RUSTC_BOOTSTRAP", "1")
            .output()
            .unwrap(),
    );
    fs::read_to_string(dir.join("doc/fixture.json")).unwrap()
}

fn generated(json: &str, specs: &[&str]) -> Result<Output, String> {
    let specs = specs.iter().map(|s| Instantiation::parse(s).unwrap()).collect::<Vec<_>>();
    generate_instantiated(
        json,
        &Options { dependency_path: ".".into(), package: "fixture".into(), toolchain: "1.100.0".into() },
        &specs,
    )
}

fn compile(dir: &Path, shim: &Output, assertion: &str) -> Process {
    fs::write(dir.join("generated.rs"), format!("{}\nfn main() {{ {assertion} }}\n", shim.shim_source)).unwrap();
    cargo_tool(dir, "rustc")
        .args(["--edition", "2024", "generated.rs", "--extern", "fixture=libfixture.rlib"])
        .output()
        .unwrap()
}

#[test]
fn rustc_checks_real_type_and_const_monomorphizations() {
    let temp = Temp::new();
    let json = fixture(
        &temp.0,
        r#"
        #[repr(C)]
        pub struct Pair { pub x: i32, pub y: i32 }
        pub mod numbers {
            /// Add values with the selected Rust Add implementation.
            pub fn add<T: core::ops::Add<Output = T>>(a: T, b: T) -> T { a + b }
            pub fn scaled<T: Into<i32>, const N: u32>(a: T) -> i32 { a.into() * N as i32 }
        }
        pub fn identity<T>(value: T) -> T { value }
        "#,
    );
    let shim = generated(
        &json,
        &[
            "add_f64 = numbers::add::<f64>",
            "add_i32 = numbers::add::<i32>",
            "three_i16 = numbers::scaled::<i16,3>",
            "same_pair = identity::<Pair>",
        ],
    )
    .unwrap();
    assert!(shim.module.contains("fn fixture_add_i32(a: i32, b: i32): i32"));
    assert!(shim.module.contains("/// Add values with the selected Rust Add implementation."));
    assert!(shim.origins.iter().any(|(symbol, _)| symbol == "fixture_add_i32"));
    assert_ok(compile(
        &temp.0,
        &shim,
        r#"
        assert_eq!(fixture_add_i32(20, 22), 42);
        assert_eq!(fixture_add_f64(0.5, 1.25), 1.75);
        assert_eq!(fixture_three_i16(14), 42);
        let mut original = ::fixture::Pair { x: 19, y: 23 };
        let mut result = ::core::mem::MaybeUninit::<::fixture::Pair>::uninit();
        fixture_same_pair(&mut original, result.as_mut_ptr());
        let result = unsafe { result.assume_init() };
        assert_eq!(result.x + result.y, 42);
    "#,
    ));
    assert_ok(Command::new(temp.0.join(format!("generated{}", std::env::consts::EXE_SUFFIX))).output().unwrap());

    assert!(generated(&json, &["wrong = numbers::scaled::<i16>"]).err().unwrap().contains("expected 2"));
    assert!(generated(&json, &["unknown = private::<i32>"]).err().unwrap().contains("no public Rust function"));
    let incompatible = generated(&json, &["add_bool = numbers::add::<bool>"]).unwrap();
    let rustc = compile(&temp.0, &incompatible, "");
    assert!(!rustc.status.success());
    assert!(String::from_utf8_lossy(&rustc.stderr).contains("cannot add `bool` to `bool`"));
}
