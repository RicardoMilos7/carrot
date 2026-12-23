//! Suppression comments (`spec/lint.md`, LN6-LN8):
//!
//! ```text
//! // lint: allow(unused_variables, dead_code)      on its own line: the next item, statement, or match arm
//! let x = 1  // lint: allow(unused_variables)       after code: that line
//! // lint: allow-file(non_snake_case)               anywhere: the whole file
//! ```
//!
//! The lexer drops comments, so they are read from the gaps between tokens: a gap holds only whitespace and
//! comments, and a `//` inside a string is part of a token and never seen.

use crate::registry::{Config, Lint};
use crate::walk::{Visit, for_each_fn, item_span, walk_block, walk_expr};
use carrot_diag::{Diagnostics, FileId, Span};
use carrot_syntax::ast::*;

/// One suppression or expectation: the lints it names (`all` means every lint), the byte range it covers,
/// and optional expectation metadata (`is_expect`, `reason`, `until`, fulfillment tracking; issue #1911).
struct Rule {
    lints: Vec<String>,
    all: bool,
    lo: u32,
    hi: u32,
    is_expect: bool,
    comment_span: Span,
    reason: Option<String>,
    until: Option<String>,
    /// Tracks which lints in `lints` (or any lint when `all`) were actually matched by a finding.
    matched: Vec<bool>,
    matched_any: bool,
}

/// The suppressions and expectations of one file.
#[derive(Default)]
pub struct Suppressions {
    rules: Vec<Rule>,
}

impl Suppressions {
    /// Whether a diagnostic of `lint` whose primary span is `span` is suppressed or fulfilled by an `expect`.
    pub fn covers(&mut self, lint: Lint, span: Span) -> bool {
        self.covers_name(lint.name(), span)
    }

    /// [`Self::covers`] by name, for a built-in or a custom lint. Records fulfillment on the matching `expect`
    /// rule (innermost matching rule first for nested scopes).
    pub fn covers_name(&mut self, name: &str, span: Span) -> bool {
        let mut best_idx: Option<usize> = None;
        let mut best_len: u32 = u32::MAX;
        for (i, r) in self.rules.iter().enumerate() {
            let matches_lint = r.all || r.lints.iter().any(|l| l == name);
            let in_range = span.lo >= r.lo && span.lo < r.hi.max(r.lo + 1);
            if matches_lint && in_range {
                let len = r.hi.saturating_sub(r.lo);
                if len <= best_len {
                    best_len = len;
                    best_idx = Some(i);
                }
            }
        }
        if let Some(idx) = best_idx {
            let r = &mut self.rules[idx];
            r.matched_any = true;
            if let Some(pos) = r.lints.iter().position(|l| l == name) {
                r.matched[pos] = true;
            }
            return true;
        }
        false
    }

    /// Reports unfulfilled (stale) and version-expired `// lint: expect(...)` directives (issue #1911).
    pub fn report_expectations(&self, current_version: &str, diags: &mut Diagnostics) {
        for r in &self.rules {
            if !r.is_expect {
                continue;
            }
            let reason_suffix = match &r.reason {
                Some(reason) if !reason.is_empty() => format!(" (reason: \"{reason}\")"),
                _ => String::new(),
            };
            if let Some(until) = &r.until
                && version_expired(current_version, until)
            {
                let d = diags.warning(
                    EXPIRED_EXPECT_CODE,
                    r.comment_span,
                    format!(
                        "lint expectation expired at version `{until}` (current: `{current_version}`){reason_suffix}"
                    ),
                );
                d.help("resolve the underlying lint and remove the expired expectation, or renew `until` with an updated reason");
            }
            if r.all {
                if !r.matched_any {
                    let d = diags.warning(
                        UNFULFILLED_EXPECT_CODE,
                        r.comment_span,
                        format!("unfulfilled lint expectation for `all`: no lint was emitted{reason_suffix}"),
                    );
                    d.suggest_safe(r.comment_span, "remove stale lint expectation", "");
                }
            } else {
                for (lint, &hit) in r.lints.iter().zip(r.matched.iter()) {
                    if !hit {
                        let d = diags.warning(
                            UNFULFILLED_EXPECT_CODE,
                            r.comment_span,
                            format!("unfulfilled lint expectation for `{}`: lint was not emitted{reason_suffix}", lint),
                        );
                        if r.lints.len() == 1 {
                            d.suggest_safe(r.comment_span, "remove stale lint expectation", "");
                        } else {
                            d.help(format!(
                                "remove `{}` from this expectation while keeping the reason for remaining lints",
                                lint
                            ));
                        }
                    }
                }
            }
        }
    }
}

/// Parses a `major.minor.patch` version triple for expiration checks.
fn parse_semver_triple(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.trim().split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").split('-').next()?.parse::<u64>().ok()?;
    Some((major, minor, patch))
}

/// Returns true when `current >= until`.
fn version_expired(current: &str, until: &str) -> bool {
    match (parse_semver_triple(current), parse_semver_triple(until)) {
        (Some(cur), Some(exp)) => cur >= exp,
        _ => false,
    }
}

/// A suppression or expectation comment found in a gap.
struct Comment {
    /// Byte offset of the comment's first character.
    lo: usize,
    /// Byte offset of the comment's end.
    hi: usize,
    lints: Vec<String>,
    file_wide: bool,
    is_expect: bool,
    reason: Option<String>,
    until: Option<String>,
}

/// Reads the suppressions of `file`. Names that are not lints become warnings in `problems`.
#[cfg(test)]
pub fn read(file: FileId, text: &str, ast: &File, problems: &mut Diagnostics) -> Suppressions {
    let config = Config::default();
    read_with_config(file, text, ast, &config, problems)
}

/// Reads the suppressions of `file`, accepting the custom lints declared in `config` as known names.
pub fn read_with_config(
    file: FileId,
    text: &str,
    ast: &File,
    config: &Config,
    problems: &mut Diagnostics,
) -> Suppressions {
    let mut scratch = Diagnostics::default();
    let lexed = carrot_syntax::lexer::lex(file, text, &mut scratch);
    let mut comments = Vec::new();
    let mut cursor = 0usize;
    for token in &lexed.tokens {
        let (lo, hi) = (token.span.lo as usize, token.span.hi as usize);
        if lo >= cursor && lo <= text.len() {
            scan_gap(text, cursor, lo, &mut comments);
        }
        cursor = cursor.max(hi);
    }
    scan_gap(text, cursor, text.len(), &mut comments);
    if comments.is_empty() {
        return Suppressions::default();
    }

    let nodes = node_spans(ast);
    let mut rules = Vec::new();
    for comment in comments {
        let comment_span = Span::new(file, comment.lo as u32, comment.hi as u32);
        let mut lints = Vec::new();
        let mut all = false;
        for name in &comment.lints {
            if name == "all" {
                all = true;
            } else if let Some(lint) = Lint::from_name(name) {
                lints.push(lint.name().to_string());
            } else if config.is_custom(name) {
                lints.push(name.clone());
            } else {
                problems.warning(
                    UNKNOWN_LINT_CODE,
                    comment_span,
                    format!("unknown lint `{name}` in a suppression comment (`carrot lint --list` shows every lint)"),
                );
            }
        }
        if comment.is_expect {
            let missing_reason = comment.reason.as_deref().is_none_or(|r| r.trim().is_empty());
            if missing_reason {
                let d = problems.warning(
                    MISSING_REASON_CODE,
                    comment_span,
                    "lint expectation requires a non-empty `reason = \"...\"`",
                );
                d.help("explain why this lint is expected, e.g. `// lint: expect(unused_variables, reason = \"...\")`");
            }
        }
        let (lo, hi) = if comment.file_wide {
            (0, u32::MAX)
        } else if let Some(range) = trailing_range(text, comment.lo) {
            range
        } else {
            next_unit(text, comment.lo, &nodes)
        };
        let matched = vec![false; lints.len()];
        rules.push(Rule {
            lints,
            all,
            lo,
            hi,
            is_expect: comment.is_expect,
            comment_span,
            reason: comment.reason,
            until: comment.until,
            matched,
            matched_any: false,
        });
    }
    Suppressions { rules }
}

/// The code of the warning for an unknown lint name; it is not one of the configurable lints.
pub const UNKNOWN_LINT_CODE: carrot_diag::Code = carrot_diag::Code("L0000");
/// The code for an unfulfilled (stale) `// lint: expect(...)` directive (issue #1911).
pub const UNFULFILLED_EXPECT_CODE: carrot_diag::Code = carrot_diag::Code("L0000");
/// The code for a version-expired `// lint: expect(..., until = "...")` directive (issue #1911).
pub const EXPIRED_EXPECT_CODE: carrot_diag::Code = carrot_diag::Code("L0000");
/// The code for an `// lint: expect(...)` directive missing a required `reason = "..."` (issue #1911).
pub const MISSING_REASON_CODE: carrot_diag::Code = carrot_diag::Code("L0000");

/// Finds the suppression comments in `text[from..to]`, which holds only whitespace and comments.
fn scan_gap(text: &str, from: usize, to: usize, out: &mut Vec<Comment>) {
    let bytes = text.as_bytes();
    let mut i = from;
    while i + 1 < to {
        if bytes[i] == b'/' && bytes[i + 1] == b'/' {
            let end = text[i..to].find('\n').map_or(to, |n| i + n);
            parse_comment(&text[i + 2..end], i, end, out);
            i = end;
        } else if bytes[i] == b'/' && bytes[i + 1] == b'*' {
            let end = text[i + 2..to].find("*/").map_or(to, |n| i + 2 + n);
            let hi = (end + 2).min(to);
            parse_comment(&text[i + 2..end], i, hi, out);
            i = hi;
        } else {
            i += 1;
        }
    }
}

fn split_args_preserving_quotes(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut escape = false;
    for ch in input.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            cur.push(ch);
            escape = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            cur.push(ch);
            continue;
        }
        if ch == ',' && !in_quotes {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }
    parts
}

fn unquote(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') { s[1..s.len() - 1].to_string() } else { s.to_string() }
}

fn find_closing_paren(s: &str) -> Option<usize> {
    let mut in_quotes = false;
    let mut escape = false;
    for (idx, ch) in s.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escape = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if ch == ')' && !in_quotes {
            return Some(idx);
        }
    }
    None
}

fn parse_comment(body: &str, lo: usize, hi: usize, out: &mut Vec<Comment>) {
    // `///` doc comments carry one more slash.
    let body = body.trim_start_matches('/').trim();
    let Some(rest) = body.strip_prefix("lint:") else { return };
    let rest = rest.trim();
    let (file_wide, is_expect, rest) = if let Some(r) = rest.strip_prefix("allow-file") {
        (true, false, r)
    } else if let Some(r) = rest.strip_prefix("allow") {
        (false, false, r)
    } else if let Some(r) = rest.strip_prefix("expect-file") {
        (true, true, r)
    } else if let Some(r) = rest.strip_prefix("expect") {
        (false, true, r)
    } else {
        return;
    };
    let rest = rest.trim_start();
    let Some(rest) = rest.strip_prefix('(') else { return };
    let Some(close) = find_closing_paren(rest) else { return };
    let mut lints = Vec::new();
    let mut reason = None;
    let mut until = None;
    for part in split_args_preserving_quotes(&rest[..close]) {
        if let Some((k, v)) = part.split_once('=') {
            let key = k.trim();
            if key == "reason" {
                reason = Some(unquote(v));
                continue;
            }
            if key == "until" {
                until = Some(unquote(v));
                continue;
            }
        }
        lints.push(part);
    }
    if !lints.is_empty() {
        out.push(Comment { lo, hi, lints, file_wide, is_expect, reason, until });
    }
}

/// A comment that follows code on its line covers that line.
fn trailing_range(text: &str, comment_lo: usize) -> Option<(u32, u32)> {
    let line_start = text[..comment_lo].rfind('\n').map_or(0, |n| n + 1);
    if text[line_start..comment_lo].trim().is_empty() {
        return None;
    }
    let line_end = text[comment_lo..].find('\n').map_or(text.len(), |n| comment_lo + n);
    Some((line_start as u32, line_end as u32))
}

/// A comment on its own line covers the next item, statement, or match arm: the largest node that starts on the first
/// line of code after the comment. With no such node it covers that line.
fn next_unit(text: &str, comment_lo: usize, nodes: &[(u32, u32)]) -> (u32, u32) {
    let mut line_start = text[comment_lo..].find('\n').map_or(text.len(), |n| comment_lo + n + 1);
    // Skip blank lines and further comment lines: stacked comments all describe the same unit.
    loop {
        if line_start >= text.len() {
            return (text.len() as u32, text.len() as u32);
        }
        let line_end = text[line_start..].find('\n').map_or(text.len(), |n| line_start + n);
        let line = text[line_start..line_end].trim_start();
        if line.is_empty() || line.starts_with("//") || line.starts_with("/*") {
            line_start = (line_end + 1).min(text.len());
            if line_end >= text.len() {
                return (text.len() as u32, text.len() as u32);
            }
            continue;
        }
        let line_end = line_end as u32;
        let line_start = line_start as u32;
        let best =
            nodes.iter().filter(|(lo, _)| *lo >= line_start && *lo < line_end).max_by_key(|(lo, hi)| (hi - lo, *hi));
        return match best {
            Some((lo, hi)) => (line_start.min(*lo), (*hi).max(line_end)),
            None => (line_start, line_end),
        };
    }
}

/// The spans of everything a comment can introduce: items, methods, fields, parameters, statements, and arms.
fn node_spans(ast: &File) -> Vec<(u32, u32)> {
    struct Nodes(Vec<(u32, u32)>);
    impl Visit for Nodes {
        fn stmt(&mut self, s: &Stmt) {
            match s {
                Stmt::Let { span, .. } => self.0.push((span.lo, span.hi)),
                Stmt::Expr(e) => self.0.push((e.span.lo, e.span.hi)),
            }
            crate::walk::walk_stmt(self, s);
        }
        fn expr(&mut self, e: &Expr) {
            if let ExprKind::Match(_, arms) = &e.kind {
                for arm in arms {
                    self.0.push((arm.span.lo, arm.span.hi));
                }
            }
            walk_expr(self, e);
        }
        fn block(&mut self, b: &Block) {
            walk_block(self, b);
        }
    }
    let mut nodes = Nodes(Vec::new());
    for item in &ast.items {
        let span = item_span(item);
        nodes.0.push((span.lo, span.hi));
        match item {
            Item::Struct(s) => {
                nodes.0.extend(s.fields.iter().map(|f| (f.name.span.lo, f.ty.span.hi)));
            }
            Item::Enum(e) => {
                for v in &e.variants {
                    nodes.0.push((v.name.span.lo, v.name.span.hi));
                    if let VariantKind::Struct(fields) = &v.kind {
                        nodes.0.extend(fields.iter().map(|f| (f.name.span.lo, f.ty.span.hi)));
                    }
                }
            }
            Item::Extern(b) => nodes.0.extend(b.decls.iter().map(|d| (d.span.lo, d.span.hi))),
            _ => {}
        }
    }
    for_each_fn(ast, &|_| false, &mut |_, f| {
        nodes.0.push((f.span.lo, f.span.hi));
        for p in &f.params {
            nodes.0.push((p.span.lo, p.span.hi));
        }
        nodes.block(&f.body);
    });
    for u in &ast.uses {
        nodes.0.push((u.span.lo, u.span.hi));
    }
    for c in ast.items.iter().filter_map(|i| if let Item::Const(c) = i { Some(c) } else { None }) {
        nodes.expr(&c.value);
    }
    nodes.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(src: &str) -> (Suppressions, Diagnostics) {
        let mut diags = Diagnostics::default();
        let mut parse_diags = Diagnostics::default();
        let ast = carrot_syntax::parse(FileId(0), src, &mut parse_diags);
        assert!(!parse_diags.has_errors(), "the test source parses");
        let s = read(FileId(0), src, &ast, &mut diags);
        (s, diags)
    }

    fn at(src: &str, needle: &str) -> Span {
        let lo = src.find(needle).expect("needle") as u32;
        Span::new(FileId(0), lo, lo + needle.len() as u32)
    }

    #[test]
    fn a_comment_on_its_own_line_covers_the_next_item() {
        let src = "// lint: allow(dead_code)\nfn first() {\n    let a = 1\n}\nfn second() {\n    let b = 2\n}\n";
        let (mut s, _) = rules(src);
        assert!(s.covers(Lint::DeadCode, at(src, "let a")));
        assert!(!s.covers(Lint::DeadCode, at(src, "let b")));
        assert!(!s.covers(Lint::UnusedMut, at(src, "let a")));
    }

    #[test]
    fn a_trailing_comment_covers_its_line() {
        let src = "fn f() {\n    let a = 1 // lint: allow(unused_variables)\n    let b = 2\n}\n";
        let (mut s, _) = rules(src);
        assert!(s.covers(Lint::UnusedVariables, at(src, "a = 1")));
        assert!(!s.covers(Lint::UnusedVariables, at(src, "b = 2")));
    }

    #[test]
    fn a_file_comment_covers_everything_and_all_names_every_lint() {
        let src = "// lint: allow-file(non_snake_case)\nfn f() {}\n// lint: allow(all)\nfn g() {}\n";
        let (mut s, _) = rules(src);
        assert!(s.covers(Lint::NonSnakeCase, at(src, "f()")));
        assert!(!s.covers(Lint::DeadCode, at(src, "f()")));
        assert!(s.covers(Lint::DeadCode, at(src, "g()")));
    }

    #[test]
    fn a_marker_inside_a_string_is_not_a_comment() {
        let src = "fn f() {\n    let s = \"// lint: allow(all)\"\n    let t = 1\n}\n";
        let (mut s, d) = rules(src);
        assert!(!s.covers(Lint::DeadCode, at(src, "let t")));
        assert!(d.is_empty());
    }

    #[test]
    fn an_unknown_name_is_reported() {
        let (_, d) = rules("// lint: allow(no_such_lint)\nfn f() {}\n");
        assert_eq!(d.len(), 1);
        assert_eq!(d.iter().next().unwrap().code, UNKNOWN_LINT_CODE);
    }

    #[test]
    fn a_match_arm_comment_covers_that_arm() {
        let src = "fn f(x: i32) {\n    match x {\n        1 => {}\n        // lint: allow(else_on_local_enum)\n        else => {}\n    }\n}\n";
        let (mut s, _) = rules(src);
        assert!(s.covers(Lint::ElseOnLocalEnum, at(src, "else =>")));
        assert!(!s.covers(Lint::ElseOnLocalEnum, at(src, "1 =>")));
    }

    #[test]
    fn reasoned_expect_handles_satisfied_stale_expired_nested_and_missing_reason() {
        // Satisfied expectation with future expiration emits no diagnostics.
        let src_ok = "// lint: expect(unused_variables, reason = \"FFI placeholder\", until = \"99.0.0\")\nfn f() {\n    let a = 1\n}\n";
        let (mut s, mut d) = rules(src_ok);
        assert!(d.is_empty());
        assert!(s.covers(Lint::UnusedVariables, at(src_ok, "let a")));
        s.report_expectations("0.11.0", &mut d);
        assert!(d.is_empty());

        // Stale (unfulfilled) expectation emits warning with safe removal suggestion.
        let src_stale = "// lint: expect(dead_code, reason = \"old shim\")\nfn live() {}\n";
        let (s, mut d) = rules(src_stale);
        s.report_expectations("0.11.0", &mut d);
        assert_eq!(d.len(), 1);
        let stale_diag = d.iter().next().unwrap();
        assert!(stale_diag.message.contains("unfulfilled lint expectation"));
        assert!(stale_diag.message.contains("old shim"));
        assert!(!stale_diag.suggestions.is_empty());

        // Expired expectation emits expiration diagnostic citing reason.
        let src_exp = "// lint: expect(unused_variables, reason = \"remove after 0.10\", until = \"0.10.0\")\nfn f() {\n    let a = 1\n}\n";
        let (mut s, mut d) = rules(src_exp);
        assert!(s.covers(Lint::UnusedVariables, at(src_exp, "let a")));
        s.report_expectations("0.11.0", &mut d);
        assert_eq!(d.len(), 1);
        assert!(d.iter().next().unwrap().message.contains("expired at version `0.10.0`"));

        // Missing reason is rejected.
        let (_, d) = rules("// lint: expect(dead_code)\nfn f() {}\n");
        assert_eq!(d.len(), 1);
        assert!(d.iter().next().unwrap().message.contains("requires a non-empty `reason"));

        // Nested expectations: inner fulfills inner, leaving outer unfulfilled if only inner fires.
        let src_nested = "// lint: expect(unused_variables, reason = \"outer\")\nfn f() {\n    // lint: expect(unused_variables, reason = \"inner\")\n    let a = 1\n}\n";
        let (mut s, mut d) = rules(src_nested);
        assert!(s.covers(Lint::UnusedVariables, at(src_nested, "let a")));
        s.report_expectations("0.11.0", &mut d);
        assert_eq!(d.len(), 1);
        assert!(d.iter().next().unwrap().message.contains("outer"));

        // Trailing explanatory prose with parentheses after `allow(...)` must not confuse the parser.
        let src_note =
            "fn f() {\n    // lint: allow(unused_mut): calling FnMut needs mut (#1158)\n    let mut x = 1\n}\n";
        let (mut s, d) = rules(src_note);
        assert!(d.is_empty(), "unexpected diagnostics: {:?}", d.iter().map(|x| &x.message).collect::<Vec<_>>());
        assert!(s.covers(Lint::UnusedMut, at(src_note, "let mut x")));
    }
}
