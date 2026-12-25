---
title: Virtual lists, trees, and files
description: Scroll million-row datasets in constant time, navigate lazy trees with branch guides, and pick files asynchronously.
---

## Virtual lists and tables

`VirtualList` and `VirtualTable` invoke your row callback only for rows intersecting the visible viewport—so browsing
1,000,000 rows takes the same sub-millisecond frame time as browsing 50 rows. See
[`million_rows.ct`](https://github.com/RicardoMilos7/carrot/blob/main/packages/beet/examples/million_rows.ct).

## Expandable trees

`Tree` + `TreeState<I>` preserves expansion and selection across data updates by stable node IDs (`I: Clone + Eq + Hash`).
It supports lazy branches (`TreeNode.unloaded`), recursive filtering (`filter_tree`), custom disclosure markers
(`branch_markers`), and `TreeGuides.Unicode`, `TreeGuides.Ascii`, or `TreeGuides.None`:

```carrot
use beet.{Buffer, Line, Rect, Theme, Tree, TreeGuides, TreeNode, TreeState}

test "tree guides and visible counts" {
    let nodes = List.from([
        TreeNode.branch(
            "src",
            Line.raw("src"),
            List.from([TreeNode.leaf("a", Line.raw("main.ct")), TreeNode.leaf("b", Line.raw("lib.ct"))]),
        ),
    ])
    let mut state = TreeState<str>.new()
    state.expand("src")
    assert_eq(state.visible_count(nodes.as_slice()), 3)?
    let mut buf = Buffer.empty(Rect.new(0, 0, 20, 3))
    Tree
        .new(nodes.as_slice())
        .theme(Theme.beet())
        .guide_style(TreeGuides.Unicode)
        .render_stateful(Rect.new(0, 0, 20, 3), &mut buf, &mut state)
    assert(buf.plain().contains("└─"))?
}
```

## Directory browser and multi-select file picker

`FileBrowser` + `FileView` handles synchronous (`FileBrowser.open`) and ticketed asynchronous (`FileBrowser.later` +
`pending` + `supply` + `cancel_pending`) directory loading, navigation history (back/forward/parent), extension and
text filters, hidden files, ascending/descending sort (`Name`, `Size`, `Modified`), broken symlinks, and multi-select
(`allow_multiple()`, `toggle_mark()`, `FileEvent.ChosenMany`).
