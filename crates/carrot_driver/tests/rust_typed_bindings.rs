//! Exercise the real [rust.crates] driver, rustdoc, generated static library and native Carrot program.
//! The Rust crate has no dependencies, and the temp project owns every Cargo/Carrot build artifact.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Project {
    fn carrot(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_carrot"))
            .args(args)
            .current_dir(&self.0)
            .env("CARROT_HOME", self.0.join("home"))
            .env("CARGO_NET_OFFLINE", "true")
            .output()
            .expect("run the Carrot compiler")
    }
}

#[test]
fn rust_typed_values_roundtrip_in_native_carrot_and_reject_duplicate_ownership() {
    let dir = Project(std::env::temp_dir().join(format!("carrot-rust-value-test-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    fs::create_dir(dir.0.join("src")).unwrap();
    fs::create_dir_all(dir.0.join("fixture/src")).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/rust");
    for file in ["Cargo.toml", "src/lib.rs"] {
        fs::copy(source.join("typed_values").join(file), dir.0.join("fixture").join(file)).unwrap();
    }
    fs::copy(source.join("typed_values_program.ct"), dir.0.join("src/main.ct")).unwrap();
    fs::write(
        dir.0.join("carrot.toml"),
        "[package]\nname=\"rust_typed_test\"\nversion=\"0.1.0\"\nedition=\"2027\"\n[rust]\ntoolchain=\"1.100.0\"\n[rust.crates]\ntyped_values={path=\"fixture\"}\n",
    )
    .unwrap();
    for args in [vec!["run", "."], vec!["run", ".", "--release"]] {
        let output = dir.carrot(&args);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "typed Rust values: PASS");
    }
    for (body, reason) in [
        ("let t = Ticket.new(7)\nlet n = t.consume()\nprintln(t.id())", "moved"),
        ("let t = Ticket.new(7)\nlet copy = TicketOwned { ptr: t.ptr }\nprintln(copy.id())", "unsafe"),
    ] {
        fs::write(
            dir.0.join("src/main.ct"),
            format!("use typed_values.{{Ticket, TicketOwned}}\nfn main() {{\n{body}\n}}\n"),
        )
        .unwrap();
        let out = dir.carrot(&["build", "."]);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && error.contains(reason), "expected rejection mentioning {reason}: {error}");
    }
}
