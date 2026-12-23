//! Exercise RF2a/RF5a through the same complete front end used by editors. The conformance
//! driver independently checks the exact annotated source lines of these compile-fail cases.
mod common;

use carrot_query::{Db, Options};
use common::render;

fn report(source: &str) -> String {
    let mut db = Db::from_files(&[("main.ct", source)], Options::default()).unwrap();
    let analysis = db.analyze().unwrap();
    render(&db, &analysis)
}

#[test]
fn projected_stores_and_out_parameters_keep_the_owner_alive() {
    let files = [
        ("field", include_str!("../../../tests/m06_conventions/holder_field.ct"), "E0111"),
        ("tuple", include_str!("../../../tests/m06_conventions/holder_tuple.ct"), "E0111"),
        ("index", include_str!("../../../tests/m06_conventions/holder_index.ct"), "E0111"),
        ("deref", include_str!("../../../tests/m06_conventions/holder_deref.ct"), "E0111"),
        ("setter", include_str!("../../../tests/m06_conventions/holder_setter.ct"), "E0111"),
        ("generic put", include_str!("../../../tests/m06_conventions/holder_generic_put.ct"), "E0111"),
        ("put", include_str!("../../../tests/m06_conventions/holder_put.ct"), "E0111"),
        ("field scope", include_str!("../../../tests/m06_conventions/holder_field_scope.ct"), "E0123"),
        ("call scope", include_str!("../../../tests/m06_conventions/holder_call_scope.ct"), "E0123"),
        ("caller escape", include_str!("../../../tests/m06_conventions/holder_caller_escape.ct"), "E0123"),
    ];
    let mut failed = Vec::new();
    for (name, text, code) in files {
        let found = report(text);
        if !found.contains(code) || found.matches("error[").count() != 1 {
            failed.push((name, found));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn caller_is_rechecked_when_only_its_callees_store_effect_changes() {
    let before = "fn save(dst: &mut str, v: str) { *dst = \"\" }\nfn main() {\n let mut s = String.from(\"a\")\n let mut hold: str = \"\"\n save(&mut hold, s.as_str())\n s = String.from(\"b\")\n println(hold)\n}\n";
    let mut db = Db::from_files(&[("main.ct", before)], Options::default()).unwrap();
    let clean = db.analyze().unwrap();
    assert_eq!(render(&db, &clean), "");
    db.set_file("main.ct", &before.replace("*dst = \"\"", "*dst = v"));
    let changed = db.analyze().unwrap();
    assert!(render(&db, &changed).contains("E0111"));
    db.set_file("main.ct", before);
    let restored = db.analyze().unwrap();
    assert_eq!(render(&db, &restored), "");
}

#[test]
fn sibling_loans_survive_overwrite_but_exact_overwrite_releases_its_source() {
    let siblings = report(include_str!("../../../tests/m06_conventions/holder_copied_sibling.ct"));
    assert_eq!(siblings.matches("error[E0111]").count(), 2, "{siblings}");
    for text in [
        include_str!("../../../tests/m06_conventions/holder_transitive.ct"),
        include_str!("../../../tests/m06_conventions/holder_method_element.ct"),
    ] {
        let diag = report(text);
        assert!(diag.contains("error[E0111]"), "{diag}");
        assert_eq!(diag.matches("error[").count(), 1, "{diag}");
    }
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_positive.ct")), "");
}

#[test]
fn the_inferred_union_keeps_both_sources_live_even_for_one_result_view() {
    for source in [
        include_str!("../../../tests/m06_conventions/return_ref_two_sources.ct"),
        include_str!("../../../tests/m06_conventions/return_option_ref_two_sources.ct"),
        include_str!("../../../tests/m06_conventions/return_str_two_sources.ct"),
    ] {
        assert_eq!(report(source), "");
    }
    let report = report(include_str!("../../../tests/m06_conventions/holder_multi_origin_conflicts.ct"));
    assert_eq!(report.matches("error[E0111]").count(), 2, "{report}");
}

#[test]
fn transitive_mutation_summary_preserves_only_disjoint_borrows_and_invalidates_callers() {
    let good = include_str!("../../../tests/m06_conventions/holder_mutation_sibling.ct");
    let bad = include_str!("../../../tests/m06_conventions/holder_mutation_overlap.ct");
    assert_eq!(report(good), "");
    let err = report(bad);
    assert_eq!(err.matches("error[E0111]").count(), 1, "{err}");
    let mut db = Db::from_files(&[("main.ct", good)], Options::default()).unwrap();
    let before = db.analyze().unwrap();
    assert_eq!(render(&db, &before), "");
    db.set_file("main.ct", &good.replace("p.right = 9", "p.left = 9"));
    let changed = db.analyze().unwrap();
    assert!(render(&db, &changed).contains("error[E0111]"));
}

#[test]
fn holder_liveness_follows_branches_and_iteration_backedges() {
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_cfg_last_use.ct")), "");
    let err = report(include_str!("../../../tests/m06_conventions/holder_loop_carried.ct"));
    assert_eq!(err.matches("error[E0111]").count(), 1, "{err}");
}

#[test]
fn concrete_field_origins_survive_types_aliases_and_nested_instantiation() {
    for s in [
        include_str!("../../../tests/m06_conventions/ref_in_struct_field.ct"),
        include_str!("../../../tests/m06_conventions/ref_in_enum_variant.ct"),
        include_str!("../../../tests/m06_conventions/str_in_struct_field.ct"),
        include_str!("../../../tests/m06_conventions/option_ref_in_struct_field.ct"),
        include_str!("../../../tests/m07_generics/view_instance_in_field.ct"),
        include_str!("../../../tests/m13_iterators/chars_field.ct"),
        include_str!("../../../tests/m13_iterators/chain_in_struct_field.ct"),
        include_str!("../../../tests/m24_stdlib/iter_zip_in_struct_field.ct"),
        include_str!("../../../tests/m24_stdlib/string_bytes_second_class.ct"),
    ] {
        assert_eq!(report(s), "", "{s}");
    }
    for (s, code) in [
        (include_str!("../../../tests/m06_conventions/holder_concrete_escape.ct"), "E0122"),
        (include_str!("../../../tests/m06_conventions/holder_concrete_conflict.ct"), "E0111"),
        (include_str!("../../../tests/m06_conventions/holder_concrete_c_layout.ct"), "E0120"),
    ] {
        let diag = report(s);
        assert!(diag.contains(code), "{diag}");
        assert_eq!(diag.matches("error[").count(), 1, "{diag}");
    }
}

#[test]
fn destruction_holds_only_a_view_that_a_destructor_can_read() {
    let diag = report(include_str!("../../../tests/m06_conventions/holder_observing_drop.ct"));
    assert_eq!(diag.matches("error[E0123]").count(), 1, "{diag}");
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_borrow_only_drop.ct")), "");
}

#[test]
fn owned_containers_keep_their_contents_borrowed_and_their_own_buffers_local() {
    for s in [
        include_str!("../../../tests/m06_conventions/ref_in_collection.ct"),
        include_str!("../../../tests/m24_stdlib/iter_chain_in_collection.ct"),
        include_str!("../../../tests/m24_stdlib/from_array_view_key.ct"),
        include_str!("../../../tests/m24_stdlib/string_split_field.ct"),
    ] {
        assert_eq!(report(s), "", "{s}");
    }
    for (s, n, code) in [
        (include_str!("../../../tests/m06_conventions/holder_collection_escape.ct"), 4, "error[E0122]"),
        (include_str!("../../../tests/m06_conventions/holder_collection_mutation.ct"), 2, "error[E0111]"),
    ] {
        let diag = report(s);
        assert_eq!(diag.matches(code).count(), n, "{diag}");
        assert_eq!(diag.matches("error[").count(), n, "{diag}");
    }
}

#[test]
fn dynamically_dispatched_stores_observe_out_params_and_mutable_captures() {
    for s in [
        include_str!("../../../tests/m06_conventions/holder_closure_capture.ct"),
        include_str!("../../../tests/m06_conventions/holder_closure_explicit.ct"),
        include_str!("../../../tests/m06_conventions/holder_dynamic_put.ct"),
    ] {
        let diag = report(s);
        assert_eq!(diag.matches("error[E0111]").count(), 1, "{s}\n{diag}");
        assert_eq!(diag.matches("error[").count(), 1, "{s}\n{diag}");
    }
}

#[test]
fn loop_carried_return_origins_and_exclusive_field_reads() {
    for s in [
        include_str!("../../../tests/m06_conventions/holder_loop_return_origins.ct"),
        include_str!("../../../tests/m06_conventions/holder_exclusive_field.ct"),
    ] {
        let diag = report(s);
        assert_eq!(diag.matches("error[E0111]").count(), 1, "{diag}");
        assert_eq!(diag.matches("error[").count(), 1, "{diag}");
    }
}

#[test]
fn stored_views_borrow_original_places_with_ordinary_abi_layout() {
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_layout.ct")), "");
    let err = report(include_str!("../../../tests/m06_conventions/holder_sso_owner.ct"));
    assert_eq!(err.matches("error[E0111]").count(), 2, "{err}");
    assert_eq!(err.matches("error[").count(), 2, "{err}");
}

#[test]
fn callbacks_specialize_on_whether_their_environment_can_retain_a_view() {
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_callback_buffer.ct")), "");
    let err = report(include_str!("../../../tests/m06_conventions/holder_callback_retains.ct"));
    assert_eq!(err.matches("error[E0111]").count(), 1, "{err}");
    assert_eq!(err.matches("error[").count(), 1, "{err}");
}

#[test]
fn patterns_distinguish_the_aggregate_slot_from_its_held_payload() {
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_pattern_through.ct")), "");
    let err = report(include_str!("../../../tests/m06_conventions/holder_pattern_storage.ct"));
    assert_eq!(err.matches("error[E0122]").count(), 1, "{err}");
}

#[test]
fn each_loop_iteration_has_fresh_local_owners() {
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_loop_local_generation.ct")), "");
}

#[test]
fn a_scrutinee_temporary_lives_inside_its_statement_not_after_it() {
    assert_eq!(report(include_str!("../../../tests/m06_conventions/holder_pattern_temp_live.ct")), "");
    let err = report(include_str!("../../../tests/m06_conventions/holder_pattern_temp_scope.ct"));
    assert_eq!(err.matches("error[E0123]").count(), 1, "{err}");
}
