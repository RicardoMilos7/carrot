//! Several `carrot build` processes under one pool of job slots (`spec/build-tool.md`, BT15, issue #2112): together
//! they never use more slots than the pool has.

use std::path::{Path, PathBuf};
use std::process::Command;

const SLOTS: usize = 3;
const BUILDS: usize = 6;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Temp {
        let path = std::env::temp_dir().join(format!("carrot-job-pool-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Temp(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program with enough functions to be split into several code generation units.
fn source(build: usize) -> String {
    let mut text = String::new();
    for i in 0..400 {
        text.push_str(&format!("fn f{i}(x: i32): i32 {{\n    let y = x % {}\n    y + {i}\n}}\n\n", i + 2));
    }
    text.push_str("fn main() {\n    let mut sum = 0\n");
    (0..400).for_each(|i| text.push_str(&format!("    sum = sum + f{i}({build})\n")));
    text.push_str("    println(\"{}\", sum)\n}\n");
    text
}

fn build(dir: &Path, number: usize, trace: &Path) {
    let file = dir.join(format!("p{number}.ct"));
    std::fs::write(&file, source(number)).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_carrot"));
    command.arg("build").arg(&file).arg("-o").arg(dir.join(format!("p{number}.out"))).args(["-j", "8"]);
    command.env("CARROT_HOME", dir.join("home")).env("CARROT_JOBS_TRACE", trace);
    carrot_jobs::pass_to(&mut command);
    let output = command.output().unwrap();
    assert!(output.status.success(), "build {number}: {}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn builds_under_one_pool_never_use_more_than_its_slots() {
    let temp = Temp::new();
    let trace = temp.0.join("trace");
    carrot_jobs::start(SLOTS);
    std::thread::scope(|scope| {
        for number in 0..BUILDS {
            let (dir, trace) = (&temp.0, &trace);
            scope.spawn(move || {
                // The slot of the thread that starts a build is the build's implicit one.
                let _slot = carrot_jobs::worker();
                build(dir, number, trace);
            });
        }
    });
    carrot_jobs::finish();

    // One line `<nanoseconds> <change>` for each slot taken and given back.
    let trace = std::fs::read_to_string(&trace).unwrap();
    let mut changes: Vec<(u128, i64)> = trace
        .lines()
        .map(|line| {
            let (time, change) = line.split_once(' ').unwrap();
            (time.parse().unwrap(), change.parse().unwrap())
        })
        .collect();
    changes.sort();
    let (mut used, mut most) = (0, 0);
    for (_, change) in changes {
        used += change;
        most = most.max(used);
    }
    assert_eq!(used, 0, "every slot was given back");
    assert!(most <= SLOTS as i64, "{most} slots of {SLOTS} were used at once");
    assert!(most > 1, "the builds ran one after the other");
}
