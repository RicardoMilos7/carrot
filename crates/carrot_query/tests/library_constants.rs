//! The programs of the libraries of one chain evaluate each constant once (`spec/ctlib.md`, CL14). This is a test binary of
//! its own because it sets the cache directory of the process.

use carrot_interp::Evaluated;
use carrot_query::{Db, Options, package};
use std::path::PathBuf;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Constants of each shape, one that runs a closure and one that runs a function of `std`, a static, and a condition.
const FIRST: &str = "fn squares(n: i32): i32 {
    let mut sum: i32 = 0
    for i in 0..n {
        sum += i * i
    }
    sum
}

fn stepped(n: i32): i32 {
    let step = |x: i32| x + 3
    step(n)
}

const SUM: i32 = squares(10)
const TABLE: [i32; 3] = [squares(2), squares(3), SUM]
const NAME: str = \"first\"
const PAIR: Option<(i32, str)> = Option.Some((stepped(4), NAME))
const WORD: String = \"word\".to_string()

static LIMIT: i32 = SUM + 1

fn limit(): i32 {
    const assert(SUM == 285)
    LIMIT + PAIR.unwrap().0 + WORD.len() as i32
}
";

const SECOND: &str = "use first.{SUM, TABLE, NAME, squares}

const MORE: i32 = squares(4) + TABLE[2]

fn more(): i32 {
    println(NAME)
    MORE + SUM
}
";

#[test]
fn a_program_with_the_values_of_the_one_before_it_is_the_program_without_them() {
    let dir = Dir(std::env::temp_dir().join(format!("carrot-library-constants-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let write = |path: &str, text: &str| {
        let path = dir.0.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("first/carrot.toml", "[package]\nname = \"first\"\n");
    write("first/src/first.ct", FIRST);
    write("second/carrot.toml", "[package]\nname = \"second\"\n\n[dependencies]\nfirst = { path = \"../first\" }\n");
    write("second/src/second.ct", SECOND);
    write("app/carrot.toml", "[package]\nname = \"app\"\n\n[dependencies]\nsecond = { path = \"../second\" }\n");
    write("app/src/main.ct", "use second.more\n\nfn main() {\n    println(\"{more()}\")\n}\n");
    // SAFETY: this is the only test of this process, and no other thread runs yet.
    unsafe {
        std::env::set_var("CARROT_HOME", dir.0.join("home"));
        std::env::remove_var("CARROT_STD_CACHE_DIR");
        std::env::remove_var("CARROT_NO_STD_CACHE");
    }

    let workspace = package::load(&dir.0.join("app")).unwrap();
    let options = Options { lazy_methods: true, ..Options::default() };
    let db = Db::from_workspace(&workspace, &Default::default(), options).unwrap();
    let (libraries, sources, parsed) = db.into_libraries().expect("the packages parse");
    let names: Vec<String> = libraries.layers(&sources).into_iter().map(|l| l.package).collect();
    assert_eq!(names, ["std", "first", "second"]);

    let program = |layer: usize, constants: &mut Evaluated| {
        let program = libraries.program(layer, &parsed, &sources, constants);
        program.unwrap_or_else(|e| panic!("library {layer}: {e}"))
    };
    let mut kept = Evaluated::default();
    for layer in 0..names.len() {
        let alone = format!("{:?}", program(layer, &mut Evaluated::default()));
        let before = kept.len();
        let on_the_others = program(layer, &mut kept);
        assert_eq!(format!("{on_the_others:?}"), alone, "library {layer}");
        assert!(kept.len() > before, "library {layer} added no constant to the {before} before it");
    }
    // The values of the last library say nothing of an earlier one, whose chain is shorter.
    assert_eq!(
        format!("{:?}", program(1, &mut kept)),
        format!("{:?}", program(1, &mut Evaluated::default())),
        "going back to a shorter chain"
    );
}
