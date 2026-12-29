//! The depth limit on generics that instantiate themselves, and that nothing else is limited
//! (`spec/monomorphization.md`). The programs are generated: what they show starts at a size nobody writes by hand.

use carrot_diag::Code;
use carrot_query::{Db, Options};
use std::fmt::Write;

/// The cap on functions, types, and instances together that the compiler had before (issue #2173).
const OLD_CAP: usize = 200_000;

/// The code and the message of every error in `text`, checked with `depth` as the option.
fn errors(text: &str, depth: Option<usize>) -> Vec<(Code, String)> {
    let options = Options { instantiation_depth: depth, no_cache: true, ..Options::default() };
    let mut db = Db::from_files(&[("main.ct", text)], options).expect("the program opens");
    let analysis = db.analyze().expect("nothing cancels the analysis");
    analysis.diagnostics.iter().map(|d| (d.code, d.message.clone())).collect()
}

fn assert_compiles(text: &str, depth: Option<usize>) {
    let errors = errors(text, depth);
    assert!(errors.is_empty(), "{errors:?}");
}

/// Asserts that `E0181` is the only error, and returns its message.
fn assert_past_the_limit(text: &str, depth: Option<usize>) -> String {
    let mut errors = errors(text, depth);
    assert_eq!(errors.len(), 1, "{errors:?}");
    let (code, message) = errors.remove(0);
    assert_eq!(code, Code::INSTANTIATION_LIMIT, "{message}");
    message
}

/// A recursion that ends: `step` calls itself through `M0` to `M<levels>`, each time with a larger type, so its deepest
/// instance has depth `levels`. With `branches` each level does so in two ways.
fn recursion(levels: usize, branches: bool) -> String {
    let mut text = String::from(
        "interface Step {
    fn run<A>(&self, a: Option<A>): i32
}
struct L<T> {
    v: T,
}
struct R<T> {
    v: T,
}
fn step<S: Step, A>(s: S, a: Option<A>): i32 {
    s.run(a)
}
",
    );
    for level in 0..=levels {
        let next = level + 1;
        let body = match (level == levels, branches) {
            (true, _) => "1".to_string(),
            (false, false) => format!("let l: Option<L<A>> = Option.None\n        step(M{next} {{}}, l)"),
            (false, true) => format!(
                "let l: Option<L<A>> = Option.None
        let r: Option<R<A>> = Option.None
        step(M{next} {{}}, l) + step(M{next} {{}}, r)"
            ),
        };
        write!(
            text,
            "struct M{level} {{}}
M{level}: Step {{
    fn run<A>(&self, a: Option<A>): i32 {{
        {body}
    }}
}}
"
        )
        .unwrap();
    }
    text + "fn main() {\n    println(\"{step(M0 {}, Option.Some(1))}\")\n}\n"
}

#[test]
fn more_plain_items_than_the_old_cap() {
    let mut text = String::new();
    for i in 0..OLD_CAP {
        writeln!(text, "fn f{i}(): i32 {{ {i} }}").unwrap();
    }
    for i in 0..5_000 {
        writeln!(text, "struct S{i} {{ x: i32 }}").unwrap();
    }
    assert_compiles(&(text + "fn main() {\n    println(\"{f0()}\")\n}\n"), None);
}

#[test]
fn more_instances_than_the_old_cap() {
    // Each of `SIDE` functions is instantiated with each of `SIDE` types.
    const SIDE: usize = 460;
    const { assert!(SIDE * SIDE > OLD_CAP) };
    let mut text = String::from("fn all<T>(x: &T): i32 {\n    let mut n = 0\n");
    for i in 0..SIDE {
        writeln!(text, "    n += f{i}(x)").unwrap();
    }
    text.push_str("    n\n}\n");
    for i in 0..SIDE {
        writeln!(text, "fn f{i}<T>(_x: &T): i32 {{ 1 }}\nstruct S{i} {{ x: i32 }}").unwrap();
    }
    text.push_str("fn main() {\n    let mut n = 0\n");
    for i in 0..SIDE {
        writeln!(text, "    n += all(&S{i} {{ x: 0 }})").unwrap();
    }
    assert_compiles(&(text + "    println(\"{n}\")\n}\n"), None);
}

#[test]
fn a_chain_of_different_generics_has_no_depth() {
    let mut text = String::from("struct W<T> {\n    v: T,\n}\n");
    for i in 0..300 {
        writeln!(text, "fn c{i}<T>(x: T): i32 {{ c{}(W {{ v: x }}) }}", i + 1).unwrap();
    }
    text.push_str("fn c300<T>(_x: T): i32 { 300 }\nfn main() {\n    println(\"{c0(1)}\")\n}\n");
    assert_compiles(&text, None);
    assert_compiles(&text, Some(1));
}

#[test]
fn the_limit_is_the_deepest_instance_that_compiles() {
    assert_compiles(&recursion(128, false), None);
    let message = assert_past_the_limit(&recursion(129, false), None);
    assert!(message.contains("more than 128 levels deep"), "{message}");
    assert_compiles(&recursion(129, false), Some(129));
    assert_compiles(&recursion(5, false), Some(5));
    assert_past_the_limit(&recursion(6, false), Some(5));
}

#[test]
fn a_finite_recursion_that_branches_compiles() {
    assert_compiles(&recursion(10, true), None);
}

#[test]
fn const_arguments_that_change_are_a_recursion() {
    let text = "fn grow<const N: usize>(x: [i32; N]): i32 {
    grow([0; N + 1])
}
fn main() {
    println(\"{grow([1, 2])}\")
}
";
    assert_past_the_limit(text, None);
}

#[test]
fn the_limit_is_the_only_error() {
    // The type error and the use after a move would each be reported in a program within the limit.
    let text = "struct W<T> {
    v: T,
}
fn deep<T>(x: T): i32 {
    deep(W { v: x })
}
fn main() {
    let s = \"a\".to_string()
    let t = s
    let n: i32 = \"text\"
    println(\"{s} {t} {n} {deep(1)}\")
}
";
    assert_past_the_limit(text, None);
}

#[test]
fn a_manifest_raises_the_limit() {
    let dir = std::env::temp_dir().join(format!("carrot-instantiation-depth-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.ct"), recursion(12, false)).unwrap();
    let count = |key: &str, depth: Option<usize>| {
        std::fs::write(dir.join("carrot.toml"), format!("[package]\nname = \"app\"\n{key}")).unwrap();
        let options = Options { instantiation_depth: depth, ..Options::default() };
        let mut db = Db::open(&dir, options).expect("the package opens");
        db.analyze().expect("nothing cancels the analysis").diagnostics.iter().count()
    };
    let counts = [
        count("instantiation-depth = 12\n", None),
        count("instantiation-depth = 11\n", None),
        // The option comes first.
        count("instantiation-depth = 11\n", Some(12)),
        count("instantiation-depth = 12\n", Some(11)),
    ];
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(counts, [0, 1, 0, 1]);
}
