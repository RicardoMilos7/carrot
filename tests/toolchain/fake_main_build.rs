// The stand-in for the source build of a `main` toolchain in carrot_test_driver check_toolchain. It receives
// `<source> <out> <version> <target> <revision>` and copies the prepared fixture release `v<version>` from
// `FAKE_MAIN_RELEASES` into `<out>/v<version>`, like a real build's local distribution root. `FAKE_MAIN_FAIL`
// makes it exit non-zero, to check that a failed update leaves the previous toolchain alone.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn main() {
    if env::var("FAKE_MAIN_FAIL").is_ok_and(|value| !value.is_empty()) {
        eprintln!("fake main builder: forced failure");
        process::exit(1);
    }
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 5 {
        eprintln!("fake main builder: expected <source> <out> <version> <target> <revision>");
        process::exit(2);
    }
    let out = PathBuf::from(&args[1]);
    let version = &args[2];
    let target = &args[3];
    let roots = env::var("FAKE_MAIN_RELEASES").unwrap_or_default();
    let from = PathBuf::from(roots).join(format!("v{version}"));
    let to = out.join(format!("v{version}"));
    if let Err(error) = copy_dir(&from, &to) {
        eprintln!("fake main builder: cannot copy {} to {}: {error}", from.display(), to.display());
        process::exit(3);
    }
    let sums = to.join("SHA256SUMS");
    let target_sums = to.join(format!("SHA256SUMS.{target}"));
    if sums.is_file() && !target_sums.exists() {
        if let Err(error) = fs::copy(&sums, &target_sums) {
            eprintln!("fake main builder: cannot write {}: {error}", target_sums.display());
            process::exit(3);
        }
    }
}
