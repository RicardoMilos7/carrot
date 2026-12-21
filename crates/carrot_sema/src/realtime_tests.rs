//! Exercises the resolved std call through the real parser and checker without LLVM.

use crate::{EntryMode, Module, Package};
use carrot_diag::{Diagnostics, SourceMap};
use carrot_tir::{ExprKind, IntTy, Program, Stmt, Ty};

fn analyze(source: &str) -> (Program, Vec<String>) {
    let mut sources = SourceMap::default();
    let file = sources.add("main.ct".into(), source.into());
    let realtime_source = include_str!("../../../std/src/realtime.ct");
    let realtime_file = sources.add("std/realtime.ct".into(), realtime_source.into());
    let mut diags = Diagnostics::default();
    let ast = carrot_syntax::parse(file, source, &mut diags);
    let realtime_ast = carrot_syntax::parse(realtime_file, realtime_source, &mut diags);
    let packages = [
        Package {
            name: "std".into(),
            is_root: false,
            edition: Default::default(),
            deps: vec![],
            root_module: None,
            official: vec![],
            library: crate::library::Library::Bundled,
            content: None,
            link_libs: vec![],
            modules: vec![Module { file: realtime_file, path: vec!["realtime".into()], ast: &realtime_ast }],
        },
        Package {
            name: "pcm_realtime".into(),
            is_root: true,
            edition: Default::default(),
            deps: vec![("std".into(), 0)],
            root_module: None,
            official: vec![],
            library: crate::library::Library::No,
            content: None,
            link_libs: vec![],
            modules: vec![Module { file, path: vec![], ast: &ast }],
        },
    ];
    let program = crate::check(&packages, 1, 0, EntryMode::Build, false, &sources, &mut diags);
    let errors = diags
        .iter()
        .filter(|diag| diag.severity == carrot_diag::Severity::Error)
        .map(|diag| format!("{} {}", diag.code.0, diag.message))
        .collect();
    (program, errors)
}

#[test]
fn a_projection_lowers_to_an_integer_and_leaves_no_closure_or_runtime_call() {
    let (program, errors) = analyze(
        "use std.realtime
         use std.realtime.project_pcm as extract
         const UPSTREAM: u32 = realtime.project_pcm<2>(|frame| frame[1])
         fn main() {
           let _plan0 = realtime.project_pcm<1>(|frame| frame[0])
           let _plan1 = extract<2>(|frame| -frame[1])
           let _plan2 = extract(|frame: [f32; 8]| { -(-frame[7]) })
           let _plan3 = UPSTREAM
         }",
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert!(program.closures.is_empty());
    let main = &program.functions[program.main.unwrap().0];
    for (stmt, expected) in main.body.stmts.iter().take(3).zip([1, 0x92, 0x78]) {
        let Stmt::Let(_, value, None) = stmt else { panic!("expected a plan binding") };
        assert_eq!(value.ty, Ty::Int(IntTy::U32));
        assert!(matches!(value.kind, ExprKind::Int(n) if n == expected));
    }
    assert!(program.consts.iter().any(|c| matches!(c.value.kind, ExprKind::Int(0x12))));
}

#[test]
fn rejects_checked_bodies_that_do_other_work_or_erase_provenance() {
    // These otherwise-valid Carrot expressions are rejected by the narrower PCM operation.
    for (preamble, before, arg) in [
        ("", "let other: f32 = 1.0", "|_frame| other"),
        ("", "let transform = |frame: [f32; 2]| frame[0]", "transform"),
        ("static other: f32 = 1.0", "", "|_frame| other"),
        ("fn id(sample: f32): f32 { sample }", "", "|frame| id(frame[0])"),
        ("c { fn foreign(sample: f32): f32 }", "", "|frame| unsafe { foreign(frame[0]) }"),
        ("", "", "|frame| { println(\"audio\"); frame[0] }"),
        ("", "", "|frame| { let _allocation = unsafe { __alloc(4, 4) }; frame[0] }"),
        ("", "", "|frame| [frame[0]; 2][0]"),
        ("", "", "|frame| if frame[0] > 0.0 { frame[0] } else { -frame[1] }"),
        ("", "", "|frame| loop { break frame[0] }"),
        ("", "", "|frame| frame[0] * 0.5"),
        ("", "", "|_frame| panic(\"do not run\")"),
        ("", "", "|frame| frame[0 + 1]"),
        ("", "", "|frame| frame[2]"),
        ("", "", "|frame: [f32; 3]| frame[0]"),
    ] {
        let (program, errors) = analyze(&format!(
            "use std.realtime\n{preamble}\nfn main() {{ {before}\n let _plan = realtime.project_pcm<2>({arg})\n }}"
        ));
        assert!(errors.iter().any(|e| e.starts_with("E0318")), "{arg}: {errors:?}");
        assert_eq!(program.closures.len(), usize::from(arg == "transform"), "{arg}");
    }
}

#[test]
fn bounds_the_frame_width_and_typed_expression_depth() {
    for width in [0, 9] {
        let (_, errors) = analyze(&format!(
            "use std.realtime\nfn main() {{ let _ = realtime.project_pcm<{width}>(|frame| frame[0]) }}"
        ));
        assert!(errors.iter().any(|e| e.starts_with("E0318")), "width {width}: {errors:?}");
    }
    for (count, valid) in [(16, true), (17, false)] {
        let value = format!("{}frame[1]{}", "-(".repeat(count), ")".repeat(count));
        let (_, errors) =
            analyze(&format!("use std.realtime\nfn main() {{ let _ = realtime.project_pcm<2>(|frame| {value}) }}"));
        assert_eq!(errors.is_empty(), valid, "{count} inversions: {errors:?}");
    }
}

#[test]
fn a_user_function_of_the_same_name_is_ordinary() {
    let (program, errors) = analyze(
        "fn project_pcm<const N: usize>(f: Fn([f32; N]): f32): f32 { f([1.0; N]) }
         fn main() { let _ = project_pcm<1>(|frame| frame[0]) }",
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(program.closures.len(), 1);
    let main = &program.functions[program.main.unwrap().0];
    let Stmt::Let(_, value, None) = &main.body.stmts[0] else { panic!("expected a binding") };
    assert!(matches!(value.kind, ExprKind::Call(..)));
}

#[test]
fn routes_fixed_output_arrays_without_emitting_closures() {
    let (program, errors) = analyze(
        "use std.realtime
         use std.realtime.route_pcm as route
         const STEREO_SWAP: u64 = route<2, 2>(|frame| [frame[1], -frame[0]])
         fn main() {
           let _route0 = realtime.route_pcm<1, 4>(|f| [f[0], -f[0], f[0], -(-f[0])])
           let _route1 = route(|f: [f32; 8]| [f[7], -f[0]])
           let _route2 = route<8, 8>(|f| [f[0], f[1], f[2], f[3], f[4], f[5], f[6], -f[7]])
           let _route3 = STEREO_SWAP
         }",
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert!(program.closures.is_empty());
    let main = &program.functions[program.main.unwrap().0];
    for (stmt, expected) in main.body.stmts.iter().take(3).zip([0x8041, 0x8728, 0xF654321088]) {
        let Stmt::Let(_, value, None) = stmt else { panic!("expected a route binding") };
        assert_eq!(value.ty, Ty::Int(IntTy::U64));
        assert!(matches!(value.kind, ExprKind::Int(n) if n == expected));
    }
    assert!(program.consts.iter().any(|c| matches!(c.value.kind, ExprKind::Int(0x8122))));
}

#[test]
fn rejects_any_unchecked_output_or_dynamic_route() {
    for (body, input, output) in [
        ("[f[0], f[2]]", 2, 2),
        ("[f[0]; 2]", 2, 2),
        ("[f[0], 0.0]", 2, 2),
        ("[f[0], f[1] + f[0]]", 2, 2),
        ("{ let sample = f[0]; [sample, f[1]] }", 2, 2),
        ("[f[0], f[0 + 1]]", 2, 2),
        ("[f[0], gain]", 2, 2),
        ("[f[0], if true { f[0] } else { f[1] }]", 2, 2),
        ("[]", 2, 0),
        ("[f[0]; 9]", 2, 9),
        ("[f[0]]", 9, 1),
    ] {
        let (program, errors) = analyze(&format!(
            "use std.realtime\nfn main() {{ let gain: f32 = 0.5; let _plan = realtime.route_pcm<{input}, {output}>(|f| {body}) }}"
        ));
        assert!(errors.iter().any(|error| error.starts_with("E0318")), "{body}: {errors:?}");
        assert!(program.closures.is_empty(), "{body}");
    }
}
