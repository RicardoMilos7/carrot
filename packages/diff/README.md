# `diff`

Official Carrot package for text diffing and unified patches (issue #585; `spec/diff.md`):

- **Sequence algorithms** over `[T]` for any `T : Eq`: linear-space Myers (`myers`), patience (`patience`), and histogram
  (`histogram`).
- **Text helpers**: line (`diff_lines`, `diff_lines_with`, `diff_line_ops`), word (`diff_words`, `diff_words_with`),
  and character (`diff_chars`, `diff_chars_with`) diffs, plus lossless `split_lines_keep_ends`, `split_lines`, and
  `split_words`.
- **Rendering**: unified diffs (`unified_diff`, `unified_diff_with`) with configurable context, headers, and optional ANSI
  color; inline word-level diffs (`inline_diff`, `inline_diff_with`, `inline_spans`) with plain `[-...-]` / `{+...+}`
  markers or ANSI color.
- **Patches**: parsing single-file (`parse_patch`) and multi-file (`parse_patches`) unified diffs, formatting
  (`format_patch`), and applying (`apply_patch`, `apply_patch_text`, `apply_patch_with`) with fuzz, offset tracking,
  trailing-newline fidelity, and reverse application.

Load it with `use diff` (no `[dependencies]` entry needed):

```carrot
use diff.{Algorithm, ApplyOptions, apply_patch_with, inline_diff, parse_patch, unified_diff}

fn main() {
    let old = "alpha\nbeta\ngamma\n"
    let new = "alpha\nBETA\ngamma\n"

    let patch_text = unified_diff(old, new)
    let patch = parse_patch(patch_text.as_str()).unwrap()
    let applied = apply_patch_with(old, &patch, &ApplyOptions.default()).unwrap()
    assert_eq(applied.text.as_str(), new)

    let inline = inline_diff("hello old world\n", "hello new world\n")
    assert(inline.contains("[-old-]"))
    assert(inline.contains("{{+new+}}"))
}
```

## API summary

- **Types**: `Algorithm`, `Tag`, `DiffOp`, `Change<T>`, `InlineSpan`, `UnifiedOptions`, `InlineOptions`,
  `PatchLineKind`, `PatchLine`, `Hunk`, `Patch`, `ApplyOptions`, `HunkResult`, `ApplyResult`, `DiffError`.
- **Algorithms**: `diff`, `myers`, `patience`, `histogram`, `changes`.
- **Text**: `split_lines_keep_ends`, `split_lines`, `split_words`, `diff_line_ops`, `diff_lines`, `diff_lines_with`,
  `diff_words`, `diff_words_with`, `diff_chars`, `diff_chars_with`.
- **Rendering**: `unified_diff`, `unified_diff_with`, `inline_diff`, `inline_diff_with`, `inline_spans`.
- **Patches**: `parse_patch`, `parse_patches`, `format_patch`, `apply_patch`, `apply_patch_text`, `apply_patch_with`.
