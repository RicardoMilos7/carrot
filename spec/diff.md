# Text diffing and patches (`diff`)

The official `diff` package provides sequence diffing over any `Eq` element, line/word/character text diffs, unified
and inline (word-level) diff rendering with optional ANSI color, and unified patch parsing, formatting, and application
with fuzz and offset handling (issue #585).

Load it with `use diff` (no `[dependencies]` entry needed):

```carrot
use diff.{Algorithm, apply_patch_text, unified_diff}

fn main() {
    let old = "alpha\nbeta\ngamma\n"
    let new = "alpha\nBETA\ngamma\n"
    let patch = unified_diff(old, new)
    assert_eq(apply_patch_text(old, patch.as_str()).unwrap().as_str(), new)
}
```

## DF1. Core types

- `enum Algorithm : Copy, Clone, Eq, Debug { Myers, Patience, Histogram }`
- `enum Tag : Copy, Clone, Eq, Debug { Equal, Delete, Insert }`
- `enum DiffOp : Copy, Clone, Eq, Debug`:
  - `Equal { old_start: usize, new_start: usize, len: usize }`
  - `Delete { old_start: usize, len: usize }`
  - `Insert { new_start: usize, len: usize }`
- `enum Change<T> : Clone, Eq, Debug { Equal(T), Delete(T), Insert(T) }`
- `struct InlineSpan : Clone, Eq, Debug { tag: Tag, text: String }`

## DF2. Sequence algorithms

All sequence functions take slices `[T]` and require only `T : Eq` (no `Hash` bound):

- `diff<T : Eq>(old: [T], new: [T], algorithm: Algorithm): List<DiffOp>`
- `myers<T : Eq>(old: [T], new: [T]): List<DiffOp>` — linear-space divide-and-conquer Myers shortest edit script.
- `patience<T : Eq>(old: [T], new: [T]): List<DiffOp>` — anchors on elements unique to both subranges ordered by
  longest increasing subsequence, recursively diffing gaps and falling back to Myers when no unique anchors exist.
- `histogram<T : Eq>(old: [T], new: [T]): List<DiffOp>` — splits on the longest matching run containing a
  lowest-occurrence common element (capped at `64`), falling back to Myers when no suitable anchor exists.
- `changes<T : Eq + Clone>(old: [T], new: [T], algorithm: Algorithm): List<Change<T>>`

Returned `DiffOp` lists satisfy these invariants:

1. Every operation has `len > 0`.
2. `old_start` ranges partition `0..old.len()` strictly in order without gaps or overlaps.
3. `new_start` ranges partition `0..new.len()` strictly in order without gaps or overlaps.
4. Adjacent operations of the same tag are coalesced, and inside every changed hunk `Delete` precedes `Insert`.
5. Reconstructing `new` from `old` and the ops yields `new` verbatim.

## DF3. Text helpers

- `split_lines_keep_ends(text: str): List<String>` retains each line's trailing `\n` (and leaves a missing trailing
  newline unmarked) so unified diffs and patches are lossless.
- `split_lines(text: str): List<String>` strips trailing `\n` and `\r\n`.
- `split_words(text: str): List<String>` tokenizes losslessly into alphanumeric/underscore runs, whitespace runs, and
  single punctuation characters.
- `diff_line_ops`, `diff_lines`, `diff_lines_with`, `diff_words`, `diff_words_with`, `diff_chars`, and
  `diff_chars_with` wrap the sequence algorithms. Line and word helpers intern tokens to `usize` IDs before running
  the diff algorithm.

## DF4. Unified diff rendering

- `UnifiedOptions`: `algorithm` (default `Myers`), `context` (default `3`), `from_file` (default `"a"`), `to_file`
  (default `"b"`), and `color` (default `false`), with fluent builders `with_algorithm`, `with_context`, and
  `with_color`.
- `unified_diff(old: str, new: str): String` and `unified_diff_with(old: str, new: str, opts: &UnifiedOptions): String`.
- Equal inputs return `""`.
- Empty-side hunks use 0-based start (`@@ -0,0 +1,N @@` or `@@ -1,N +0,0 @@`).
- Lines missing a trailing `\n` emit `\ No newline at end of file`.
- Adjacent changes within `2 * context` equal lines merge into one hunk.
- When `color` is `true`, headers use ANSI bold (`1`), hunk headers cyan (`36`), deletions red (`31`), and insertions
  green (`32`).

## DF5. Inline (word-level) rendering

- `InlineOptions`: `algorithm` (default `Myers`), `context` (default `3`), and `color` (default `false`).
- `inline_spans(old: str, new: str, algorithm: Algorithm): List<InlineSpan>` returns lossless word-level spans where
  `Equal + Delete == old` and `Equal + Insert == new`.
- `inline_diff(old: str, new: str): String` and `inline_diff_with(old: str, new: str, opts: &InlineOptions): String`
  pair consecutive delete/insert lines for word-level highlighting:
  - Plain mode wraps removed tokens in `[-...-]` and added tokens in `{+...+}`.
  - Color mode wraps lines in red/green (`31`/`32`) and changed tokens in bold reverse red/green (`1;31;7`/`1;32;7`).

## DF6. Unified patches

- Types: `PatchLineKind`, `PatchLine`, `Hunk`, `Patch`, `ApplyOptions`, `HunkResult`, `ApplyResult`.
- `parse_patch(text: str): Result<Patch, DiffError>` and `parse_patches(text: str): Result<List<Patch>, DiffError>`
  parse standard unified diffs, stripping optional preamble lines (`diff --git ...`, `index ...`), header timestamps
  after `\t`, optional section headings after closing `@@`, omitted `,1` counts, `\ No newline at end of file`, and
  blank context lines stripped of their leading space.
- `format_patch(patch: &Patch): String` serializes a `Patch` back to unified-diff form (round-tripping `parse_patch`).
- `apply_patch(input: str, patch: &Patch): Result<String, DiffError>`,
  `apply_patch_text(input: str, patch_text: str): Result<String, DiffError>`, and
  `apply_patch_with(input: str, patch: &Patch, opts: &ApplyOptions): Result<ApplyResult, DiffError>` apply hunks with:
  - **Fuzz** (`max_fuzz`, default `2`): trims up to `fuzz` leading and trailing context lines without modifying the
    trimmed lines in the target file. Never trims delete or insert lines.
  - **Offset** (`max_offset`, default `Option.None` = unlimited): searches closest offsets first (`0`, `+1`, `-1`, ...)
    from the hunk's expected line adjusted by cumulative prior hunk deltas.
  - **Reverse** (`reverse`, default `false`): swaps deletes and inserts to revert a patch.

## DF7. Errors

`error enum DiffError : Clone, Eq, Debug` reports `InvalidHeader`, `InvalidHunkHeader`, `InvalidPatchLine`,
`HunkCountMismatch`, `NoHunks`, and `HunkFailed`.

## Verification

- Package unit tests: `packages/diff/src/tests.ct` (debug, release, and doc tests).
- Fixture suite: `tests/diff/algo_cases.tsv`, `tests/diff/patch_cases.tsv`, and `tests/diff/cases/*`, run by
  `target/carrot_test_driver check_diff` (`tests/driver/src/checks72.ct`, `tests/driver/src/programs/diff.txt`).
- Conformance test: `tests/s3_diff/diff_conformance.ct`, run in debug and release by CI on Linux, macOS, and Windows.
