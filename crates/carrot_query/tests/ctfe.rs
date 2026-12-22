//! A saved pure evaluation is interchangeable with a fresh interpreter run (QL14).
use carrot_query::{Db, Options};
use carrot_tir::ExprKind;
use std::path::PathBuf;

const SOURCE: &str = r#"
fn scale(n: i32): i32 {
    let mut x: i32 = 0
    for _i in 0..n {
        x = x + 2
    }
    x
}
const BASE: i32 = 10
const TOTAL: i32 = scale(BASE)
fn spare(): i32 { 99 }
fn main() { const assert(TOTAL > 0) }
"#;

fn checked(db: &mut Db) -> (i128, Vec<usize>) {
    let a = db.analyze().unwrap();
    assert!(!a.diagnostics.has_errors(), "{}", a.diagnostics.render(db.sources()));
    let p = a.program.unwrap();
    let t = p.consts.iter().find(|c| c.name.ends_with("TOTAL")).unwrap();
    let ExprKind::Int(v) = t.value.kind else { panic!("unmaterialized TOTAL") };
    (v, p.evaluated.iter().map(|f| f.0).collect())
}

fn db(text: &str, path: Option<PathBuf>, steps: Option<u64>) -> Db {
    Db::from_files(&[("main.ct", text)], Options { keep_in: path, const_steps: steps, ..Options::default() }).unwrap()
}

#[test]
fn unchanged_scalar_and_its_reached_functions_replay_across_an_unrelated_body_edit() {
    let mut live = db(SOURCE, None, None);
    let initial = checked(&mut live);
    assert_eq!(initial.0, 20);
    assert!(!initial.1.is_empty());
    assert!(live.stats().const_stored > 0);
    live.set_file("main.ct", &SOURCE.replace("99", "1000"));
    assert_eq!(checked(&mut live), initial);
    assert!(live.stats().const_hits > 0);
    for (from, to, result) in [("+ 2", "+ 3", 30), ("= 10", "= 11", 22)] {
        let changed = SOURCE.replace(from, to);
        live.set_file("main.ct", &changed);
        assert_eq!(checked(&mut live), checked(&mut db(&changed, None, None)));
        assert_eq!(checked(&mut live).0, result);
    }
}

#[test]
fn disk_hits_preserve_budget_failures_and_recover_from_damage() {
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-disk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.ctincr");
    let run = |text, steps| db(text, Some(path.clone()), steps);
    let mut first = run(SOURCE, None);
    let expected = checked(&mut first);
    let mut warm = run(SOURCE, None);
    assert_eq!(checked(&mut warm), expected);
    assert!(warm.stats().const_hits > 0);

    let mut limited = run(SOURCE, Some(4));
    let a = limited.analyze().unwrap();
    let cached = a.diagnostics.render(limited.sources());
    assert!(cached.contains("E0225"), "{cached}");
    let mut fresh = db(SOURCE, None, Some(4));
    assert_eq!(cached, fresh.analyze().unwrap().diagnostics.render(fresh.sources()));
    assert_eq!(limited.stats().const_stored, 0);

    std::fs::write(&path, "truncated memo").unwrap();
    let mut recovered = run(SOURCE, None);
    assert_eq!(checked(&mut recovered), expected);
    assert_eq!(recovered.stats().const_hits, 0);
    assert!(recovered.stats().const_stored > 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_embedded_input_inside_a_called_helper_is_rehashed_even_without_a_source_edit() {
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-embed-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("carrot.toml"), "[package]\nname = \"app\"\n").unwrap();
    let src = SOURCE.replace("x = x + 2", "let data: [u8] = embed(\"weight.bin\")\n        x = x + data[0] as i32");
    std::fs::write(dir.join("src/main.ct"), src).unwrap();
    let payload = dir.join("src/weight.bin");
    std::fs::write(&payload, [2]).unwrap();
    let mut live = Db::open(&dir, Options::default()).unwrap();
    assert_eq!(checked(&mut live).0, 20);
    assert_eq!(checked(&mut live).0, 20);
    assert!(live.stats().const_hits > 0);
    std::fs::write(&payload, [4]).unwrap();
    assert_eq!(checked(&mut live).0, 40);
    std::fs::remove_dir_all(dir).unwrap();
}
