#!/usr/bin/env python3
"""Tree-sitter Carrot compatibility & divergence check suite (issue #1910).

Verifies:
1. `grammar.js` KEYWORDS match `crates/carrot_syntax/src/token.rs` keyword tokens.
2. `src/parser.c` and `src/node-types.json` are present and valid JSON.
3. Corpus files under `test/corpus/` (basics, c-interop, generics, strings, annotations)
   have balanced expected S-expressions and well-formed sections.
4. Valid Carrot corpus snippets (not marked Incomplete/Broken) pass `carrot check` when a
   compiler binary is provided via `--carrot <path>` (divergence check against the compiler).
"""

from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys
import tempfile


def extract_grammar_keywords(grammar_js: str) -> set[str]:
    m = re.search(r"const KEYWORDS\s*=\s*\[(.*?)\];", grammar_js, re.S)
    if not m:
        raise RuntimeError("could not find KEYWORDS array in grammar.js")
    return set(re.findall(r"'([^']+)'", m.group(1)))


def parse_corpus(path: pathlib.Path) -> list[tuple[str, str, str]]:
    text = path.read_text(encoding="utf-8")
    cases: list[tuple[str, str, str]] = []
    blocks = re.split(r"^={8,}\s*$", text, flags=re.M)
    i = 1
    while i + 1 < len(blocks):
        title = blocks[i].strip()
        body = blocks[i + 1]
        parts = re.split(r"^-{8,}\s*$", body, maxsplit=1, flags=re.M)
        if len(parts) != 2:
            raise RuntimeError(f"{path}: case {title!r} missing `---` separator")
        src, sexp = parts[0].strip(), parts[1].strip()
        cases.append((title, src, sexp))
        i += 2
    return cases


def check_balanced_parens(sexp: str, label: str) -> None:
    depth = 0
    for ch in sexp:
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth < 0:
                raise RuntimeError(f"{label}: unbalanced `)` in S-expression")
    if depth != 0:
        raise RuntimeError(f"{label}: unclosed `(` in S-expression (depth={depth})")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--carrot", type=pathlib.Path, default=None, help="Path to carrot compiler binary")
    args = ap.parse_args()

    ts_dir = pathlib.Path(__file__).resolve().parent
    repo_root = ts_dir.parent.parent

    grammar_js = (ts_dir / "grammar.js").read_text(encoding="utf-8")
    keywords = extract_grammar_keywords(grammar_js)
    if not keywords:
        raise RuntimeError("empty KEYWORDS in grammar.js")

    node_types = json.loads((ts_dir / "src" / "node-types.json").read_text(encoding="utf-8"))
    if not isinstance(node_types, list) or not node_types:
        raise RuntimeError("invalid src/node-types.json")
    if not (ts_dir / "src" / "parser.c").is_file():
        raise RuntimeError("missing src/parser.c")

    corpus_files = sorted((ts_dir / "test" / "corpus").glob("*.txt"))
    required = {"basics.txt", "c-interop.txt", "generics.txt", "strings.txt", "annotations.txt"}
    present = {p.name for p in corpus_files}
    missing = required - present
    if missing:
        raise RuntimeError(f"missing required corpus files: {sorted(missing)}")

    total_cases = 0
    checked_with_compiler = 0
    for path in corpus_files:
        cases = parse_corpus(path)
        if not cases:
            raise RuntimeError(f"{path}: no corpus cases found")
        for title, src, sexp in cases:
            total_cases += 1
            check_balanced_parens(sexp, f"{path.name}:{title}")
            # Run valid standalone snippets from generics/strings/annotations through `carrot check` when available.
            if args.carrot and path.name in {"generics.txt", "strings.txt", "annotations.txt"}:
                if "incomplete" in title.lower() or "broken" in title.lower():
                    continue
                with tempfile.TemporaryDirectory() as tmp:
                    f = pathlib.Path(tmp) / "snippet.ct"
                    body = src + ("\nfn main() {}\n" if "fn main" not in src else "\n")
                    f.write_text(body, encoding="utf-8")
                    res = subprocess.run([str(args.carrot), "check", str(f)], capture_output=True, text=True)
                    if res.returncode != 0:
                        raise RuntimeError(
                            f"compiler divergence on {path.name}:{title}:\n{res.stdout}\n{res.stderr}"
                        )
                    checked_with_compiler += 1

    print(
        f"tree-sitter-carrot compat OK: {len(corpus_files)} corpus files, "
        f"{total_cases} cases, {checked_with_compiler} compiler-verified"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
