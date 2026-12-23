//! Exercise the real front end, partition, two cache layers and linker, not just the slot format.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn program(value: i32, operator: &str) -> String {
    let mut s = String::new();
    for i in 0..16 {
        let rhs = if i == 0 { value } else { 10 + i };
        let op = if i == 0 { operator } else { "+" };
        s.push_str(&format!("fn leaf{i}(n: i32): i32 {{ let v = n {op} {rhs}\n v }}\n"));
    }
    s.push_str("fn main() {\n let n = ");
    s.push_str(&(0..16).map(|i| format!("leaf{i}(0)")).collect::<Vec<_>>().join(" + "));
    s.push_str("\n println(\"{n}\")\n}\n");
    s
}

fn build(dir: &Path, jobs: &str, expected: &str) -> String {
    let exe = dir.join(format!("probe{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
        .current_dir(dir)
        .env("CARROT_HOME", dir.join("home"))
        .env("CARROT_NO_LIBRARY_CODE", "1")
        .env("CARROT_UNIT_IR_CACHE", "1")
        .env("CARROT_TRACE_UNIT_IR", "1")
        .env("CARROT_CODEGEN_UNITS", "4")
        .env_remove("CARROT_WHOLE_MODULE")
        .env_remove("CARROT_NO_STD_CACHE")
        .args(["build", "-v", "--offline", "--backend=llvm", "-j", jobs, ".", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{log}");
    let out = Command::new(exe).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), expected);
    log.into_owned()
}

fn keys(root: &Path) -> Vec<String> {
    fn scan(dir: &Path, out: &mut Vec<String>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                scan(&p, out);
            } else if matches!(p.extension().and_then(|e| e.to_str()), Some("obj" | "o"))
                && let Some(n) = p.file_stem().and_then(|s| s.to_str())
                && n.len() == 64
            {
                out.push(format!("{n}:{}", carrot_sha256::hex(&fs::read(&p).unwrap())));
            }
        }
    }
    let mut out = Vec::new();
    scan(root, &mut out);
    out.sort();
    out
}

#[test]
fn edit_arithmetic_inside_a_local_reuses_unchanged_units_and_matches_fresh_objects() {
    let tmp = Fixture(std::env::temp_dir().join(format!("carrot-unit-ir-cli-{}", std::process::id())));
    fs::create_dir(&tmp.0).unwrap();
    fs::create_dir(tmp.0.join("src")).unwrap();
    fs::write(
        tmp.0.join("carrot.toml"),
        "[package]\nname=\"probe\"\nversion=\"0.1.0\"\nedition=\"2027\"\n[profile.dev]\ndebug-assertions=false\n",
    )
    .unwrap();
    let src = tmp.0.join("src/main.ct");
    // A cold std build has all of its type tables materialized. An installed/warm std
    // decodes only the needed rows; the cache intentionally invalidates across that change.
    fs::write(&src, program(20, "+")).unwrap();
    build(&tmp.0, "1", "290");
    fs::remove_dir_all(tmp.0.join("target")).unwrap();
    fs::write(&src, program(10, "+")).unwrap();
    let cold = build(&tmp.0, "1", "280");
    assert_eq!(cold.matches("unit-ir lower ").count(), 4, "{cold}");
    fs::write(&src, program(11, "-")).unwrap();
    let edited = build(&tmp.0, "4", "259");
    assert_eq!(edited.matches("unit-ir lower ").count(), 1, "{edited}");
    assert_eq!(edited.matches("unit-ir hit ").count(), 3, "{edited}");
    let target = tmp.0.join("target");
    let from_hit = keys(&target);
    fs::remove_dir_all(&target).unwrap();
    let fresh = build(&tmp.0, "1", "259");
    assert_eq!(fresh.matches("unit-ir lower ").count(), 4, "{fresh}");
    assert_eq!(from_hit.len(), 4);
    assert_eq!(from_hit, keys(&target), "fresh object keys and bytes must match");
}

#[test]
fn release_cold_shard_preserves_initialization_and_calls_at_a_different_level() {
    let dir = Fixture(std::env::temp_dir().join(format!("carrot-unit-tiers-{}", std::process::id())));
    fs::create_dir(&dir.0).unwrap();
    fs::create_dir(dir.0.join("src")).unwrap();
    fs::write(
        dir.0.join("carrot.toml"),
        "[package]\nname=\"tiers\"\nversion=\"0.1.0\"\nedition=\"2027\"\n[profile.release]\ncold-units=true\n",
    )
    .unwrap();
    fs::write(dir.0.join("src/main.ct"), "static mut VALUE: i32 = 31\nfn fail() { panic(\"bad input\") }\nfn inc(v: i32): i32 { v + 1 }\nfn main() {\n let v = unsafe { VALUE }\n if v == 0 { fail() }\n println(\"{}\", inc(v))\n}\n").unwrap();
    let exe = dir.0.join(format!("probe{}", std::env::consts::EXE_SUFFIX));
    let out = Command::new(env!("CARGO_BIN_EXE_carrot"))
        .current_dir(&dir.0)
        .env("CARROT_HOME", dir.0.join("home"))
        .env("CARROT_NO_LIBRARY_CODE", "1")
        .env("CARROT_CODEGEN_UNITS", "4")
        .env_remove("CARROT_WHOLE_MODULE")
        .args(["build", "-v", "--offline", "--release", "--backend=llvm", "-j", "1", ".", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{log}");
    assert!(log.contains("(-O2)") && log.contains("(-O1)"), "{log}");
    let out = Command::new(exe).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), "32");
}
