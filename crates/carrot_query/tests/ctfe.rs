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

#[test]
fn aggregate_outputs_and_reads_survive_disk_replay_but_not_changed_elements() {
    // PAIR is consumed by a separate expensive root. A cache that only validates the
    // dependency's name or shape would retain the wrong sum after just element 1 changes.
    let src = r#"
fn pair(weight: i32): [i32; 2] {
    let mut value: i32 = 0
    for _i in 0..50 { value = value + weight }
    [value, value + 1]
}
const PAIR: [i32; 2] = pair(2)
fn from_pair(): i32 {
    let mut sum: i32 = 0
    for _i in 0..50 { sum = sum + PAIR[1] }
    sum
}
const TOTAL: i32 = from_pair()
fn main() { const assert(TOTAL > 0) }
"#;
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-aggregate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cache = Some(dir.join("app.ctincr"));
    let mut first = db(src, cache.clone(), None);
    let initial = checked(&mut first);
    assert_eq!(initial.0, 5050);
    assert!(first.stats().const_stored >= 2, "{:?}", first.stats());
    let mut warm = db(src, cache.clone(), None);
    assert_eq!(checked(&mut warm), initial);
    assert!(warm.stats().const_hits >= 2, "{:?}", warm.stats());
    let edit = src.replace("[value, value + 1]", "[value, value + 2]");
    let mut changed = db(&edit, cache, None);
    let new = checked(&mut changed);
    assert_eq!(new.0, 5100);
    assert_eq!(new, checked(&mut db(&edit, None, None)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn editing_one_constant_retains_only_independent_pure_roots_across_processes() {
    // All four expensive roots run on a cold check. Changing A must invalidate both the
    // use of A and the use of its result; the unrelated branch still hits after restarting.
    let src = SOURCE.replace("const TOTAL: i32 = scale(BASE)", "const A: i32 = 3\nconst LEFT: i32 = scale(A * 10)\nconst RIGHT: i32 = scale(BASE * 4)\nconst TOTAL: i32 = scale(LEFT + RIGHT)");
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-partial-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cache = Some(dir.join("app.ctincr"));
    let mut first = db(&src, cache.clone(), None);
    assert_eq!(checked(&mut first).0, 280);
    // Keep source widths and declaration slots stable: only the value of A changed, not its name or type.
    let edit = src.replace("A: i32 = 3", "A: i32 = 5");
    let mut warm = db(&edit, cache, None);
    let value = checked(&mut warm);
    assert_eq!(value.0, 360);
    assert_eq!(value, checked(&mut db(&edit, None, None)));
    assert!(warm.stats().const_hits >= 1, "{:?}", warm.stats());
    assert!(warm.stats().const_stored >= 2, "{:?}", warm.stats());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_record_layout_never_inherits_a_size_computation_from_the_old_declarations() {
    let source = SOURCE
        .replace("const BASE: i32 = 10", "struct Record { field: i32 }\nconst BASE: i32 = 10")
        .replace("x = x + 2", "x = x + Record.size() as i32");
    let mut live = db(&source, None, None);
    assert_eq!(checked(&mut live).0, 40);
    let edit = source.replace("field: i32", "field: i64");
    live.set_file("main.ct", &edit);
    let new = checked(&mut live);
    assert_eq!(new.0, 80);
    assert_eq!(new, checked(&mut db(&edit, None, None)));
}

#[test]
fn a_costly_compile_time_condition_replays_but_a_changed_build_fact_selects_a_new_branch() {
    // Avoid the deliberate tiny-root threshold. Each read is of the same actually evaluated const,
    // not a call (which would turn this into an ordinary runtime `if`, CE4).
    let condition = ["FLAG == 1"; 24].join(" && ");
    let source = format!(
        "const FLAG: i32 = 1\nfn choose(): i32 {{ if {condition} {{ 101 }} else {{ 202 }} }}\nfn spare(): i32 {{ 9 }}\nfn main() {{}}\n"
    );
    let body = |db: &mut Db| {
        let a = db.analyze().unwrap();
        assert!(!a.diagnostics.has_errors(), "{}", a.diagnostics.render(db.sources()));
        let p = a.program.unwrap();
        let f = p.functions.iter().find(|f| f.name.ends_with(".choose")).unwrap();
        format!("{:?}", f.body)
    };
    let mut warm = db(&source, None, None);
    let yes = body(&mut warm);
    assert!(warm.stats().const_stored > 0);
    let edit = source.replace("{ 9 }", "{ 8 }");
    warm.set_file("main.ct", &edit);
    assert_eq!(body(&mut warm), yes);
    assert!(warm.stats().const_hits > 0);
    let changed = edit.replace("FLAG: i32 = 1", "FLAG: i32 = 0");
    warm.set_file("main.ct", &changed);
    let no = body(&mut warm);
    assert_ne!(no, yes, "the CE4 branch must change");
    assert_eq!(no, body(&mut db(&changed, None, None)));
}

/// Only TOTAL is evaluated as a root; its transitive reads of later declarations initialize
/// LEAF then MIDDLE. The second read of MIDDLE must not make it an external cache input.
const LAZY: &str = r#"
fn leaf(n: i32): i32 {
    let mut sum = 0
    for _i in 0..n { sum = sum + 2 }
    sum
}
fn middle(): i32 { LEAF + 3 }
fn total(): i32 { MIDDLE + MIDDLE }
const TOTAL: i32 = total()
const MIDDLE: i32 = middle()
const LEAF: i32 = leaf(100)
fn spare(): i32 { 99 }
fn main() { }
"#;

#[test]
fn forward_constant_graph_is_replayed_atomically_in_memory_and_on_disk() {
    fn values(db: &mut Db) -> ([i128; 3], Vec<usize>) {
        let a = db.analyze().unwrap();
        assert!(!a.diagnostics.has_errors(), "{}", a.diagnostics.render(db.sources()));
        let p = a.program.unwrap();
        let wanted = ["TOTAL", "MIDDLE", "LEAF"].map(|name| {
            let c = p.consts.iter().find(|c| c.name.ends_with(name)).unwrap();
            let ExprKind::Int(n) = c.value.kind else { panic!("failed to materialize {name}") };
            n
        });
        (wanted, p.evaluated.iter().map(|f| f.0).collect())
    }

    let dir = std::env::temp_dir().join(format!("carrot-ctfe-lazy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cache = Some(dir.join("app.ctincr"));
    let mut live = db(LAZY, cache.clone(), None);
    let initial = values(&mut live);
    assert_eq!(initial.0, [406, 203, 200]);
    assert!(initial.1.len() >= 3);
    assert!(live.stats().const_stored > 0, "{:?}", live.stats());
    for src in [LAZY.to_owned(), LAZY.replace("99", "1001")] {
        live.set_file("main.ct", &src);
        for mut warm in [None, Some(db(&src, cache.clone(), None))] {
            let d = warm.as_mut().unwrap_or(&mut live);
            assert_eq!(values(d), initial);
            assert!(d.stats().const_hits > 0, "{:?}", d.stats());
        }
    }

    for (from, to, expected) in [
        ("+ 2", "+ 1", [206, 103, 100]),
        ("leaf(100)", "leaf(20)", [86, 43, 40]),
        ("LEAF + 3", "LEAF + 8", [416, 208, 200]),
    ] {
        let src = LAZY.replace(from, to);
        live.set_file("main.ct", &src);
        let got = values(&mut live);
        assert_eq!(got.0, expected);
        assert_eq!(got, values(&mut db(&src, None, None)));
    }
    for (src, steps, diagnostic) in [
        (LAZY.replace("LEAF + 3", "LEAF / 0"), None, "E0222"),
        (LAZY.replace("LEAF + 3", "TOTAL + 3"), None, "E0009"),
        (LAZY.to_owned(), Some(20), "E0225"),
    ] {
        let mut warm = db(&src, cache.clone(), steps);
        let got = warm.analyze().unwrap().diagnostics.render(warm.sources());
        let mut fresh = db(&src, None, steps);
        assert_eq!(got, fresh.analyze().unwrap().diagnostics.render(fresh.sources()));
        assert!(got.contains(diagnostic), "{got}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn changing_only_a_closed_over_computation_invalidates_its_root_and_preserves_diagnostics() {
    let src = r#"
fn work(): i32 {
    let base = 5
    let mut sum = 0
    let mut add = || { sum = sum + base }
    for _i in 0..100 { add() }
    sum
}
const TOTAL: i32 = work()
fn main() {}
"#;
    let mut live = db(src, None, None);
    assert_eq!(checked(&mut live).0, 500);
    assert!(live.stats().const_stored > 0, "{:?}", live.stats());
    assert_eq!(checked(&mut live).0, 500);
    assert!(live.stats().const_hits > 0, "{:?}", live.stats());
    let change = src.replace("+ base", "- base");
    live.set_file("main.ct", &change);
    let got = checked(&mut live);
    assert_eq!(got.0, -500);
    assert_eq!(got, checked(&mut db(&change, None, None)));
    let panic = src.replace("+ base", "+ base / 0");
    live.set_file("main.ct", &panic);
    let got = live.analyze().unwrap().diagnostics.render(live.sources());
    assert!(got.contains("E0222"), "{got}");
    let mut fresh = db(&panic, None, None);
    assert_eq!(got, fresh.analyze().unwrap().diagnostics.render(fresh.sources()));
}

#[test]
fn an_already_initialized_input_is_not_the_same_as_a_pending_one_under_a_step_budget() {
    // At 600 steps, each accumulate() finishes on its own. TOTAL cannot also initialize
    // LEAF within this budget. Only the unrelated prime() body changes, never LEAF's value.
    let preloaded = r#"
fn accumulate(): i32 {
    let mut n = 0
    for _i in 0..100 { n = n + 1 }
    n
}
fn prime(): i32 { LEAF }
const FIRST: i32 = prime()
const TOTAL: i32 = LEAF + accumulate()
const LEAF: i32 = accumulate()
fn main() {}
"#;
    let pending = preloaded.replace("fn prime(): i32 { LEAF }", "fn prime(): i32 { 0 }");
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-step-state-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cache = Some(dir.join("app.ctincr"));
    let mut live = db(preloaded, cache.clone(), Some(600));
    assert_eq!(checked(&mut live).0, 200);
    assert_eq!(checked(&mut live).0, 200);
    assert!(live.stats().const_hits >= 2, "{:?}", live.stats());
    let mut fresh = db(&pending, None, Some(600));
    let expected = fresh.analyze().unwrap().diagnostics.render(fresh.sources());
    let line = pending.lines().position(|l| l.starts_with("const TOTAL")).unwrap() + 1;
    assert!(expected.contains(&format!("main.ct:{line}:7: error[E0225]")), "{expected}");
    // Create both readers before editing so they consult a preloaded receipt.
    let disk = db(&pending, cache, Some(600));
    live.set_file("main.ct", &pending);
    for mut d in [live, disk] {
        assert_eq!(d.analyze().unwrap().diagnostics.render(d.sources()), expected);
        // Failing with this input does not poison the restored source, nor cache a false success.
        d.set_file("main.ct", preloaded);
        assert_eq!(checked(&mut d).0, 200);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn replacing_a_case_list_updates_both_its_compile_time_data_and_generated_tests() {
    let dir = std::env::temp_dir().join(format!("carrot-ctfe-case-list-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("carrot.toml"), "[package]\nname = \"app\"\n").unwrap();
    std::fs::write(
        dir.join("src/main.ct"),
        r#"
fn fingerprint(): i32 {
    let bytes: [u8] = embed("cases.json")
    let mut total: i32 = 0
    for i in 0..bytes.len() { total = total + bytes[i] as i32 }
    total
}
const TOTAL: i32 = fingerprint()
#[cases_from("cases.json")]
test "from json" (n: i32) { assert(n < TOTAL)? }
"#,
    )
    .unwrap();
    let cases = dir.join("src/cases.json");
    let checkpoint = dir.join("app.ctincr");
    let open = |keep_in| {
        Db::open(&dir, Options { mode: carrot_query::EntryMode::Test, keep_in, ..Options::default() }).unwrap()
    };
    let get = |db: &mut Db| {
        let a = db.analyze().unwrap();
        assert!(!a.diagnostics.has_errors(), "{}", a.diagnostics.render(db.sources()));
        let p = a.program.unwrap();
        let c = p.consts.iter().find(|c| c.name.ends_with("TOTAL")).unwrap();
        let ExprKind::Int(sum) = c.value.kind else { panic!("no checksum") };
        (sum, p.tests.len())
    };
    let mut live = None;
    for (json, count) in [("[[1],[2]]", 2), ("[[2],[3]]", 2), ("[[0],[4],[5]]", 3)] {
        std::fs::write(&cases, json).unwrap();
        let want = (json.bytes().map(i128::from).sum(), count);
        let mut disk = open(Some(checkpoint.clone()));
        let resident = live.get_or_insert_with(|| open(None));
        assert_eq!(get(&mut open(None)), want);
        assert_eq!(get(resident), want);
        assert_eq!(get(&mut disk), want);
        let mut warm = open(Some(checkpoint.clone()));
        assert_eq!(get(&mut warm), want);
        assert!(warm.stats().const_hits > 0, "{:?}", warm.stats());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_retention_budget_executes_without_collecting_or_replaying_ctfe_receipts() {
    let mut live = db(LAZY, None, None);
    let expected = checked(&mut live);
    assert!(live.stats().const_stored > 0);
    live.set_budget(carrot_query::Budget { bodies: 0 });
    assert_eq!(checked(&mut live), expected);
    assert_eq!((live.stats().const_hits, live.stats().const_misses, live.stats().const_stored), (0, 0, 0));
    // No old receipts appear when the budget is restored; only this new run can populate them.
    live.set_budget(carrot_query::Budget::default());
    assert_eq!(checked(&mut live), expected);
    assert_eq!(live.stats().const_hits, 0);
    assert!(live.stats().const_stored > 0);
    assert_eq!(checked(&mut live), expected);
    assert!(live.stats().const_hits > 0);
}
