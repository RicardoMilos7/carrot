//! The planner must not cool a shared callee, an escaped closure or a C export. Exercise the
//! project CLI, both sides of the ABI boundary, the report and the executable, not just the hash.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Work(PathBuf);
impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const SOURCE: &str = r#"static mut INPUT: i32 = 7
fn shared(x: i32): i32 { x * 2 }
fn formatting_leaf(x: i32): i32 { shared(x) + 10 }
fn diagnostic_helper(x: i32): i32 { formatting_leaf(x) + 1 }
fn later_callback(x: i32): i32 { x + 3 }
c fn via_foreign_api(x: i32): i32 { x + 4 }
fn failure(x: i32) {
    let cb = |arg: i32| later_callback(arg)
    let detail = diagnostic_helper(x) + cb(x) + via_foreign_api(x)
    panic("invalid {detail}")
}
fn misleading_cold_name(x: i32): i32 {
    if x < 0 { return x }
    if x == 0 { panic("zero") }
    shared(x)
}
fn main() {
    let x = unsafe { INPUT }
    if x < 0 { failure(x) }
    println("{}", misleading_cold_name(x))
}
"#;

fn build(dir: &Path, jobs: &str) -> (BTreeMap<String, (usize, String)>, String) {
    let exe = dir.join(format!("tier-demo{}", std::env::consts::EXE_SUFFIX));
    let report = dir.join("timings.json");
    let result = Command::new(env!("CARGO_BIN_EXE_carrot"))
        .current_dir(dir)
        .env("CARROT_HOME", dir.join("home"))
        .env("CARROT_NO_LIBRARY_CODE", "1")
        .env("CARROT_TRACE_UNIT_TIERS", "1")
        .env("CARROT_CODEGEN_UNITS", "4")
        .env_remove("CARROT_WHOLE_MODULE")
        .args(["build", "--backend=llvm", "--offline", "--release", "--timings=json", "--timings-out"])
        .arg(&report)
        .args(["-j", jobs, ".", "-o"])
        .arg(&exe)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{stderr}");
    let run = Command::new(exe).output().unwrap();
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim_end(), "14");
    let entries = stderr
        .lines()
        .filter_map(|s| s.strip_prefix("unit-tier "))
        .map(|line| {
            let mut words = line.split_whitespace();
            let number = words.next().unwrap().parse().unwrap();
            let level = words.next().unwrap().to_owned();
            (words.next().unwrap().to_string(), (number, level))
        })
        .collect();
    (entries, fs::read_to_string(report).unwrap())
}

#[test]
fn one_shot_dependencies_do_not_cool_shared_or_indirect_hot_code() {
    let work = Work(std::env::temp_dir().join(format!("carrot-cold-deps-{}", std::process::id())));
    fs::create_dir_all(work.0.join("src")).unwrap();
    fs::write(
        work.0.join("carrot.toml"),
        "[package]\nname=\"tiers\"\nversion=\"0.1.0\"\nedition=\"2027\"\n[profile.release]\ncold-units=true\n",
    )
    .unwrap();
    fs::write(work.0.join("src/main.ct"), SOURCE).unwrap();
    let (a, timing) = build(&work.0, "1");
    for (name, expected) in [
        ("formatting_leaf", "-O1"),
        ("diagnostic_helper", "-O1"),
        ("failure", "-O1"),
        ("shared", "-O2"),
        ("later_callback", "-O2"),
        ("via_foreign_api", "-O2"),
        ("misleading_cold_name", "-O2"),
        ("main", "-O2"),
    ] {
        let (unit, tier) = a
            .iter()
            .find(|(k, _)| k.rsplit('.').next() == Some(name))
            .unwrap_or_else(|| panic!("missing {name}: {a:?}"))
            .1;
        assert_eq!(tier, expected, "{name}");
        let entry = timing.split(&format!("\"index\":{unit},\"total\":")).nth(1).unwrap().split('}').next().unwrap();
        assert!(entry.contains(&format!("\"opt_level\":\"{}\"", &expected[2..])), "{name}: {entry}");
    }
    // Force real work rather than the package's final executable hit while retaining the same toolchain.
    fs::remove_dir_all(work.0.join("target")).unwrap();
    let (b, _) = build(&work.0, "4");
    assert_eq!(a, b, "worker count must not change actual symbol owners or opt tiers");
}
