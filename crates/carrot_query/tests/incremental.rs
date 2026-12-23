//! What an edit makes the database redo (`spec/query.md`, QL5): counters for parsing and for checking bodies.

mod common;

use carrot_query::Db;
use common::*;

#[test]
fn the_first_analysis_checks_everything_and_reports_nothing() {
    let mut db = open();
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    assert!(analysis.program.is_some());
    let user = checked(&db);
    for name in ["main.main", "math.add", "math.mul", "main.total_area", "main.scaled", "report.describe"] {
        assert!(user.iter().any(|n| n == name), "`{name}` was not checked: {user:?}");
    }
    // The bodies of `std` come checked, from its library (`spec/ctlib.md`, CL11).
    assert_eq!(db.stats().bodies_checked.len(), user.len(), "{:?}", db.stats().bodies_checked);
}

#[test]
fn an_analysis_with_no_edit_checks_and_parses_nothing() {
    let mut db = open();
    db.analyze().unwrap();
    db.analyze().unwrap();
    assert!(db.stats().bodies_checked.is_empty(), "{:?}", db.stats().bodies_checked);
    assert!(db.stats().files_parsed.is_empty());
    assert!(db.stats().bodies_reparsed.is_empty());
    assert!(db.stats().bodies_reused > 10, "{}", db.stats().bodies_reused);
}

#[test]
fn editing_a_function_body_rechecks_only_that_function() {
    let mut db = open();
    db.analyze().unwrap();
    // `add` is called by `total_area` in another file; its signature is unchanged, so only its body is redone.
    db.set_file("math.ct", &replace(MATH, "a + b", "a + b + 0"));
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    assert_eq!(checked(&db), ["math.add"]);
    // The file was updated by reparsing the body, not parsed again.
    assert!(db.stats().files_parsed.is_empty(), "{:?}", db.stats().files_parsed);
    assert_eq!(db.stats().bodies_reparsed, ["math.ct"]);
}

#[test]
fn a_body_edit_moves_the_functions_after_it_without_checking_them() {
    let mut db = open();
    db.analyze().unwrap();
    // A longer body, with extra lines: `mul` comes after `add` in the file and its position changes.
    db.set_file("math.ct", &replace(MATH, "a + b", "let sum = a + b\n    let again = sum + 0\n    again"));
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    assert_eq!(checked(&db), ["math.add"]);
}

#[test]
fn a_new_error_in_a_body_is_reported_at_its_new_position_and_only_then() {
    let mut db = open();
    db.analyze().unwrap();
    db.set_file("math.ct", &replace(MATH, "a * b", "\n\n    a * \"two\""));
    let analysis = db.analyze().unwrap();
    assert_eq!(checked(&db), ["math.mul"]);
    let text = render(&db, &analysis);
    assert!(text.contains("math.ct:8:9: error[E0003]"), "{text}");
    // Fixing it brings the diagnostics back to none, again checking only that body.
    db.set_file("math.ct", MATH);
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    assert_eq!(checked(&db), ["math.mul"]);
}

#[test]
fn a_diagnostic_in_an_untouched_function_follows_it_when_an_earlier_body_changes() {
    // `mul` has an error; editing `add` above it moves `mul` but does not change it, so its cached diagnostic
    // must move with it.
    let broken = replace(MATH, "a * b", "a * \"two\"");
    let mut db = Db::from_files(
        &[("main.ct", MAIN), ("math.ct", &broken), ("geometry/shapes.ct", SHAPES), ("report.ct", REPORT)],
        Default::default(),
    )
    .unwrap();
    let first = db.analyze().unwrap();
    assert!(render(&db, &first).contains("math.ct:6:9: error[E0003]"), "{}", render(&db, &first));
    db.set_file("math.ct", &replace(&broken, "a + b", "a + b\n"));
    let second = db.analyze().unwrap();
    assert_eq!(checked(&db), ["math.add"]);
    assert!(render(&db, &second).contains("math.ct:7:9: error[E0003]"), "{}", render(&db, &second));
}

#[test]
fn editing_a_signature_rechecks_its_callers() {
    let mut db = open();
    db.analyze().unwrap();
    db.set_file("math.ct", &replace(MATH, "fn mul(a: i32, b: i32): i32 {", "fn mul(a: i32, b: i32, c: i32): i32 {"));
    let analysis = db.analyze().unwrap();
    // The caller now passes the wrong number of arguments.
    assert!(render(&db, &analysis).contains("main.ct:10:5: error[E0004]"), "{}", render(&db, &analysis));
    let user = checked(&db);
    for name in ["math.mul", "main.scaled"] {
        assert!(user.iter().any(|n| n == name), "`{name}` was not rechecked: {user:?}");
    }
}

#[test]
fn adding_an_item_rechecks_what_can_see_it() {
    let mut db = open();
    db.analyze().unwrap();
    db.set_file("math.ct", &format!("{MATH}\nfn sub(a: i32, b: i32): i32 {{\n    a - b\n}}\n"));
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    let user = checked(&db);
    assert!(user.iter().any(|n| n == "math.sub"), "{user:?}");
    assert!(user.iter().any(|n| n == "main.main"), "{user:?}");
}

#[test]
fn a_syntax_error_reports_and_still_checks_the_other_modules() {
    let mut db = open();
    db.analyze().unwrap();
    db.set_file("math.ct", &replace(MATH, "a + b", "a + "));
    let analysis = db.analyze().unwrap();
    // The program is not returned, because the broken file's tree is partial (spec/check.md, CK4).
    assert!(analysis.program.is_none());
    assert!(render(&db, &analysis).contains("math.ct:"), "{}", render(&db, &analysis));
    // The other modules are checked too, without the cache: their answers of the partial program are not stored.
    assert!(checked(&db).iter().any(|n| n == "main.main"), "{:?}", checked(&db));
    // Fixing it again costs one body: the answers of the last good program were kept.
    db.set_file("math.ct", MATH);
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    assert_eq!(checked(&db), ["math.add"]);
}

/// The memory checks of the functions the last analysis checked from scratch that the fixture wrote, sorted.
fn memory_checked(db: &Db) -> Vec<String> {
    let mut names: Vec<String> = db.stats().memory_checked.iter().filter(|n| !n.starts_with("std.")).cloned().collect();
    names.sort();
    names
}

#[test]
fn a_body_edit_runs_the_memory_checks_of_that_body_only() {
    let mut db = open();
    db.analyze().unwrap();
    assert!(memory_checked(&db).contains(&"main.main".to_string()), "{:?}", memory_checked(&db));
    db.set_file("math.ct", &replace(MATH, "a + b", "a + b + 0"));
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    assert_eq!(memory_checked(&db), ["math.add"]);
    assert!(db.stats().memory_reused > 5, "{}", db.stats().memory_reused);
    // Nothing changed since: every body's checks are reused.
    db.analyze().unwrap();
    assert!(db.stats().memory_checked.is_empty(), "{:?}", db.stats().memory_checked);
}

/// `first` returns a view of its first argument; the edit makes it return the second, which `keep` takes from a
/// local of an inner block.
const ORIGINS: &str = "fn first(a: &i32, b: &i32): &i32 {
    a
}

fn keep(): i32 {
    let x = 1
    let r = {
        let y = 2
        first(&x, &y)
    }
    *r
}

fn main() {
    let v = keep()
}
";

#[test]
fn a_callee_whose_return_origin_changes_rechecks_its_unchanged_callers() {
    let mut db = standalone(&[("main.ct", ORIGINS)]);
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
    let edited = replace(ORIGINS, "    a\n", "    b\n");
    db.set_file("main.ct", &edited);
    let analysis = db.analyze().unwrap();
    // Only `first`'s body changed, but `keep` reads its summary, which did: `keep` is checked again and reports.
    assert_eq!(checked(&db), ["main.first"]);
    assert_eq!(memory_checked(&db), ["main.first", "main.keep"]);
    let report = render(&db, &analysis);
    assert!(report.contains("E0123"), "{report}");
    let fresh_db = standalone(&[("main.ct", &edited)]);
    assert_eq!(report, render(&fresh_db, &fresh(&edited)));
    // And back: the error goes away with the change that made it.
    db.set_file("main.ct", ORIGINS);
    let analysis = db.analyze().unwrap();
    assert_eq!(render(&db, &analysis), "");
}

/// The analysis of a fresh database of one file.
fn fresh(text: &str) -> carrot_query::Analysis {
    standalone(&[("main.ct", text)]).analyze().unwrap()
}

#[test]
fn a_memory_error_in_an_untouched_function_is_reported_again_at_its_new_position() {
    let text = "fn grow(n: i32): i32 {
    n + 1
}

fn lose(): i32 {
    let s = \"text\".to_string()
    let t = s
    s.len() as i32
}

fn main() {
    let v = grow(1) + lose()
}
";
    let mut db = Db::from_files(&[("main.ct", text)], carrot_query::Options::default()).unwrap();
    let analysis = db.analyze().unwrap();
    let before = render(&db, &analysis);
    assert!(before.contains("E0100"), "{before}");
    let edited = replace(text, "n + 1", "let m = n\n    m + 1");
    db.set_file("main.ct", &edited);
    let analysis = db.analyze().unwrap();
    // `lose` moved down a line; its move error comes from the memo, at its new place.
    assert_eq!(memory_checked(&db), ["main.grow"]);
    let after = render(&db, &analysis);
    let mut fresh = Db::from_files(&[("main.ct", edited.as_str())], carrot_query::Options::default()).unwrap();
    let fresh_analysis = fresh.analyze().unwrap();
    assert_eq!(after, render(&fresh, &fresh_analysis));
    assert_ne!(after, before);
}

#[test]
fn scalar_queries_rebind_free_function_slots_and_recheck_signature_edges() {
    let a = "fn plus(x: i32): i32 { x + 1 }";
    let b = "fn twice(x: i32): i32 { plus(plus(x)) }";
    let c = "fn keep(x: i32): i32 { x - 1 }";
    let main = "fn main() {}";
    let src = [a, b, c, main].join("\n");
    let mut db = Db::from_files(&[("main.ct", &src)], Default::default()).unwrap();
    db.analyze().unwrap();
    let added = "fn added(x: i32): i32 { x * x }";
    let shifted = [added, c, main, b, a].join("\n");
    db.set_file("main.ct", &shifted);
    let next = db.analyze().unwrap();
    assert_eq!(render(&db, &next), "");
    let checked_names = checked(&db);
    assert_eq!(checked_names, ["main.added"], "{checked_names:?}");
    let pr = next.program.unwrap();
    let mut calls = Vec::new();
    struct Calls<'a>(&'a mut Vec<usize>);
    impl carrot_tir::visit::Visit for Calls<'_> {
        fn expr(&mut self, e: &carrot_tir::Expr) {
            if let carrot_tir::ExprKind::Call(f, ..) = e.kind {
                self.0.push(f.0);
            }
            carrot_tir::visit::walk_expr(self, e);
        }
    }
    use carrot_tir::visit::Visit;
    let twice = pr.functions.iter().find(|f| f.name == "main.twice").unwrap();
    Calls(&mut calls).block(&twice.body);
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|&id| pr.functions[id].name == "main.plus"));
    db.set_file("main.ct", &src);
    let restored = db.analyze().unwrap();
    assert_eq!(render(&db, &restored), "");
    assert!(checked(&db).is_empty(), "{:?}", checked(&db));
    db.set_file("main.ct", &shifted.replace("plus(x: i32): i32", "plus(x: i64): i64"));
    let bad = db.analyze().unwrap();
    assert!(bad.diagnostics.has_errors());
    let after = checked(&db);
    assert!(after.iter().any(|n| n == "main.plus") && after.iter().any(|n| n == "main.twice"), "{after:?}");
    assert!(!after.iter().any(|n| n == "main.keep"), "{after:?}");
}

#[test]
fn imported_signature_and_record_layout_edges_are_checked() {
    let a = "struct Point { x: i32 }\nfn x_of(p: Point): i32 { let n = p.x\n n + 1 }";
    let main = "use geom.Point\nuse geom.x_of\nfn project(p: Point): i32 { x_of(p) }\nfn main() {}";
    let mut db = Db::from_files(&[("main.ct", main), ("geom.ct", a)], Default::default()).unwrap();
    let result = db.analyze().unwrap();
    assert_eq!(render(&db, &result), "");
    let shifted = format!("{a}\nfn unused(): i32 {{ 1 }}");
    db.set_file("geom.ct", &shifted);
    let unchanged = db.analyze().unwrap();
    assert_eq!(render(&db, &unchanged), "");
    assert_eq!(checked(&db), ["geom.unused"]);
    db.set_file("geom.ct", &shifted.replace("x: i32", "x: bool"));
    let bad = db.analyze().unwrap();
    assert!(bad.diagnostics.has_errors());
    assert!(checked(&db).iter().any(|n| n == "geom.x_of"));
}

/// Exact fresh typed program (including all referenced IDs and anchored spans), not just an empty
/// diagnostic list. No std in these programs, so formatting the full program stays small.
fn same_as_fresh(db: &Db, result: &carrot_query::Analysis, files: &[(&str, &str)]) {
    let mut fresh_db = standalone(files);
    let fresh = fresh_db.analyze().unwrap();
    assert_eq!(render(db, result), render(&fresh_db, &fresh));
    assert_eq!(format!("{:?}", result.program), format!("{:?}", fresh.program));
}

#[test]
fn nominal_and_literal_constant_ids_rebind_without_stale_field_or_value_edges() {
    let declarations = "struct Point { x: i32 }\nenum State { A, B(i32) }\nconst FACTOR: i32 = 3";
    let functions = "fn projected(p: Point): i32 { let n = p.x\n n + FACTOR }\nfn echo(s: State): State { s }\nfn neutral(x: i32): i32 { x + 1 }\nfn main() {}";
    let before = format!("{declarations}\n{functions}");
    let mut db = standalone(&[("main.ct", &before)]);
    let first = db.analyze().unwrap();
    assert_eq!(render(&db, &first), "");
    let added = "struct Unrelated { other: bool }\nenum Other { Ready }\nconst UNUSED: bool = true\ninterface Marker { fn mark(&self): i32 }";
    let after = format!("{added}\n{before}");
    db.set_file("main.ct", &after);
    let second = db.analyze().unwrap();
    assert_eq!(render(&db, &second), "");
    same_as_fresh(&db, &second, &[("main.ct", &after)]);
    for name in ["main.projected", "main.echo", "main.neutral"] {
        assert!(!checked(&db).iter().any(|f| f == name), "{name}: {:?}", checked(&db));
    }
    let different = after.replace("FACTOR: i32 = 3", "FACTOR: i32 = 5");
    db.set_file("main.ct", &different);
    let changed = db.analyze().unwrap();
    same_as_fresh(&db, &changed, &[("main.ct", &different)]);
    assert!(checked(&db).iter().any(|f| f == "main.projected"), "{:?}", checked(&db));
    assert!(!checked(&db).iter().any(|f| f == "main.echo"), "{:?}", checked(&db));

    let bad = different.replace("Point { x: i32 }", "Point { x: bool }");
    db.set_file("main.ct", &bad);
    let error = db.analyze().unwrap();
    assert!(error.diagnostics.has_errors());
    same_as_fresh(&db, &error, &[("main.ct", &bad)]);
}

#[test]
fn retargeted_aliases_recheck_consumers_but_not_unrelated_functions() {
    let main = "use left.f as chosen\nuse left.VALUE as base\nfn read(x: i32): i32 { chosen(x) + base }\nfn keep(x: i32): i32 { x - 1 }\nfn main() {}";
    let left = "fn f(x: i32): i32 { x+1 }\nconst VALUE: i32 = 2";
    let right = "fn f(x: i32): i32 { x+3 }\nconst VALUE: i32 = 4";
    let files = |m| [("main.ct", m), ("left.ct", left), ("right.ct", right)];
    let mut db = standalone(&files(main));
    let initial = db.analyze().unwrap();
    assert_eq!(render(&db, &initial), "");
    let changed = main.replace("left.", "right.");
    db.set_file("main.ct", &changed);
    let next = db.analyze().unwrap();
    same_as_fresh(&db, &next, &files(&changed));
    // Constant initializers are ordinary strict-cache queries; among functions only the
    // consumer of the two retargeted imports needs a new body.
    assert_eq!(checked(&db), ["left.VALUE", "main.read", "right.VALUE"]);
}

#[test]
fn introducing_a_global_with_a_lexical_binding_name_cannot_hide_a_diagnostic() {
    let src = "fn use_local(): i32 { let n = 2\n n + 4 }\nfn keep(x: i32): i32 { x }\nfn main() {}";
    let mut db = standalone(&[("main.ct", src)]);
    let first = db.analyze().unwrap();
    assert_eq!(render(&db, &first), "");
    let edited = format!("const n: i32 = 42\n{src}");
    db.set_file("main.ct", &edited);
    let next = db.analyze().unwrap();
    same_as_fresh(&db, &next, &[("main.ct", &edited)]);
    assert!(checked(&db).iter().any(|s| s == "main.use_local"), "{:?}", checked(&db));
    assert!(!checked(&db).iter().any(|s| s == "main.keep"), "{:?}", checked(&db));
}

#[test]
fn a_return_origin_edit_updates_the_transitive_summary_cone() {
    let orig = ORIGINS
        .replace(
            "fn keep()",
            "fn forward(a: &i32, b: &i32): &i32 { first(a,b) }\nfn neutral(n: i32): i32 { n + 1 }\nfn keep()",
        )
        .replace("first(&x, &y)", "forward(&x, &y)");
    let mut db = standalone(&[("main.ct", &orig)]);
    let old = db.analyze().unwrap();
    assert_eq!(render(&db, &old), "");
    let edited = replace(&orig, "    a\n", "    b\n");
    db.set_file("main.ct", &edited);
    let next = db.analyze().unwrap();
    assert_eq!(checked(&db), ["main.first"]);
    assert_eq!(memory_checked(&db), ["main.first", "main.forward", "main.keep"]);
    assert!(render(&db, &next).contains("E0123"));
    same_as_fresh(&db, &next, &[("main.ct", &edited)]);
}

#[test]
fn a_write_summary_change_propagates_through_forwarders_and_not_unrelated_bodies() {
    let src = r#"struct Pair { x: i32, y: i32 }
fn touch(p: &mut Pair) { p.x = 2 }
fn forward(p: &mut Pair) { touch(p) }
fn observe(): i32 {
    let mut p = Pair { x: 1, y: 1 }
    let kept = &p.y
    forward(&mut p)
    *kept
}
fn neutral(n: i32): i32 { n + 1 }
fn main() { let n = observe() }
"#;
    let mut db = standalone(&[("main.ct", src)]);
    let old = db.analyze().unwrap();
    assert!(!old.diagnostics.has_errors(), "{}", render(&db, &old));
    let edited = src.replace("p.x = 2", "p.y = 2");
    db.set_file("main.ct", &edited);
    let a = db.analyze().unwrap();
    same_as_fresh(&db, &a, &[("main.ct", &edited)]);
    assert!(render(&db, &a).contains("E0111"), "{}", render(&db, &a));
    assert_eq!(checked(&db), ["main.touch"]);
    assert_eq!(memory_checked(&db), ["main.forward", "main.observe", "main.touch"]);
    db.set_file("main.ct", src);
    let restored = db.analyze().unwrap();
    assert_eq!(render(&db, &restored), render(&db, &old));
}

#[test]
fn a_scalar_reference_forwarder_rebinds_over_a_declaration_edit_but_its_origin_does_not_go_stale() {
    let source = ORIGINS
        .replace(
            "fn keep()",
            "fn relay(a: &i32, b: &i32): &i32 { first(a,b) }\nfn neutral(n: i32): i32 { n + 1 }\nfn keep()",
        )
        .replace("first(&x, &y)", "relay(&x, &y)");
    let mut db = standalone(&[("main.ct", &source)]);
    let old = db.analyze().unwrap();
    assert_eq!(render(&db, &old), "");
    let edit = format!("fn inserted(): i32 {{ 1 }}\n{}", source.replace("    a\n", "    b\n"));
    db.set_file("main.ct", &edit);
    let result = db.analyze().unwrap();
    same_as_fresh(&db, &result, &[("main.ct", &edit)]);
    assert!(render(&db, &result).contains("E0123"));
    assert!(checked(&db).iter().any(|name| name == "main.first"));
    assert!(!checked(&db).iter().any(|name| name == "main.relay" || name == "main.neutral"), "{:?}", checked(&db));
    assert!(memory_checked(&db).iter().any(|name| name == "main.relay"));
}
