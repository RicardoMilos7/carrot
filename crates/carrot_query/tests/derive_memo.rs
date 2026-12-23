//! Compare each replay with the ordinary parser, including every generated source span.
use carrot_diag::FileId;
use carrot_query::{Db, Options};
use std::path::Path;

const SOURCE: &str = "struct Packet : Debug { count: i32 }\nenum Kind : Debug { First, Last }\nfn main() {}\n";
fn open(text: &str, disk: Option<&Path>, no_cache: bool) -> Db {
    Db::from_files(&[("main.ct", text)], Options { keep_in: disk.map(Path::to_owned), no_cache, ..Options::default() })
        .unwrap()
}
fn answer(db: &mut Db) -> (String, Vec<u8>) {
    let run = db.analyze().unwrap();
    let diagnostics = run.diagnostics.render(db.sources());
    let syntax = db.syntax("main.ct").unwrap();
    (diagnostics, carrot_ctlib::ast_codec::encode_file(FileId(0), &syntax.ast))
}
fn fresh(text: &str) -> (String, Vec<u8>) {
    answer(&mut open(text, None, true))
}

#[test]
fn derive_parse_replay_reanchors_every_span_and_expires_only_changed_generated_source() {
    let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("carrot-derive-memo-{}-{unique}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let disk = dir.join("app.ctincr");
    let mut first = open(SOURCE, Some(&disk), false);
    let before = answer(&mut first);
    assert!(before.0.is_empty(), "{}", before.0);
    assert_eq!(before, fresh(SOURCE));
    assert!(first.stats().derive_parses >= 2);
    drop(first);
    let shifted = format!("// before both derives\n\n{SOURCE}fn appended() {{}}\n");
    let mut loaded = open(&shifted, Some(&disk), false);
    assert_eq!(answer(&mut loaded), fresh(&shifted));
    assert_eq!(loaded.stats().derive_hits, 2);
    assert_eq!(loaded.stats().derive_parses, 0);
    let rename = shifted.replace("count: i32", "renamed: i32");
    loaded.set_file("main.ct", &rename);
    assert_eq!(answer(&mut loaded), fresh(&rename));
    assert_eq!(loaded.stats().derive_hits, 1);
    assert_eq!(loaded.stats().derive_parses, 1);
    // The same generated implementation source may no longer be valid against a different
    // field type. Reusing the parse must not skip semantic checking or its moved diagnostics.
    let invalid = rename.replace("renamed: i32", "renamed: Unresolved");
    loaded.set_file("main.ct", &invalid);
    let bad = answer(&mut loaded);
    assert!(!bad.0.is_empty());
    assert_eq!(bad, fresh(&invalid));
    assert_eq!(loaded.stats().derive_hits, 2);
    loaded.forget();
    assert_eq!(answer(&mut loaded), bad);
    assert_eq!(loaded.stats().derive_hits, 0);
    let mut broken = std::fs::read(&disk).unwrap();
    let mid = broken.len() / 2;
    broken[mid] ^= 0x80;
    std::fs::write(&disk, broken).unwrap();
    let mut recovered = open(&rename, Some(&disk), false);
    assert_eq!(answer(&mut recovered), fresh(&rename));
    assert_eq!(recovered.stats().derive_hits, 0);
    assert!(recovered.stats().derive_parses >= 2);
    std::fs::remove_dir_all(dir).unwrap();
}
