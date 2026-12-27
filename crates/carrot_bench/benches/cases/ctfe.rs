//! Per-keystroke timings for a const-heavy package. Keep the fixture and edit identical when
//! comparing two compilers. Both the interpreted and replayed results have to match the oracle.
use carrot_query::{Db, Options};
use carrot_tir::ExprKind;
use std::time::{Duration, Instant};

pub struct Sample {
    pub wall: Duration,
    pub eval: Duration,
    pub hits: usize,
}

pub fn sample_edits() -> (Sample, Vec<Sample>) {
    const SOURCE: &str = include_str!("../../fixtures/ctfe_forward.ct");
    let edit = SOURCE.replace("41001", "41002");
    assert_ne!(SOURCE, edit);
    let mut db = Db::from_files(&[("main.ct", SOURCE)], Options::default()).expect("CTFE fixture opens");
    let mut run = |source: Option<&str>| {
        let start = Instant::now();
        if let Some(text) = source {
            db.set_file("main.ct", text);
        }
        let a = db.analyze().expect("CTFE fixture analyzes");
        let wall = start.elapsed();
        assert!(!a.diagnostics.has_errors(), "{}", a.diagnostics.render(db.sources()));
        let p = a.program.as_ref().expect("typed program");
        for (name, value) in [("TOTAL", 150014), ("MIDDLE", 75007), ("LEAF", 75000)] {
            let c = p.consts.iter().find(|c| c.name.ends_with(name)).expect("fixture constant");
            assert!(matches!(c.value.kind, ExprKind::Int(n) if n == value), "wrong {name}");
        }
        Sample { wall, eval: db.stats().timings.const_eval, hits: db.stats().const_hits }
    };
    let cold = run(None);
    (cold, (0..9).map(|i| run(Some(if i % 2 == 0 { &edit } else { SOURCE }))).collect())
}
