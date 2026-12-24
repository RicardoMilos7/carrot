//! The memory checks run on several threads (`spec/query.md`, QL3), and what they find does not depend on how many.
//! One test, because the number of threads is the process's.

mod common;

use carrot_query::{Db, Options};
use common::render;

/// A program whose return origins need several passes: `view_n` calls the function after it, so each pass carries the
/// origin of the last one a step back. Some bodies move twice, and some return a view of a local.
fn program(functions: usize) -> String {
    let mut text =
        String::from("struct Item {\n    name: String,\n}\n\nfn take(own item: Item) {\n}\n\nfn main() {\n}\n");
    for n in 0..functions {
        let next = if n % 10 == 9 { "&item.name".to_string() } else { format!("view_{}(item)", n + 1) };
        text += &format!("\nfn view_{n}(item: &Item): &String {{\n    {next}\n}}\n");
        text += &format!("\nfn hub_{n}(item: &Item): usize {{\n    view_{n}(item).len() + view_0(item).len()\n}}\n");
        if n % 7 == 0 {
            text += &format!(
                "\nfn twice_{n}() {{\n    let item = Item {{ name: \"a\".to_string() }}\n    take(item)\n    take(item)\n}}\n"
            );
            text += &format!(
                "\nfn dangling_{n}(): &String {{\n    let item = Item {{ name: \"a\".to_string() }}\n    view_{n}(&item)\n}}\n"
            );
        }
    }
    text
}

#[test]
fn the_memory_checks_find_the_same_on_any_number_of_threads() {
    let text = program(300);
    let run = |jobs: usize| {
        let options = Options { jobs, ..Options::default() };
        let mut db = Db::from_files(&[("main.ct", &text)], options).expect("the program opens");
        let analysis = db.analyze().expect("nothing cancels it");
        let origins: Vec<_> = (analysis.program.iter())
            .flat_map(|p| p.functions.made().map(|(i, f)| (f.name.clone(), p.signatures[i].ret_origins.clone())))
            .collect();
        (render(&db, &analysis), origins)
    };
    let (report, origins) = run(1);
    assert_eq!(report.matches("error[E0100]").count(), 43, "{report}");
    assert_eq!(report.matches("error[E0122]").count(), 43, "{report}");
    assert!(origins.iter().any(|(name, from)| name.ends_with("view_0") && *from == [0]), "the origins are compared");
    for jobs in [2, 8] {
        let (other, others) = run(jobs);
        assert_eq!(other, report, "{jobs} threads");
        assert_eq!(others, origins, "{jobs} threads");
    }
}
