//! SDK layout checks belong to the ABI the bindings describe. Exercise the exact loaded packages
//! in code-generating CTFE mode without needing a cross linker or a running Apple/Windows host.
use carrot_diag::Severity;
use carrot_query::{Db, Options};
use carrot_tir::target::{self, Target};
use std::path::Path;
use std::process::Command;

fn errors(mut db: Db) -> Vec<(&'static str, String, String, u32)> {
    let a = db.analyze().unwrap();
    a.diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            let f = db.sources().get(d.span.file);
            (d.code.0, d.message.clone(), f.path.clone(), f.line_col(d.span.lo).0)
        })
        .collect()
}

#[test]
fn target_abi_guards_do_not_hide_either_reachable_native_services_or_real_layout_errors() {
    // Official package lookup is process-wide. Set it *before* starting the test child instead
    // of mutating the parent process environment while the harness may have other threads.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if std::env::var_os("CARROT_TEST_BINDING_GUARD_CHILD").is_none() {
        let result = Command::new(std::env::current_exe().unwrap())
            .env("CARROT_TEST_BINDING_GUARD_CHILD", "1")
            .env("CARROT_PACKAGES", root.join("packages"))
            .args([
                "--exact",
                "target_abi_guards_do_not_hide_either_reachable_native_services_or_real_layout_errors",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let opts = Options { every_const: true, ..Options::default() };
    let fixture = root.join("tests/wasm/refusals/memory_map.ct");
    for triple in ["wasm32-wasi", "wasm32-browser"] {
        target::set(Some(Target::parse(triple).unwrap()));
        let found = errors(Db::open(&fixture, opts.clone()).unwrap());
        assert!(
            matches!(found.as_slice(), [("E0313", _, path, 4)] if path.ends_with("memory_map.ct")),
            "{triple}: {found:?}"
        );
        let spoof = include_str!("../../../tests/wasm/refusals/user_layout_assertion.ct");
        let found = errors(Db::from_files(&[("main.ct", spoof)], opts.clone()).unwrap());
        assert!(
            matches!(found.as_slice(), [("E0222", msg, _, _)] if msg.contains("must have size 8")),
            "{triple}: {found:?}"
        );
    }
    // A changed SDK declaration must still be rejected under the native Windows or Apple target,
    // including iOS (which shares the Core Audio record ABI). Only the deliberately altered check fails.
    for (triple, src, guard, name) in [
        (
            "x86_64-pc-windows-msvc",
            include_str!("../../../packages/windows/src/memory.ct"),
            "SYSTEM_INFO.size() == 48",
            "SYSTEM_INFO_SIZE_CHECK",
        ),
        (
            "aarch64-apple-darwin",
            include_str!("../../../packages/macos/src/coreaudio.ct"),
            "AudioBuffer.size() == 16",
            "AUDIO_BUFFER_SIZE_CHECK",
        ),
        (
            "aarch64-apple-ios",
            include_str!("../../../packages/macos/src/coreaudio.ct"),
            "AudioBuffer.size() == 16",
            "AUDIO_BUFFER_SIZE_CHECK",
        ),
    ] {
        target::set(Some(Target::parse(triple).unwrap()));
        let corrupted = format!(
            "{}\nfn main() {{}}\n",
            src.replace(guard, &format!("{} == 5", guard.split(" == ").next().unwrap()))
        );
        assert_ne!(corrupted.trim_end_matches("\nfn main() {}\n"), src);
        let found = errors(Db::from_files(&[("main.ct", &corrupted)], opts.clone()).unwrap());
        assert!(matches!(found.as_slice(), [("E0222", msg, _, _)] if msg.contains(name)), "{triple}: {found:?}");
    }
}
