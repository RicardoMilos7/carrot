//! Doc tests: the Carrot code blocks of `///` and `//!` comments, each compiled as its own program against the
//! documented package and run like a `test` block (`spec/test-runner.md`, "Doc tests"; issues #650, #651, #652).
//!
//! Extraction walks the same doc comments `carrot doc` reads (`carrot_syntax::docs`) and parses them with the same
//! Markdown (`carrot_doc::markdown`), and keeps every Carrot block: untagged, or tagged `carrot` or `ct`, with the
//! words after the language as attributes. The lines a hidden `# ` marker starts are compiled and never shown.
//!
//! Compatible examples are merged: each is a module of one generated program, which runs the one it is asked for
//! ([`build_merged`]). Building a doc test alone writes a one-file package: a `carrot.toml` that depends on the documented package (its
//! public API only, because a dependency sees no more) and a `src/main.ct` that holds the example, wrapped in
//! `fn main() { ... }` when it declares no `main`, with its declarations hoisted above the wrapper and its lines
//! padded so the example lands on the line of its doc comment. A failure is reported there: the compile's
//! diagnostics are rewritten from the generated file to the original one before they are shown.

use super::Outcome;
use crate::package::{self, Workspace};
use crate::{CompileOptions, EntryMode, FrontEnd, SourceOverrides, front_end, front_end_seeded, render_options};
use carrot_diag::{Diagnostic, Diagnostics, FileId, Severity, SourceMap, Span};
use carrot_doc::markdown::{self, Block, BlockLine};
use carrot_syntax::docs::{self, DocComment};
use carrot_syntax::{ast, parse as parse_ast};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The attributes of a doc block's info string (`spec/test-runner.md`, "Doc-test attributes").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DocAttrs {
    pub(super) ignore: bool,
    pub(super) no_run: bool,
    pub(super) should_panic: bool,
    pub(super) compile_fail: bool,
    pub(super) compile_fail_code: Option<String>,
    /// The example is built as a program of its own, never merged with others.
    pub(super) standalone: bool,
    /// Expected stdout from a trailing `// Output:` or `// Unordered output:` comment (#1235).
    pub(super) expected_output: Option<(String, bool)>,
}

/// One doc test: a Carrot code block of one doc comment, with everything building and reporting it need.
#[derive(Clone, Debug)]
pub(super) struct DocExample {
    /// The package whose doc comment holds the block.
    pub(super) package: String,
    /// The dotted module path of the file, as a test block's is; empty for the entry file.
    pub(super) module: String,
    /// The documented item (`Point.new`), or the file's stem for module documentation.
    pub(super) owner: String,
    /// The file as diagnostics spell it.
    pub(super) file: String,
    /// The source line of the block's opening fence.
    pub(super) line: u32,
    pub(super) attrs: DocAttrs,
    /// How the generated package reaches the documented package.
    pub(super) dep: Dep,
    /// The example's lines: as the compiler reads them, and where each one is in the original file.
    pub(super) lines: Vec<DocLine>,
    /// The byte range of the fence line's text in the original file, for a diagnostic that belongs to no line of
    /// the example (the generated `fn main` wrapper).
    pub(super) fence: (u32, u32),
    /// The original file's text, shared by every doc test of that file: it is the source map a failure renders
    /// with, and the copy a single-file target makes of itself.
    pub(super) text: Arc<String>,
}

/// What the generated package depends on.
#[derive(Clone, Debug)]
pub(super) enum Dep {
    /// A package directory with an importable root module (`src/<name>.ct` or `src/lib.ct`).
    Package(PathBuf),
    /// A single-file target: the file is copied into a package of the build directory.
    File,
    /// The package has no importable root module, or a name a manifest cannot hold, so an example cannot name it.
    None,
}

/// One line of a doc-test block: as the compiler reads it (the `# ` marker removed, the indentation kept), and its
/// byte range in the original file: the text after `///` (or `//!`) and one optional space, to the end of the line.
#[derive(Clone, Debug)]
pub(super) struct DocLine {
    pub(super) line: BlockLine,
    pub(super) lo: u32,
    pub(super) hi: u32,
}

/// What building one doc test produced.
pub(super) enum Built {
    /// A compiled example waiting for its process, with its number when the program holds several.
    Exe(PathBuf, Option<usize>),
    /// The test is decided without a process: `no_run`, `compile_fail`, or a compile failure.
    Done(Outcome),
}

// --- extraction -------------------------------------------------------------------------------------------------

/// The doc tests as test cases: the identity fields a `test` block gets, with the owner and line of the doc
/// comment in the name and the original file and line as the location.
pub(super) fn cases(examples: &[DocExample], qualify: bool) -> Vec<super::TestCase> {
    examples
        .iter()
        .map(|example| {
            let name = format!("{} (line {})", example.owner, example.line);
            let local = if example.module.is_empty() { name.clone() } else { format!("{}.{}", example.module, name) };
            let (display, path) = if qualify {
                (format!("{}::{}", example.package, name), format!("{}::{}", example.package, local))
            } else {
                (name.clone(), local.clone())
            };
            super::TestCase {
                package: example.package.clone(),
                module: example.module.clone(),
                groups: Vec::new(),
                name,
                local,
                display,
                path,
                file: example.file.clone(),
                line: example.line,
                run: super::Run::Doc(example.clone()),
                attrs: super::Attrs::of_doc(&example.attrs),
            }
        })
        .collect()
}

/// Collects the doc tests of the selected packages: every Carrot code block of every `///` and `//!` comment of
/// their source files, in module order and then in source order within a file. Warnings about a block's unknown
/// attributes, and a note about a package an example cannot import, go to standard error as they are found.
pub(super) fn collect(workspace: &Workspace, selected: &[usize]) -> Vec<DocExample> {
    let mut out = Vec::new();
    for &index in selected {
        let package = &workspace.packages[index];
        // Other packages reach this one as `use <package>` through its root module; without one an example has no
        // way to name anything of it. A single-file target is a package of one module, but only when its stem is a
        // name a manifest can hold.
        let (dep, why) = match (&package.dir, package.root_module.is_some()) {
            (Some(dir), true) => (Dep::Package(dir.clone()), None),
            (Some(_), false) => (
                Dep::None,
                Some(format!(
                    "package `{}` has no importable root module (`src/{0}.ct` or `src/lib.ct`); its doc tests cannot import it",
                    package.name
                )),
            ),
            (None, _) if package::is_ident(&package.name) => (Dep::File, None),
            (None, _) => (
                Dep::None,
                Some(format!(
                    "the file's stem `{}` is not an identifier, so it cannot be a dependency; its doc tests cannot import it",
                    package.name
                )),
            ),
        };
        let mut of_package = Vec::new();
        // The entry file of the package (`src/main.ct`, or the root module a library package starts from) has the
        // empty module path in a test's full name, exactly as a `test` block's does. The rule is the loader's
        // (`package.rs`): `src/main.ct`, then the root module, then the first module.
        let entry = if index == workspace.entry_package {
            workspace.entry_module
        } else {
            package
                .modules
                .iter()
                .position(|m| m.path.len() == 1 && m.path[0] == "main")
                .or(package.root_module)
                .unwrap_or(0)
        };
        for (module_index, module) in package.modules.iter().enumerate() {
            let Ok(text) = std::fs::read_to_string(&module.file) else { continue };
            let stem =
                module.file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "module".into());
            let path = if module_index == entry { "" } else { &module.path.join(".") };
            of_package.extend(file_examples(
                &package.name,
                path,
                &dep,
                &package::source_path_text(&module.file),
                &stem,
                text,
            ));
        }
        if let (Some(why), true) = (&why, !of_package.is_empty()) {
            eprintln!("note: {why}");
        }
        out.extend(of_package);
    }
    out
}

/// The doc tests of one source file. Pure, so the unit tests can drive it with a string.
fn file_examples(package: &str, module: &str, dep: &Dep, file: &str, stem: &str, text: String) -> Vec<DocExample> {
    let line_starts = line_starts_of(&text);
    let file_id = FileId(0);
    let mut diags = Diagnostics::default();
    let ast = parse_ast(file_id, &text, &mut diags);
    let text = Arc::new(text);
    // What every doc test of this file shares.
    let cx = FileContext { package, module, dep, file, text: &text, line_starts: &line_starts };
    let mut out = Vec::new();
    if let Some(comment) = docs::module_docs(file_id, &text) {
        out.extend(cx.comment_examples(stem, &comment));
    }
    for item in &ast.items {
        for (owner, offset) in doc_targets(&text, item) {
            if let Some(comment) = docs::doc_before(file_id, &text, offset) {
                out.extend(cx.comment_examples(&owner, &comment));
            }
        }
    }
    out
}

/// What every doc test of one file shares: the identity fields a test case needs and the text the block's lines
/// are mapped into.
struct FileContext<'a> {
    package: &'a str,
    module: &'a str,
    dep: &'a Dep,
    file: &'a str,
    text: &'a Arc<String>,
    line_starts: &'a [u32],
}

/// The places a doc comment can sit on one item: the item itself and the members its declaration holds (fields,
/// variants, methods). The owner is the name a report shows.
fn doc_targets(text: &str, item: &ast::Item) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    let name_of = |name: &ast::Ident| name.name.clone();
    let push = |out: &mut Vec<(String, u32)>, name: String, span: Span| out.push((name, span.lo));
    match item {
        ast::Item::Fn(f) => push(&mut out, name_of(&f.name), f.span),
        ast::Item::Extension(x) => {
            let recv = docs::type_name(&x.recv).unwrap_or("_");
            push(&mut out, format!("{recv}.{}", x.func.name.name), x.func.span)
        }
        ast::Item::Const(c) => push(&mut out, name_of(&c.name), c.span),
        ast::Item::ConstAssert(_) => {}
        ast::Item::Struct(s) => {
            push(&mut out, name_of(&s.name), s.span);
            for field in &s.fields {
                push(&mut out, format!("{}.{}", s.name.name, field.name.name), field.name.span);
            }
        }
        ast::Item::Enum(e) => {
            push(&mut out, name_of(&e.name), e.span);
            for variant in &e.variants {
                push(&mut out, format!("{}.{}", e.name.name, variant.name.name), variant.name.span);
            }
        }
        // The parser lowers an `error enum` before anything else sees it; the arm is here so a future change to
        // that order cannot silently drop its doc tests.
        ast::Item::ErrorEnum(e) => {
            push(&mut out, name_of(&e.name), e.span);
            for variant in &e.variants {
                push(&mut out, format!("{}.{}", e.name.name, variant.name.name), variant.name.span);
            }
        }
        ast::Item::TypeAlias(a) => push(&mut out, name_of(&a.name), a.span),
        ast::Item::Annotation(a) => {
            push(&mut out, name_of(&a.name), a.span);
            for field in &a.value.fields {
                push(&mut out, format!("{}.{}", a.name.name, field.name.name), field.name.span);
            }
        }
        ast::Item::Impl(b) => {
            // The parser adds the impl blocks a `derives (...)` clause and an `error enum` generate; their methods
            // carry no doc comment of their own.
            if docs::is_generated(text, b.span) && b.span == b.ty.span {
                return out;
            }
            let recv = docs::type_name(&b.ty).unwrap_or("_");
            // The block's own doc comment (DC2) is named after the type and the interface as written:
            // `List : Iterable<&T>`, or `List` for a block without an interface.
            let owner = match &b.interface {
                Some(iface) => {
                    let written = text.get(iface.span.lo as usize..iface.span.hi as usize).unwrap_or("_");
                    format!("{recv} : {written}")
                }
                None => recv.to_string(),
            };
            push(&mut out, owner, b.span);
            for method in &b.methods {
                push(&mut out, format!("{recv}.{}", method.name.name), method.span);
            }
        }
        ast::Item::Interface(i) => {
            push(&mut out, name_of(&i.name), i.span);
            for method in &i.methods {
                push(&mut out, format!("{}.{}", i.name.name, method.decl.name.name), method.decl.span);
            }
        }
        ast::Item::Extern(block) => {
            for decl in &block.decls {
                push(&mut out, name_of(&decl.name), decl.span);
            }
        }
        ast::Item::ExternFn(x) => push(&mut out, name_of(&x.decl.name), x.decl.span),
    }
    out
}

/// The Carrot code blocks of one doc comment, as doc tests. The Markdown is the one `carrot doc` renders with, so
/// the two agree about where a block starts and what its info string says.
impl FileContext<'_> {
    fn comment_examples(&self, owner: &str, comment: &DocComment) -> Vec<DocExample> {
        let blocks = markdown::parse(&comment.text);
        let mut code = Vec::new();
        code_blocks(&blocks, &mut code);
        let mut out = Vec::new();
        for block in code {
            let Block::Code { info, text: block_text, line } = block else {
                unreachable!("only code blocks were kept")
            };
            if !markdown::is_carrot_info(info) {
                continue;
            }
            let lines = markdown::block_lines(block_text);
            if lines.is_empty() {
                // An empty block has nothing to test.
                continue;
            }
            let (mut attrs, warnings) = parse_attrs(info);
            let fence_span = comment.lines[*line];
            let fence_line = line_of(self.line_starts, fence_span.lo);
            for warning in warnings {
                eprintln!("warning: {}:{}: {warning}", self.file, fence_line);
            }
            let (_, expected_output) = markdown::split_doc_output(block_text);
            if let Some((_, unordered)) = &expected_output
                && (attrs.no_run || attrs.compile_fail || attrs.should_panic)
            {
                let label = if *unordered { "// Unordered output:" } else { "// Output:" };
                eprintln!(
                    "warning: {}:{}: `{label}` comment is ignored on a block with `no_run`, `compile_fail`, or `should_panic`",
                    self.file, fence_line
                );
            } else {
                attrs.expected_output = expected_output;
            }
            let mut doc_lines = Vec::with_capacity(lines.len());
            for (j, content) in lines.iter().enumerate() {
                let (lo, hi) = text_range_of(comment.lines[*line + 1 + j], self.text);
                doc_lines.push(DocLine { line: content.clone(), lo, hi });
            }
            out.push(DocExample {
                package: self.package.to_string(),
                module: self.module.to_string(),
                owner: owner.to_string(),
                file: self.file.to_string(),
                line: line_of(self.line_starts, fence_span.lo),
                attrs,
                dep: self.dep.clone(),
                lines: doc_lines,
                fence: text_range_of(fence_span, self.text),
                text: self.text.clone(),
            });
        }
        out
    }
}

/// The fenced code blocks of a doc text, in document order, including the ones nested in a quote or a list.
fn code_blocks<'a>(blocks: &'a [Block], out: &mut Vec<&'a Block>) {
    for block in blocks {
        match block {
            Block::Code { .. } => out.push(block),
            Block::Quote(inner) => code_blocks(inner, out),
            Block::List { items, .. } => items.iter().for_each(|item| code_blocks(item, out)),
            _ => {}
        }
    }
}

/// Parses the attributes of a Carrot block's info string: the words after the language, comma or space separated.
/// The language is the first word before the first comma, so an untagged block writes its attributes after a
/// comma (`",no_run"`). Returns the attributes and a warning for every word that is not one.
fn parse_attrs(info: &str) -> (DocAttrs, Vec<String>) {
    let mut attrs = DocAttrs::default();
    let mut warnings = Vec::new();
    let mut words: Vec<&str> = Vec::new();
    for (index, segment) in info.split(',').enumerate() {
        let mut segment: Vec<&str> = segment.split_whitespace().collect();
        if index == 0 && !segment.is_empty() {
            // The first word of the first segment is the language, not an attribute.
            segment.remove(0);
        }
        words.extend(segment);
    }
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        match word {
            "ignore" => attrs.ignore = true,
            "no_run" => attrs.no_run = true,
            "should_panic" => attrs.should_panic = true,
            "standalone" => attrs.standalone = true,
            "compile_fail" => {
                attrs.compile_fail = true;
                if let Some(code) = words.peek().copied().filter(|code| code.starts_with('E')) {
                    if is_error_code(code) {
                        attrs.compile_fail_code = Some(code.to_string());
                    } else {
                        warnings
                            .push(format!("`compile_fail` needs an error code like E0123, got `{code}`; ignoring it"));
                    }
                    words.next();
                }
            }
            other => warnings.push(format!("unknown code-block attribute `{other}`")),
        }
    }
    (attrs, warnings)
}

/// `E` and four digits, the shape of an error code in the registry.
fn is_error_code(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() == 5 && bytes[0] == b'E' && bytes[1..].iter().all(u8::is_ascii_digit)
}

/// The byte range of one doc-comment line's text in the original file: after the `///` (or `//!`) marker and the
/// one optional space, to the end of the line.
fn text_range_of(span: Span, text: &str) -> (u32, u32) {
    let marker = span.lo as usize + 3;
    let space = usize::from(text.as_bytes().get(marker) == Some(&b' '));
    (((marker + space) as u32).min(span.hi), span.hi)
}

/// The 1-based line of a byte offset, from the file's line-start table.
fn line_of(line_starts: &[u32], offset: u32) -> u32 {
    line_starts.partition_point(|start| *start <= offset) as u32
}

fn line_starts_of(text: &str) -> Vec<u32> {
    let mut starts = vec![0u32];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(i as u32 + 1);
        }
    }
    starts
}

// --- generation -------------------------------------------------------------------------------------------------

/// The program of one doc test and how its lines map back to the doc comment.
#[derive(Debug)]
pub(super) struct Program {
    /// The generated `src/main.ct`.
    pub(super) text: String,
    /// For each generated line: the example line it holds (an index into `DocExample.lines`), or `None` for the
    /// padding, the `fn main` wrapper, and the closing brace.
    line_of: Vec<Option<usize>>,
    line_starts: Vec<u32>,
}

impl Program {
    /// The 0-based generated line of a byte offset, and the offset within that line.
    fn locate(&self, offset: u32) -> (usize, u32) {
        let line = self.line_starts.partition_point(|start| *start <= offset) - 1;
        (line, offset - self.line_starts[line])
    }
}

/// Builds the program of one doc test. The example is the whole program when it declares a `fn main`; otherwise
/// its leading declarations (the longest prefix that parses as module items) are hoisted above a `fn main` wrapper
/// that holds the remaining statements. Padding lines put the example on the line of its doc comment, so a panic
/// it raises reports the line a reader sees.
pub(super) fn generate(example: &DocExample) -> Program {
    let content: Vec<&str> = example.lines.iter().map(|line| line.line.compiled()).collect();
    let mut text = String::new();
    let mut line_of: Vec<Option<usize>> = Vec::new();
    let push = |text: &mut String, line_of: &mut Vec<Option<usize>>, content: Option<usize>, line: &str| {
        text.push_str(line);
        text.push('\n');
        line_of.push(content);
    };
    // The padding is a comment line, so the generated file stays valid above the example.
    let pad = |text: &mut String, line_of: &mut Vec<Option<usize>>, count: u32| {
        for _ in 0..count {
            text.push_str("// doc test\n");
            line_of.push(None);
        }
    };
    if content.iter().any(|line| declares_main(line)) {
        // The example is a program: its first line sits `fence` lines down, on its own source line.
        pad(&mut text, &mut line_of, example.line);
        for (j, line) in content.iter().enumerate() {
            push(&mut text, &mut line_of, Some(j), line);
        }
    } else {
        let hoisted = longest_item_prefix(&content);
        // The first statement sits on its own source line: the padding, the wrapper, then the statements.
        pad(&mut text, &mut line_of, (example.line + hoisted as u32).saturating_sub(1));
        push(&mut text, &mut line_of, None, "fn main() {");
        for (j, line) in content.iter().enumerate().skip(hoisted) {
            push(&mut text, &mut line_of, Some(j), line);
        }
        push(&mut text, &mut line_of, None, "}");
        for (j, line) in content.iter().enumerate().take(hoisted) {
            push(&mut text, &mut line_of, Some(j), line);
        }
    }
    let line_starts = line_starts_of(&text);
    Program { text, line_of, line_starts }
}

/// Whether a line of an example declares the program's entry point.
fn declares_main(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix("fn main") else { return false };
    rest.is_empty() || rest.starts_with(['(', ' ', '\t', ':'])
}

/// The longest prefix of an example's lines that parses as module items: those are hoisted above the wrapper. Zero
/// when the example is statements only.
fn longest_item_prefix(content: &[&str]) -> usize {
    for k in (1..=content.len()).rev() {
        if parses_clean(&content[..k].join("\n")) {
            return k;
        }
    }
    0
}

fn parses_clean(text: &str) -> bool {
    let mut diags = Diagnostics::default();
    parse_ast(FileId(0), text, &mut diags);
    !diags.has_errors()
}

// --- building ---------------------------------------------------------------------------------------------------

/// The most examples one program holds. A program of a few dozen examples costs little more than one example alone,
/// and a much larger one would need the memory that merging saves (`spec/test-runner.md`, "Merged doc tests").
const MAX_MERGED: usize = 48;

/// The memory one build of a merged program may need: Turnip's took about 350 MiB each and Radish's about 900.
const PROGRAM_MEMORY: u64 = 512 << 20;

/// The variable a merged program's `main` reads the number of the example to run from. It is not an argument, so an
/// example sees the arguments it would see alone.
pub(super) const DOC_TEST_INDEX: &str = "CARROT_DOC_TEST";

/// An example to build, with its position in the plan.
type Selected<'a> = (usize, &'a DocExample);

/// Built examples, by their positions in the plan.
type Results = Vec<(usize, Built)>;

/// What a build needs besides its examples.
#[derive(Clone, Copy)]
struct Setup<'a> {
    root: &'a Path,
    options: &'a CompileOptions<'a>,
    backend: (Option<crate::dev_backend::Backend>, bool, bool),
    /// Whether several programs are built at once.
    parallel: bool,
}

/// Builds the doc tests the plan selected and did not ignore: compatible examples merged into one program, the others
/// each into a program of its own, on at most `jobs` threads. `doc` holds the plan positions of those doc tests
/// and `tests` the plan itself; every build comes back as its plan position with what it produced.
pub(super) fn build(
    root: &Path,
    doc: &[usize],
    tests: &[super::Planned],
    options: &CompileOptions,
    backend: (Option<crate::dev_backend::Backend>, bool, bool),
    jobs: Option<usize>,
    stream: Option<&super::report::Stream>,
) -> Result<Results, ExitCode> {
    let selected: Vec<Selected> = doc
        .iter()
        .map(|&index| {
            let super::Run::Doc(example) = &tests[index].case.run else {
                unreachable!("a doc index points at a doc test")
            };
            (index, example)
        })
        .collect();
    // A browser's module has no environment to select an example with, and an explicit backend judges each example.
    let merging =
        !backend.2 && !crate::platform::browser() && backend.0 != Some(crate::dev_backend::Backend::Cranelift);
    let programs = group(&selected, merging);
    // A program uses several threads itself, for its checks and its code generation units, and each program holds the
    // whole package it is checked with. Half as many programs as threads keep the CPUs busy with half that memory.
    let jobs = carrot_codegen::resolve_jobs(crate::jobs_or_default(jobs)).div_ceil(2).min(programs.len()).max(1);
    let jobs = carrot_jobs::memory::workers_now(jobs, PROGRAM_MEMORY);
    let setup = Setup { root, options, backend, parallel: jobs > 1 };
    let mut results = Vec::with_capacity(doc.len());
    // Warm each package's checked-library (`.ctlib`) and compiled-archive caches sequentially before fanning out
    // to parallel workers, so a cold cache does not trigger `jobs` redundant full checks and LLVM archive builds at
    // once (issue #2009).
    let queue: Vec<&Vec<Selected>> = if jobs > 1 {
        // A program stands in the warmup choice as its first example that runs.
        let stands_in = |program: &Vec<Selected>| {
            program
                .iter()
                .find(|(_, example)| !example.attrs.no_run && !example.attrs.compile_fail)
                .unwrap_or(&program[0])
                .0
        };
        let candidates: Vec<usize> = programs.iter().map(stands_in).collect();
        let (warmup, _) = partition_warmup(&candidates, tests);
        let (first, rest): (Vec<_>, Vec<_>) = programs.iter().partition(|program| warmup.contains(&stands_in(program)));
        for program in first {
            results.extend(build_program(program, setup)?);
        }
        rest
    } else {
        programs.iter().collect()
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(results);
    let failure = std::sync::Mutex::new(None::<ExitCode>);
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(queue.len()) {
            scope.spawn(|| {
                loop {
                    let _slot = carrot_jobs::heavy_worker();
                    let slot = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(program) = queue.get(slot) else { break };
                    if failure.lock().unwrap().is_some() {
                        break;
                    }
                    match build_program(program, setup) {
                        Ok(built) => results.lock().unwrap().extend(built),
                        Err(code) => {
                            *failure.lock().unwrap() = Some(code);
                            break;
                        }
                    }
                }
            });
        }
    });
    if let Some(code) = failure.into_inner().unwrap() {
        return Err(code);
    }
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(index, _)| *index);
    // A decided test never starts a process, so its two events are emitted here, in the order of the plan whatever
    // was built with what; one that will run reports its start when the runner starts the process.
    if let Some(stream) = stream {
        for (index, built) in &results {
            if let Built::Done(outcome) = built {
                stream.test_started(&tests[*index]);
                stream.test_finished(&tests[*index], outcome);
            }
        }
    }
    Ok(results)
}

/// Sorts the examples into programs: compatible ones of one package share a program of up to [`MAX_MERGED`], and
/// every other example has its own. The programs are in the order of their first examples.
fn group<'a>(selected: &[Selected<'a>], merging: bool) -> Vec<Vec<Selected<'a>>> {
    let mut programs: Vec<Vec<Selected<'a>>> = Vec::new();
    // The program of a package that still has room.
    let mut open: std::collections::HashMap<(&str, Option<&str>), usize> = std::collections::HashMap::new();
    for &(index, example) in selected {
        if !merging || !can_merge(example) {
            programs.push(vec![(index, example)]);
            continue;
        }
        // A single file is a package of its own, whatever its name.
        let file = matches!(example.dep, Dep::File).then_some(example.file.as_str());
        let slot = *open.entry((&example.package, file)).or_insert_with(|| {
            programs.push(Vec::new());
            programs.len() - 1
        });
        programs[slot].push((index, example));
        if programs[slot].len() == MAX_MERGED {
            open.remove(&(example.package.as_str(), file));
        }
    }
    programs
}

/// Whether an example means the same as a module of a program with other examples. What a module declares is its own,
/// so equal names do not matter; what reaches beyond the module does: an implementation for a type of someone else, an
/// extension method, a C symbol, a `test` block. An example that does not parse is built alone too, for its errors.
fn can_merge(example: &DocExample) -> bool {
    if example.attrs.standalone || example.attrs.compile_fail {
        return false;
    }
    let mut diags = Diagnostics::default();
    let file = parse_ast(FileId(0), &generate(example).text, &mut diags);
    let harness =
        !file.tests.is_empty() || !file.groups.is_empty() || !file.benches.is_empty() || !file.fuzzes.is_empty();
    if diags.has_errors() || harness {
        return false;
    }
    let declared: Vec<&str> = file
        .items
        .iter()
        .filter_map(|item| match item {
            ast::Item::Struct(s) => Some(s.name.name.as_str()),
            ast::Item::Enum(e) => Some(e.name.name.as_str()),
            ast::Item::ErrorEnum(e) => Some(e.name.name.as_str()),
            _ => None,
        })
        .collect();
    file.items.iter().all(|item| match item {
        // A `main` that returns a value ends the process with it, which only a program's own `main` does. The parser
        // has already split one that returns a `Result` in two (`error_item.rs`).
        ast::Item::Fn(f) => match f.name.name.as_str() {
            "main" => f.ret.is_none() && f.params.is_empty(),
            name => name != "__carrot_main_result",
        },
        ast::Item::Impl(block) => docs::type_name(&block.ty).is_some_and(|name| declared.contains(&name)),
        ast::Item::Struct(_)
        | ast::Item::Enum(_)
        | ast::Item::ErrorEnum(_)
        | ast::Item::Interface(_)
        | ast::Item::TypeAlias(_)
        | ast::Item::Const(_)
        | ast::Item::ConstAssert(_) => true,
        ast::Item::Extension(_) | ast::Item::Annotation(_) | ast::Item::Extern(_) | ast::Item::ExternFn(_) => false,
    })
}

/// Builds the examples of one program. When they do not compile together, the ones with errors are built alone, so
/// each error is reported against its own example, and the others once more together; if that fails too, all alone.
fn build_program(program: &[Selected], setup: Setup) -> Result<Results, ExitCode> {
    let mut built = Vec::with_capacity(program.len());
    let mut alone = program.to_vec();
    if program.len() > 1 {
        let broken = match build_merged(program, setup)? {
            Ok(merged) => return Ok(merged),
            Err(broken) => broken,
        };
        let (bad, good): (Vec<Selected>, Vec<Selected>) = program.iter().partition(|(index, _)| broken.contains(index));
        if !bad.is_empty()
            && good.len() > 1
            && let Ok(merged) = build_merged(&good, setup)?
        {
            built.extend(merged);
            alone = bad;
        }
    }
    for (index, example) in alone {
        built.push((index, build_one(index, example, setup)?));
    }
    Ok(built)
}

/// Builds several examples as the modules of one program, whose `main` runs the one [`DOC_TEST_INDEX`] names. The
/// inner error holds the plan positions of the examples that have compile errors; it is empty when the program fails
/// for a reason that belongs to none of them.
fn build_merged(program: &[Selected], setup: Setup) -> Result<Result<Results, Vec<usize>>, ExitCode> {
    let started = Instant::now();
    let (first, documented) = program[0];
    let dir = setup.root.join("doc").join(format!("doctests-{first}-{}", program.len()));
    let module = |slot: usize| format!("doctest_{slot}");
    let mut files: Vec<(String, String)> =
        program.iter().enumerate().map(|(slot, (_, example))| (module(slot), generate(example).text)).collect();
    let runs = |example: &DocExample| !example.attrs.no_run;
    let mut main = String::from("use std.env\n");
    let mut arms = String::new();
    for (slot, _) in program.iter().enumerate().filter(|(_, (_, example))| runs(example)) {
        main.push_str(&format!("use {}\n", module(slot)));
        arms.push_str(&format!("        \"{slot}\" => {}.main(),\n", module(slot)));
    }
    main.push_str(&format!(
        "fn main() {{\n    match env.get(\"{DOC_TEST_INDEX}\").unwrap_or(\"\".to_string()).as_str() {{\n{arms}        _ => panic(\"no such doc test\"),\n    }}\n}}\n"
    ));
    files.push(("main".to_string(), main));
    let name = entry_name(&documented.package);
    write_package(&dir, name, documented, &files)?;
    // The pool of job slots bounds the threads of all programs together, so a merged one may use several.
    let options = doc_options(setup, setup.options.jobs);
    let front = check_package(&dir, documented, &options)?;
    let positions: Vec<Option<FileId>> =
        (0..program.len()).map(|slot| generated_file(&dir, &module(slot), &front.files)).collect();
    if front.diags.has_errors() {
        let errors: Vec<FileId> =
            front.diags.iter().filter(|d| d.severity == Severity::Error).map(|d| d.span.file).collect();
        let broken = program.iter().zip(&positions).filter(|(_, file)| file.is_some_and(|file| errors.contains(&file)));
        return Ok(Err(broken.map(|((index, _), _)| *index).collect()));
    }
    let mut exe = None;
    if program.iter().any(|(_, example)| runs(example)) {
        let shown = positions.iter().zip(program).filter_map(|(file, (_, example))| Some(((*file)?, *example)));
        // A failure to link has been printed. It may come from one example, which its own build then shows.
        match link_package(&dir, name, front, shown.collect(), setup, &options) {
            Ok(path) => exe = Some(path),
            Err(_) => return Ok(Err(Vec::new())),
        }
    }
    let duration = started.elapsed() / program.len() as u32;
    let built = program.iter().enumerate().map(|(slot, (index, example))| {
        let built = match &exe {
            Some(exe) if runs(example) => Built::Exe(exe.clone(), Some(slot)),
            _ => Built::Done(Outcome { passed: true, duration, ..Outcome::default() }),
        };
        (*index, built)
    });
    Ok(Ok(built.collect()))
}

/// Splits `doc` into one warmup example per distinct package and the remaining examples. Prefers the first runnable
/// example (neither `no_run` nor `compile_fail`) so both the `.ctlib` checked state and the compiled library
/// archive cache are populated before parallel workers start (issue #2009).
fn partition_warmup(doc: &[usize], tests: &[super::Planned]) -> (Vec<usize>, Vec<usize>) {
    let mut chosen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    let mut chosen_runnable: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for &plan_index in doc {
        let case = &tests[plan_index].case;
        let pkg = case.package.as_str();
        let runnable = !case.attrs.no_run && !case.attrs.compile_fail;
        if !chosen.contains_key(pkg) || (runnable && !chosen_runnable.contains(pkg)) {
            chosen.insert(pkg, plan_index);
            if runnable {
                chosen_runnable.insert(pkg);
            }
        }
    }
    let picked: std::collections::HashSet<usize> = chosen.into_values().collect();
    let mut warmup = Vec::with_capacity(picked.len());
    let mut rest = Vec::with_capacity(doc.len().saturating_sub(picked.len()));
    for &plan_index in doc {
        if picked.contains(&plan_index) {
            warmup.push(plan_index);
        } else {
            rest.push(plan_index);
        }
    }
    (warmup, rest)
}

/// The options a doc test's program is compiled with.
fn doc_options<'a>(setup: Setup<'a>, jobs: usize) -> CompileOptions<'a> {
    CompileOptions {
        profile_alloc: false,
        profile_cpu: false,
        emit_ir: None,
        emit: None,
        check_only: false,
        entry_append: None,
        incremental: false,
        mode: EntryMode::Build,
        emit_deps: None,
        report_clean: false,
        run_build_scripts: true,
        jobs,
        fuzz_target: None,
        verbose: setup.backend.1,
        ..setup.options.clone()
    }
}

/// Runs the front end over a generated package.
fn check_package(dir: &Path, example: &DocExample, options: &CompileOptions) -> Result<FrontEnd, ExitCode> {
    match &example.dep {
        Dep::Package(project_dir) => front_end_seeded(dir, options, &SourceOverrides::new(), project_dir),
        Dep::File | Dep::None => front_end(dir, options, &SourceOverrides::new()),
    }
}

/// The compiled file of module `name` of the generated package in `dir`.
fn generated_file(dir: &Path, name: &str, files: &[(PathBuf, bool)]) -> Option<FileId> {
    // The compiler lists canonical paths (`\\?\` on Windows, `/private/var` on macOS), so compare canonical forms.
    let wanted = dir.join("src").join(format!("{name}.ct"));
    let wanted = wanted.canonicalize().unwrap_or(wanted);
    files
        .iter()
        .position(|(path, _)| {
            path.file_name() == wanted.file_name()
                && (path == &wanted || path.canonicalize().is_ok_and(|canonical| canonical == wanted))
        })
        .map(|index| FileId(index as u32))
}

/// Generates the code of a checked package and links it. `shown` holds its files that are examples: a panic names
/// the documented file instead of the generated one, whose padding makes the line the same.
fn link_package(
    dir: &Path,
    name: &str,
    front: FrontEnd,
    shown: Vec<(FileId, &DocExample)>,
    setup: Setup,
    options: &CompileOptions,
) -> Result<PathBuf, ExitCode> {
    let FrontEnd { loaded, parsed, libraries, sources, program, rust_libs, link_workspaces: _link_workspaces, .. } =
        front;
    let mut named = SourceMap::default();
    for (id, file) in sources.iter() {
        let path = shown.iter().find(|(generated, _)| *generated == id).map(|(_, example)| example.file.clone());
        named.add_shared(path.unwrap_or_else(|| file.path.clone()), file.text.clone());
    }
    let sources = named;
    let checked = program.expect("no errors means checking produced a program");
    let exe = dir.join("program").with_extension(crate::platform::exe_extension());
    if setup.backend.2 {
        return crate::test_jit::doc(&checked, &sources, &loaded, options, &rust_libs, &exe);
    }
    let backend = setup.backend.0;
    if rust_libs.is_empty() && crate::dev_backend::try_doc(backend, &checked, &sources, &loaded, &exe, options)? {
        return Ok(exe);
    }
    if backend == Some(crate::dev_backend::Backend::Cranelift) {
        return Err(crate::cli::usage_error("test", "explicit Cranelift doc tests cannot link Rust imports"));
    }
    let libs = crate::library_code::Libraries { checked: &libraries, parsed: &parsed };
    crate::emit_program_cached(
        &checked,
        &sources,
        name,
        &exe,
        options,
        &rust_libs,
        &loaded,
        None,
        crate::Product::Program,
        Some(&libs),
        None,
    )?;
    Ok(exe)
}

/// Writes one doc test's package and compiles it.
fn build_one(slot: usize, example: &DocExample, setup: Setup) -> Result<Built, ExitCode> {
    let started = Instant::now();
    let dir = setup.root.join("doc").join(format!("doctest-{slot}"));
    let program = generate(example);
    let name = entry_name(&example.package);
    write_package(&dir, name, example, &[("main".to_string(), program.text.clone())])?;
    // One example has little to compile in parallel, so when several are built at once each uses one thread.
    let options = doc_options(setup, if setup.parallel { 1 } else { setup.options.jobs });
    let front = check_package(&dir, example, &options)?;
    let generated = generated_file(&dir, "main", &front.files)
        .expect("the generated package's entry file is among the compiled files");
    if front.diags.has_errors() {
        let elapsed = started.elapsed();
        return Ok(failed_build(example, &program, front.diags, &front.sources, generated, &options, elapsed));
    }
    if example.attrs.compile_fail {
        let note = match &example.attrs.compile_fail_code {
            Some(expected) => format!("expected the example to fail with {expected}, but it compiled"),
            None => "expected the example not to compile, but it did".to_string(),
        };
        return Ok(Built::Done(Outcome { note: Some(note), duration: started.elapsed(), ..Outcome::default() }));
    }
    if example.attrs.no_run {
        return Ok(Built::Done(Outcome { passed: true, duration: started.elapsed(), ..Outcome::default() }));
    }
    link_package(&dir, name, front, vec![(generated, example)], setup, &options).map(|exe| Built::Exe(exe, None))
}

/// The compile of a doc test failed: turn the diagnostics into its outcome. A `compile_fail` example passes when
/// the failure is the one it asks for; any other example fails with the rewritten diagnostics as its output.
fn failed_build(
    example: &DocExample,
    program: &Program,
    diags: Diagnostics,
    sources: &SourceMap,
    generated: FileId,
    options: &CompileOptions,
    duration: Duration,
) -> Built {
    let (mapped, sources) = map_diagnostics(diags, sources, generated, example, program);
    let mut codes: Vec<&str> = Vec::new();
    for diagnostic in mapped.iter().filter(|d| d.severity == Severity::Error) {
        if !codes.contains(&diagnostic.code.0) {
            codes.push(diagnostic.code.0);
        }
    }
    let stderr = mapped.render_with(&sources, &render_options(options.diagnostics, std::io::stderr().is_terminal()));
    let note = if example.attrs.compile_fail {
        match &example.attrs.compile_fail_code {
            Some(expected) if codes.contains(&expected.as_str()) => None,
            Some(expected) => Some(match codes.first() {
                Some(found) => format!("expected the example to fail with {expected}, but it failed with {found}"),
                None => format!("expected the example to fail with {expected}, but it failed without an error code"),
            }),
            None => None,
        }
    } else {
        Some("did not compile".to_string())
    };
    Built::Done(Outcome {
        passed: example.attrs.compile_fail && note.is_none(),
        stdout: Vec::new(),
        stderr: stderr.text.into_bytes(),
        note,
        duration,
        ..Outcome::default()
    })
}

/// The documented package's path as a TOML basic string. Windows separators retain their existing forward-slash
/// spelling; on POSIX a backslash is an ordinary filename character and must instead be escaped in the string.
fn dependency_path_literal(path: &Path) -> String {
    let text = path.display().to_string();
    let text = if cfg!(windows) { text.replace('\\', "/") } else { text };
    carrot_query::lockfile::quote(&text)
}

/// Writes a generated package: `carrot.toml` with the documented package as its dependency, and `modules`, each a
/// name and its text, under `src`. A single-file target is copied into a package of the build directory first.
fn write_package(dir: &Path, name: &str, example: &DocExample, modules: &[(String, String)]) -> Result<(), ExitCode> {
    let src = dir.join("src");
    let write = |path: &Path, text: &str| -> Result<(), ExitCode> {
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("error: cannot write {}: {e}", path.display());
            return Err(ExitCode::from(2));
        }
        Ok(())
    };
    let create = |dir: &Path| -> Result<(), ExitCode> {
        std::fs::create_dir_all(dir).map_err(|e| {
            eprintln!("error: cannot create {}: {e}", dir.display());
            ExitCode::from(2)
        })
    };
    let manifest = |dep: Option<(&str, &Path)>| -> String {
        let mut text = format!("[package]\nname = \"{name}\"\n");
        if let Some((dep, path)) = dep {
            text.push_str(&format!("\n[dependencies]\n{dep} = {{ path = {} }}\n", dependency_path_literal(path)));
        }
        text
    };
    match &example.dep {
        Dep::Package(dep) => {
            create(&src)?;
            write(&dir.join("carrot.toml"), &manifest(Some((&example.package, dep))))?;
        }
        Dep::File => {
            // Every program copies the file into a package of its own: the builds run in parallel, so two of them
            // must never write or read the same copy.
            let dep_dir = dir.with_file_name(format!("{}-dep", dir.file_name().unwrap_or_default().to_string_lossy()));
            create(&dep_dir.join("src"))?;
            write(&dep_dir.join("carrot.toml"), &format!("[package]\nname = \"{}\"\n", example.package))?;
            write(&dep_dir.join("src").join(format!("{}.ct", example.package)), example.text.as_str())?;
            create(&src)?;
            write(&dir.join("carrot.toml"), &manifest(Some((&example.package, &dep_dir))))?;
        }
        Dep::None => {
            create(&src)?;
            write(&dir.join("carrot.toml"), &manifest(None))?;
        }
    }
    for (name, text) in modules {
        write(&src.join(format!("{name}.ct")), text)?;
    }
    Ok(())
}

/// The generated package's name: `doctest`, unless the documented package already has that name.
fn entry_name(dep: &str) -> &'static str {
    if dep == "doctest" { "doctest_run" } else { "doctest" }
}

// --- mapping a failure back to the doc comment ------------------------------------------------------------------

/// Rewrites the diagnostics of a doc test's compile so they point at the doc comment: the generated file is
/// replaced by the original one, and a span inside the example is moved to the line of the comment it came from.
/// A span on a generated line (the wrapper, the padding) becomes the example's fence line.
fn map_diagnostics(
    diags: Diagnostics,
    sources: &SourceMap,
    generated: FileId,
    example: &DocExample,
    program: &Program,
) -> (Diagnostics, SourceMap) {
    let mut mapped = Diagnostics::default();
    for diagnostic in diags.into_vec() {
        mapped.push(map_diagnostic(diagnostic, generated, example, program));
    }
    let mut remapped = SourceMap::default();
    for (id, file) in sources.iter() {
        if id == generated {
            remapped.add(example.file.clone(), example.text.as_ref().clone());
        } else {
            remapped.add_shared(file.path.clone(), file.text.clone());
        }
    }
    (mapped, remapped)
}

fn map_diagnostic(
    mut diagnostic: Diagnostic,
    generated: FileId,
    example: &DocExample,
    program: &Program,
) -> Diagnostic {
    if diagnostic.span.file == generated {
        diagnostic.span = map_span(program, example, diagnostic.span);
    }
    for note in &mut diagnostic.notes {
        if let Some(span) = note.span
            && span.file == generated
        {
            note.span = Some(map_span(program, example, span));
        }
    }
    for label in &mut diagnostic.labels {
        if label.span.file == generated {
            label.span = map_span(program, example, label.span);
        }
    }
    for edit in diagnostic.suggestions.iter_mut().flat_map(|s| s.edits.iter_mut()) {
        if edit.span.file == generated {
            edit.span = map_span(program, example, edit.span);
        }
    }
    diagnostic.children = std::mem::take(&mut diagnostic.children)
        .into_iter()
        .map(|child| map_diagnostic(child, generated, example, program))
        .collect();
    diagnostic
}

/// Where a span of the generated file is in the original one.
fn map_span(program: &Program, example: &DocExample, span: Span) -> Span {
    let lo = map_byte(program, example, span.lo);
    let hi = if span.hi > span.lo { map_byte(program, example, span.hi - 1) + 1 } else { lo };
    Span::new(span.file, lo, hi.max(lo))
}

/// Where a byte of the generated file is in the original one. A byte on a generated line (the wrapper, the
/// padding) points at the start of the example's fence line.
fn map_byte(program: &Program, example: &DocExample, offset: u32) -> u32 {
    let (line, within) = program.locate(offset);
    // The end of the file (a diagnostic at the end of input) is past the last line: it maps like a generated line.
    let Some(Some(j)) = program.line_of.get(line).copied() else { return example.fence.0 };
    let doc_line = &example.lines[j];
    // The hidden-line marker was removed after the line's indentation, so a column past the indentation moves by
    // the marker's length.
    let indent = doc_line.line.text.len() - doc_line.line.text.trim_start().len();
    let shift = if (within as usize) >= indent { doc_line.line.hidden.len() } else { 0 };
    (doc_line.lo + within + shift as u32).min(doc_line.hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, lo: u32, hi: u32) -> DocLine {
        DocLine { line: BlockLine { text: text.to_string(), hidden: "" }, lo, hi }
    }

    fn example(lines: Vec<DocLine>, fence: (u32, u32), fence_line: u32) -> DocExample {
        DocExample {
            package: "app".to_string(),
            module: String::new(),
            owner: "owner".to_string(),
            file: "src/lib.ct".to_string(),
            line: fence_line,
            attrs: DocAttrs::default(),
            dep: Dep::None,
            lines,
            fence,
            text: Arc::new(String::new()),
        }
    }

    #[test]
    fn dependency_paths_round_trip_through_manifest_string_parser() {
        let plain = Path::new("ordinary/path");
        let tricky = Path::new("checkout-\"é, #quote");
        let backslash = Path::new(r"one\two");
        let parse = |path| carrot_query::package::parse_string(&dependency_path_literal(path)).unwrap();
        assert_eq!(parse(plain), "ordinary/path");
        assert_eq!(parse(tricky), "checkout-\"é, #quote");
        assert_eq!(parse(backslash), if cfg!(windows) { "one/two" } else { r"one\two" });
        #[cfg(windows)]
        {
            assert_eq!(parse(Path::new(r"C:\work space\é")), "C:/work space/é");
            assert_eq!(parse(Path::new(r"\\?\C:\work\é")), "//?/C:/work/é");
            assert_eq!(parse(Path::new(r"\\server\share\é")), "//server/share/é");
        }
    }

    #[test]
    fn attributes_after_the_language_word() {
        let (attrs, warnings) = parse_attrs("");
        assert_eq!(attrs, DocAttrs::default());
        assert!(warnings.is_empty());
        let (attrs, warnings) = parse_attrs("carrot");
        assert_eq!(attrs, DocAttrs::default());
        assert!(warnings.is_empty());
        let (attrs, warnings) = parse_attrs("carrot,no_run");
        assert!(attrs.no_run && warnings.is_empty());
        let (attrs, warnings) = parse_attrs("carrot no_run should_panic");
        assert!(attrs.no_run && attrs.should_panic && warnings.is_empty());
        let (attrs, warnings) = parse_attrs("ct,ignore");
        assert!(attrs.ignore && warnings.is_empty());
        // An untagged block's attributes still need their comma, because the first word is the language.
        let (attrs, _) = parse_attrs(",no_run");
        assert!(attrs.no_run);
        // `compile_fail` takes the error code that follows it.
        let (attrs, warnings) = parse_attrs("carrot,compile_fail E0123");
        assert!(attrs.compile_fail);
        assert_eq!(attrs.compile_fail_code, Some("E0123".to_string()));
        assert!(warnings.is_empty());
        let (attrs, warnings) = parse_attrs("carrot,compile_fail,no_run");
        assert!(attrs.compile_fail && attrs.no_run && attrs.compile_fail_code.is_none());
        assert!(warnings.is_empty());
        // A word that is not an attribute warns; a malformed code is consumed with its own warning.
        let (attrs, warnings) = parse_attrs("carrot,bogus");
        assert_eq!(attrs, DocAttrs::default());
        assert_eq!(warnings, ["unknown code-block attribute `bogus`".to_string()]);
        let (attrs, warnings) = parse_attrs("carrot,compile_fail E12");
        assert!(attrs.compile_fail && attrs.compile_fail_code.is_none());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("E12"));
    }

    fn merged(blocks: &[(&str, &str)]) -> Vec<Vec<usize>> {
        let examples: Vec<DocExample> = blocks
            .iter()
            .map(|(info, text)| {
                let lines = text.lines().map(|text| line(text, 0, 0)).collect();
                DocExample { attrs: parse_attrs(info).0, ..example(lines, (0, 0), 1) }
            })
            .collect();
        let selected: Vec<Selected> = examples.iter().enumerate().collect();
        let programs = group(&selected, true);
        programs.iter().map(|program| program.iter().map(|(index, _)| *index).collect()).collect()
    }

    #[test]
    fn compatible_examples_share_a_program() {
        // Equal names, a whole program, `no_run`, and `should_panic` can be modules of one program.
        let own = "struct P { x: i32 }\nP { fn new(): P { P { x: 1 } } }\nlet p = P.new()";
        let blocks = [
            ("", own),
            ("", own),
            ("", "fn main() {\n}"),
            ("carrot,no_run", "let x = 1"),
            (",should_panic", "panic(\"\")"),
        ];
        assert_eq!(merged(&blocks), [[0, 1, 2, 3, 4]]);
        let many = vec![("", "let x = 1"); MAX_MERGED + 2];
        assert_eq!(merged(&many).iter().map(Vec::len).collect::<Vec<_>>(), [MAX_MERGED, 2]);
    }

    #[test]
    fn an_example_that_reaches_beyond_its_module_is_alone() {
        for alone in [
            ("carrot,standalone", "let x = 1"),
            (",compile_fail", "let x: str = 1"),
            ("", "let x = "),
            ("", "fn main(): Result<()> { Result.Ok(()) }"),
            ("", "interface Hi { fn hi(&self): i32 }\ni32: Hi { fn hi(&self): i32 { 1 } }"),
            ("", "fn str.shout(&self): String { self.to_string() }"),
            ("", "c {\n    fn abs(x: i32): i32\n}"),
        ] {
            let blocks = [("", "let a = 1"), alone, ("", "let b = 1")];
            assert_eq!(merged(&blocks), [vec![0, 2], vec![1]], "{alone:?}");
        }
    }

    #[test]
    fn a_line_that_declares_main() {
        assert!(declares_main("fn main() {}"));
        assert!(declares_main("fn main(): i32 { 3 }"));
        assert!(declares_main("  fn main() {}"));
        assert!(!declares_main("let s = \"fn main()\""));
        assert!(!declares_main("fn main_() {}"));
        assert!(!declares_main("fn mainx() {}"));
    }

    #[test]
    fn statements_wrap_in_a_padded_main() {
        // The example's fence is on line 3, so its first statement is on line 4: the padding, the wrapper on line
        // 3, and the statements on their own lines.
        let case = example(vec![line("let x = 1", 20, 29), line("assert_eq(x, 1)", 30, 44)], (12, 17), 3);
        let program = generate(&case);
        assert_eq!(program.text, "// doc test\n// doc test\nfn main() {\nlet x = 1\nassert_eq(x, 1)\n}\n");
        assert_eq!(program.line_of, [None, None, None, Some(0), Some(1), None]);
        // A diagnostic on each statement maps back to the byte range of its doc line.
        assert_eq!(map_byte(&program, &case, program.line_starts[3]), 20);
        assert_eq!(map_byte(&program, &case, program.line_starts[4]), 30);
        // The end of the generated text (where an "unexpected end of input" points) maps to the fence.
        assert_eq!(map_byte(&program, &case, program.text.len() as u32), case.fence.0);
    }

    #[test]
    fn declarations_are_hoisted_above_the_wrapper() {
        let case = example(vec![line("fn helper(): i32 { 3 }", 10, 30), line("let x = helper()", 31, 47)], (5, 9), 1);
        let program = generate(&case);
        assert_eq!(program.text, "// doc test\nfn main() {\nlet x = helper()\n}\nfn helper(): i32 { 3 }\n");
        assert_eq!(program.line_of, [None, None, Some(1), None, Some(0)]);
    }

    #[test]
    fn a_block_that_declares_main_is_the_whole_program() {
        let case = example(vec![line("fn main() {", 4, 14), line("    run()", 15, 23), line("}", 24, 25)], (0, 3), 1);
        let program = generate(&case);
        assert_eq!(program.text, "// doc test\nfn main() {\n    run()\n}\n");
        assert_eq!(program.line_of, [None, Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn generated_lines_map_to_the_fence() {
        let case = example(vec![line("let x = 1", 20, 29)], (12, 17), 3);
        let program = generate(&case);
        // The `fn main() {` wrapper and the closing brace point at the fence line, the statement at its doc line.
        assert_eq!(map_byte(&program, &case, program.line_starts[2]), 12);
        assert_eq!(map_byte(&program, &case, program.line_starts[4]), 12);
        let span = map_span(&program, &case, Span::new(FileId(0), program.line_starts[3], program.line_starts[3] + 3));
        assert_eq!((span.lo, span.hi), (20, 23));
    }

    #[test]
    fn hidden_lines_keep_their_marker_for_the_mapping() {
        // The compiled line lost two bytes; a diagnostic in it moves right by them.
        let mut hidden = line("use app.{Point}", 40, 55);
        hidden.line = BlockLine { text: "use app.{Point}".to_string(), hidden: "# " };
        let case = example(vec![hidden], (30, 34), 2);
        let program = generate(&case);
        // The line is a `use`, so it is hoisted below the wrapper: the fifth generated line.
        assert_eq!(
            program.text,
            "// doc test
// doc test
fn main() {
}
use app.{Point}
"
        );
        let at = map_byte(&program, &case, program.line_starts[4] + 4);
        assert_eq!(at, 40 + 4 + 2);
    }

    #[test]
    fn extraction_walks_items_and_module_docs() {
        let text = "//! The module.\n//!\n//! ```carrot\n//! let setup = 1\n//! ```\n\n\
                    /// Adds one.\n///\n/// ```\n/// # use app.{add}\n/// assert_eq(add(1), 2)\n/// ```\nfn add(a: i32): i32 { a + 1 }\n\n\
                    /// ```ignore\n/// never compiled\n/// ```\n/// ```text\n/// plain\n/// ```\nfn quiet() {}\n";
        let cases = file_examples("app", "", &Dep::None, "src/lib.ct", "lib", text.to_string());
        let names: Vec<(&str, u32, usize, &str, bool)> = cases
            .iter()
            .map(|case| {
                (
                    case.owner.as_str(),
                    case.line,
                    case.lines.len(),
                    case.lines[0].line.compiled(),
                    case.lines[0].line.is_hidden(),
                )
            })
            .collect();
        assert_eq!(names, [("lib", 3, 1, "let setup = 1", false), ("add", 9, 2, "use app.{add}", true),]);
        // The hidden line keeps its marker for the mapping and its compiled form for the program.
        assert_eq!(cases[1].lines[0].line.hidden, "# ");
        assert_eq!(cases[1].lines[1].line.compiled(), "assert_eq(add(1), 2)");
    }

    #[test]
    fn the_longest_item_prefix_is_hoisted() {
        assert_eq!(longest_item_prefix(&["let x = 1"]), 0);
        assert_eq!(longest_item_prefix(&["struct P { x: i32 }"]), 1);
        assert_eq!(longest_item_prefix(&["fn h(): i32 { 3 }", "let x = h()"]), 1);
        assert_eq!(longest_item_prefix(&["use app.{P}", "struct P { x: i32 }", "let p = P { x: 1 }"]), 2);
    }

    #[test]
    fn the_generated_package_names_avoid_the_dependency() {
        assert_eq!(entry_name("app"), "doctest");
        assert_eq!(entry_name("doctest"), "doctest_run");
    }

    #[test]
    fn warmup_picks_first_runnable_example_per_package() {
        let planned = |pkg: &str, no_run: bool, compile_fail: bool| super::super::Planned {
            case: super::super::TestCase {
                package: pkg.to_string(),
                module: String::new(),
                groups: Vec::new(),
                name: String::new(),
                local: String::new(),
                display: String::new(),
                path: String::new(),
                file: String::new(),
                line: 1,
                run: super::super::Run::Doc(example(Vec::new(), (0, 0), 1)),
                attrs: super::super::Attrs { no_run, compile_fail, ..super::super::Attrs::default() },
            },
            ignored: false,
            timeout: None,
        };
        let tests = vec![
            planned("a", true, false),  // 0: no_run
            planned("a", false, false), // 1: first runnable for `a`
            planned("a", false, false), // 2: rest
            planned("b", false, true),  // 3: compile_fail (only option for `b`)
        ];
        let (warmup, rest) = partition_warmup(&[0, 1, 2, 3], &tests);
        assert_eq!(warmup, [1, 3]);
        assert_eq!(rest, [0, 2]);
    }
}
