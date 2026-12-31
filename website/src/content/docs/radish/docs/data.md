---
title: Lists, tables, trees and selectors
description: Keep large views responsive by rendering the visible window and routing changes with typed messages.
---

Radish's data controls keep viewport state separately from your row model. Use
stable model IDs when rows move. An array index is a position, not identity;
using it as a key can move focus or selection to the wrong item after sorting.

| Control | Use it for | Keep in your model |
| --- | --- | --- |
| `VirtualList` | Many fixed- or variable-height rows | Items, IDs, and row data; pass visible indices to a view builder |
| `ReorderList` | Reorder virtual rows by dragging or using the keyboard | Ordered item keys and a reverse index |
| `DataTable` | Sortable columns, resize grips, hidden columns, row selection, tree rows, editing and scrolling | Rows and columns; handle edits and row-selection events when the table emits them |
| `TreeView` | Hierarchies that load on expansion | Root IDs and child-loading results |
| `ComboBox` | A searchable selection of typed options | The selected key, not the filtered row index |

For a wide table, use `table.view_in(width, wrap)` in place of `view`.
It pans the header and visible body columns together in an outer viewport,
while keeping the virtualized body’s own vertical scrolling. Key that viewport
to retain the horizontal position across app updates.

Each header grip is a focusable splitter. Left/Down and Right/Up resize it
by eight logical pixels; Home selects its minimum, and End selects the
keyboard resize ceiling (4096 pixels, or a wider existing width).
Assistive number adjustment uses the same range. Direct programmatic sizing
and pointer dragging keep their existing behavior.

## Undo app edits

Keep `History<T>` in the model for changes such as moving or deleting a row.
Build the new typed snapshot and call `apply(next, bytes, label)` once for
a whole transaction. Reuse an explicit group key for a slider drag or similar
burst; call `end_group()` when it ends. `checkpoint()` marks the current
version saved and splits the group. `dirty()` tracks that saved version even
when you undo or redo; pair it with the app's normal `CloseGuard` flow.

If repeat updates can arrive late, keep a `HistoryGroup` token for each
gesture. `apply_in_group` and `end_group_for` return false for an old token,
even after a new gesture starts on the same control. They do not change the
model, version, labels or redo stack on rejection.

```carrot
use radish.History

fn main() {
    let mut volume = History<i32>.new(25, 4)
    let drag = volume.begin_group()
    assert(volume.apply_in_group(&drag, 30, 4, "Change volume"))
    assert(volume.apply_in_group(&drag, 45, 4, "Change volume"))
    assert(volume.end_group_for(&drag))
    assert(!volume.apply_in_group(&drag, 50, 4, "Late drag event"))
    assert(volume.undo())
    assert_eq(*volume.current(), 25)
    assert(volume.redo())
    assert_eq(*volume.current(), 45)
}
```

A fresh gesture ends the previous one. A regular `apply`, save checkpoint,
undo, redo or history clear also retires its token. If the first change in an
interval cannot retain the starting state, updates still take effect but
undo won't claim it can restore a partially recorded gesture.

The entry and estimated-byte limits apply across both undo and redo stacks,
not the current model. Estimate all retained backing allocations in `bytes`.
The journal never replays requests, timers or other effects. Keep selections,
focus, scroll offsets or editor state out of the snapshots unless you intend
for them to be restored along with the data.

Use `undo_command(id)` and `redo_command(id)` to populate a menu or command
palette with current labels and disabled state. For view-level shortcuts,
the editor gets its own undo/redo keys first. The list example uses primary
Z and Shift+primary+Z for the app history when focus is outside the editor:

```sh
carrot run packages/radish/examples/undoable_tasks.ct
```

> **The core rule:** model rows own identity; the control owns only what is
> visible. Derive positions from model IDs instead of storing indices across
> sorts, inserts, deletes, or refreshes.

## Choose from a searchable combo

Keep a `ComboBox` in the application model. In `view`, call
`produce.view<Msg>(width, Msg.Combo)`; in `update`, pass that `ComboEvent`
straight to `produce.update(event)`. The example below uses the identity
callback so it can also render and check the accessibility tree on its own.

Each `ComboChoice` has a unique stable key, a readable label, and an enabled
flag. Search is case-folded and normalized; the current highlight is only a
candidate. Enter commits it, Escape closes without changing the saved
selection, and arrow/Page keys skip disabled choices. Disabled choices stay
visible but cannot be selected. Set `searchable = false` for a select without
a search editor. A descriptive control name and option labels supply the
combo/option semantics; don't replace them with row numbers.

An open searchable combo has a separate **Close** button. Enter, Space,
pointer clicks and assistive activation on that button dismiss the menu
without committing its highlighted candidate. Enter in the search field
still commits. A plain, non-searchable select has no separate Close button:
its display keeps ordinary Enter/Space commit behavior and Escape cancels.

The menu is a floating, viewport-clamped popover. It can flip above the
trigger near the bottom edge; opening it never moves the following form
control. Its search header stays fixed while the options scroll. Escape or
an outside press dismisses it and restores the trigger. Tab and Shift+Tab
close it and continue to the next or previous form control; explicit focus
changes stay at their valid destination, and window blur leaves focus clear.
An outside press is consumed rather than clicking through the popup.

Forward **all** `ComboEvent` values to `update`, including the view-generated
`Dismiss`, `NavigateViewport` and `ScrollViewport` messages. The latter two
report actual option allocation before paging or scrolling in a short window.
Searching, moving the candidate and dismissal never change the saved
selection. Give each sibling combo a different root `.key(...)`; its internal
anchor and editor keys are scoped to that component instance.

The [floating selector capture](../../#dui-screens-title) comes from an actual
Radish frame, not an interactive browser recreation. Run the same Elm model
as a desktop app or capture it with the deterministic embedded font:

```shell
carrot run packages/radish/examples/combo_form.ct
carrot test packages/radish/examples/combo_form.ct
carrot run packages/radish/examples/combo_form.ct -- combo-popup.png
```

```carrot
use radish.{ComboBox, ComboChoice, ComboEvent, Key, Tree, check_accessibility}

fn main() {
    let mut produce = ComboBox.new("Produce", 84.0)
    assert(produce.push(ComboChoice.new("radish", "Radish")))
    assert(produce.push(ComboChoice.new("cafe", "Café")))
    assert(produce.push(ComboChoice.new("sold", "Sold out", false)))
    assert(produce.select("radish"))
    assert(!produce.select("sold"))
    let _ = produce.update(ComboEvent.Filter("CAFÉ".to_string()))
    assert_eq(produce.match_count(), 1)
    assert_eq(produce.highlighted().unwrap().key.as_str(), "cafe")
    let _ = produce.update(ComboEvent.Navigate(Key.Escape))
    assert(!produce.is_open())
    assert_eq(produce.selected().unwrap().key.as_str(), "radish")
    let _ = produce.update(ComboEvent.Filter("CAFÉ".to_string()))
    let _ = produce.update(ComboEvent.Navigate(Key.Enter))
    assert_eq(produce.selected().unwrap().key.as_str(), "cafe")
    let mut tree = Tree<ComboEvent>.new(240.0, 120.0)
    tree.rebuild(produce.view<ComboEvent>(240.0, |event| event))
    tree.layout()
    assert(check_accessibility(&tree).is_ok())
}
```

### Sort on typed values

The default order remains stable text comparison. Set a column's sort-key
extractor when the stored text represents a number, a civil date or a Unicode
label. The extractor runs once per row when a column is sorted and once for a
changed record or committed cell, rather than inside the comparison loop.
Missing and non-finite numeric keys stay last in both directions. Equal keys
keep their previous visual order, including across updates. Formatting or
sorting never changes the row's insertion ID, selection or edit session.

```carrot
use radish.{DataTable, TableColumn, TableRow, TableSortKey}

fn main() {
    let mut table = DataTable.new(List<TableColumn>.from([TableColumn.new("Units", 90.0)]), 120.0)
    assert(table.set_sort_key(0, |value: str| {
        if let Result.Ok(n) = i64.parse(value) { TableSortKey.Integer(n) } else { TableSortKey.Missing }
    }))
    assert(table.push(TableRow.new("case", ["1200"])))
    assert(table.push(TableRow.new("sample", ["18"])))
    assert(table.sort(0, false))
    assert_eq(table.row(0).unwrap().key.as_str(), "sample")
}
```

For dates, parse the input first and extract a chronological integer, or use a
validated canonical ISO string as `TableSortKey.Text`. For case-insensitive
ordering, return `TableSortKey.Text(unicode.case_fold(value))`. Use one key kind
per valid column. Call `clear_sort_key` to restore raw-text comparison.

For a multi-column order, pass one to eight `TableSortColumn` criteria to
`sort_columns` in priority order. For example, sort by category ascending
first and use numeric quantity descending to break ties. Duplicate,
unavailable, or unsortable columns leave the previous order intact. Every
active header reports its direction and priority, while selection and live
drafts still follow immutable source IDs. Normal header activation uses
single-column sorting; handle `TableEvent.Sort` in your app if a header
should change a multi-column order instead.

### Format and align cells

Use `set_cell_formatter` to display an amount such as `12 kg` while keeping the
stored and editable value `12`. The accessible name uses the formatted
value. Set `TableCellAlignment.End` for trailing alignment (right alignment
in a left-to-right table). For badges, icons or a custom drawing, use
`view_with_cell_renderer`. The callback receives the live row, immutable
source ID, column index and selection state. Provide eager visual content;
the table still owns focus, pointer input, selection and editing. Draft rows
always use the stock raw-text editor rather than the visual renderer.

```carrot
use radish.{DataTable, TableCellAlignment, TableColumn, TableEvent, TableRow}

fn main() {
    let mut table = DataTable.new(List<TableColumn>.from([TableColumn.new("Weight", 120.0)]), 120.0)
    assert(table.set_cell_formatter(0, |value: str| format("{} kg", value)))
    assert(table.set_cell_alignment(0, TableCellAlignment.End))
    assert(table.push(TableRow.new("crate", ["12"])))
    let _ = table.view(|event: TableEvent| event)
    assert_eq(table.row(0).unwrap().cells[0].as_str(), "12")
}
```


### Hide columns while keeping widths and sorting

Use `hide_column` to omit a configured column from the interactive table view
without losing its width, sort criterion, formatter or stored cells. The header,
cells and resize grip disappear, and keyboard navigation skips the column.
`show_column` and `toggle_column` restore it at the same width. A draft in a
hidden column is suspended and resumes with its text when the column returns.
Hiding is a presentation choice, not redaction: range views with explicit
columns, `export_range_tsv` and paste planning keep configured column indices.

```carrot
use radish.{DataTable, TableColumn, TableRow}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Name", 120.0), TableColumn.new("Bin", 80.0)])
    let mut table = DataTable.new(columns, 80.0)
    assert(table.push(TableRow.new("radish", ["Radish", "B4"])))
    assert(table.sort(1, false))
    assert(table.resize_column(1, 96.0))
    assert(table.hide_column(1))
    assert(table.is_column_hidden(1))
    assert_eq(table.column_width(1), 96.0)
    assert(table.show_column(1))
    assert_eq(table.row(0).unwrap().key.as_str(), "radish")
}
```

### Select multiple rows

Plain clicks select one row. Shift+click extends from the anchor, Ctrl/Command+click
toggles a row, Space toggles the focused row, and Shift+arrows, Shift+Space,
Home, End and paging extend ranges. `TableEvent.RowSelection` carries the
resulting keys and anchor; keep the event or query `selected_row_keys()` and
`selected_row_count()`. Hidden rows keep their selected state, and
`clear_row_selection()` clears the selection and anchor. Row checks in the
next section remain independent.

```carrot
use radish.{App, DataTable, Driver, Element, Key, Modifiers, TableColumn, TableEvent, TableRow}

enum Msg : Clone {
    Table(TableEvent),
}

struct Rows {
    table: DataTable,
    keys: List<String>,
}

Rows : App<Msg> {
    fn view(&self): Element<Msg> {
        self.table.view(Msg.Table)
    }

    fn update(&mut self, message: Msg) {
        match message {
            Msg.Table(event) => {
                if let TableEvent.RowSelection(selection, _) = event.clone() {
                    self.keys = selection.keys.clone()
                }
                let _ = self.table.update(event)
            }
        }
    }
}

fn main() {
    let mut table = DataTable.new(List<TableColumn>.from([TableColumn.new("Name", 160.0)]), 132.0)
    assert(table.push(TableRow.new("a", ["Alpha"])))
    assert(table.push(TableRow.new("b", ["Beta"])))
    let mut d = Driver<Rows, Msg>.new(Rows { table, keys: List<String>.new() }, 220.0, 180.0)
    let first = d.find_key("cell:0:0").unwrap()
    assert(d.click_id(first))
    let second = d.find_key("cell:1:0").unwrap()
    assert(d.focus_id(second))
    assert(d.press(Key.Space, Modifiers.none()))
    assert_eq(d.program.model.keys, List<String>.from(["a".to_string(), "b".to_string()]))
    assert(d.program.model.table.is_row_selected("a"))
    assert(d.program.model.table.is_row_selected("b"))
}
```

### Show tree rows with columns

Use `push_child` or `set_row_parent` to place rows under a parent, and
`clear_row_parent` to make a row a root. Sorting orders siblings together and
sorting roots separately; filtering keeps matching ancestors for context and
folding hides descendants without discarding data or selection. Fold marks are
drawn in the first visible column, and `row_level`, `row_has_children` and
`is_row_expanded` describe the hierarchy. Tree tables expose the `TreeGrid` role,
one-based levels and branch expansion; rows also report their displayed
`row_index`.

```carrot
use radish.{DataTable, Role, TableColumn, TableEvent, TableRow, Tree, accessibility}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Crop", 140.0), TableColumn.new("Qty", 70.0)])
    let mut table = DataTable.new(columns, 140.0)
    assert(table.push(TableRow.new("garden", ["Garden", "4"])))
    assert(table.push(TableRow.new("market", ["Market", "2"])))
    assert(table.push_child("garden", TableRow.new("radish", ["Radish", "3"])))
    assert(table.push_child("radish", TableRow.new("seed", ["Seed", "9"])))
    assert(table.sort(0, false))
    table.set_row_filter(|row: &TableRow| row.key.as_str() == "seed")
    assert_eq(table.visible_len(), 3)
    assert(table.clear_row_filter())
    assert(table.collapse_row("radish"))
    assert(!table.row_is_visible(table.source_id("seed").unwrap()))
    assert(table.expand_row("radish"))
    let mut tree = Tree<TableEvent>.new(240.0, 180.0)
    tree.rebuild(table.view(|event: TableEvent| event))
    let radish = tree.find_key("radish").unwrap()
    let snapshot = accessibility(&tree)
    let row = snapshot.get(tree.nodes[radish].id).unwrap()
    assert_eq(row.role, Role.Row)
    assert_eq(row.level, Option.Some(2 as usize))
    assert_eq(row.expanded, Option.Some(true))
}
```

### Scroll large tables and report virtual row counts

When displayed rows exceed the viewport, the table paints a vertical scrollbar
that shows the visible fraction. Drag its thumb with the pointer, or focus it
and use Up/Down, PageUp/PageDown, Home and End. `scroll_offset()`,
`max_scroll_offset()` and `scroll_to()` expose the same model. The table reports
its total displayed rows as `row_count` and each mounted row and cell reports a
one-based displayed `row_index`, even though only a small window is mounted.
Browsers and mobile receive `aria-rowcount`/`aria-rowindex`; AccessKit receives
`row_count` and zero-based grid `row_index` for UI Automation's grid patterns.

```carrot
use radish.{DataTable, Role, TableColumn, TableEvent, TableRow, Tree, accessibility}

fn main() {
    let mut table = DataTable.new(List<TableColumn>.from([TableColumn.new("Name", 180.0)]), 140.0)
    for i in 0..10000 {
        assert(table.push(TableRow.new("row-{i}", ["Record {i}"])))
    }
    assert(table.scroll_to(500.0 * 28.0))
    let mut tree = Tree<TableEvent>.new(220.0, 220.0)
    tree.rebuild(table.view(|event: TableEvent| event))
    let row = tree.find_key("row-500").unwrap()
    let snapshot = accessibility(&tree)
    let record = snapshot.get(tree.nodes[row].id).unwrap()
    assert_eq(record.row_index, Option.Some(501 as usize))
    let mut total: usize = 0
    for node in snapshot.nodes.iter() {
        if node.role == Role.Table {
            total = node.row_count.unwrap()
        }
    }
    assert_eq(total, 10000)
    assert(tree.find_key("table-scrollbar").is_some())
}
```

### Hide columns in a read-only view

Use `view_read_only_columns` with the configured indices you want to show,
in increasing order. For example, passing columns 0 and 2 leaves column 2
at its original configured index but paints it immediately after column 0.
The omitted column creates no header, cell, focus stop or hit area. The view
keeps sorting and filtering already applied to the model and displays only
committed values. It only emits scroll events. Keep the normal `view` for
editable tables; their ranges and TSV exports still use all configured
columns. Hiding a column does not remove or protect its data.

### Page through matching records

For your own Previous and Next controls, keep a zero-based page index and
size in the app model. Use `table.page(index, size)` and read rows at
`first..end` in the current filtered and sorted order, including offscreen
matches. `page_count` is the total for that size. Missing pages return
`None` instead of jumping to a different page. To retain a selected record
after sorting or filtering, query `page_containing(source_id, size)` and
choose a fallback if the record is now hidden or removed. These queries do
not change the table's scroll position or load records.

## Virtualize the view, not the data

Virtualization means the tree contains the rows near the viewport, rather
than a widget for every item. The data still lives in Carrot values. For
variable-height rows, keep the measured heights in the list and update them
when text or available width changes. Move a viewport anchor by row key if
a sort, insert, or filter changes earlier rows.

```carrot
use radish.{VirtualList, text}

fn main() {
    let rows = VirtualList.fixed(100000, 28.0, 240.0)
    let view = rows.view(
        320.0,
        |index| text<f64>("Row {index}"),
        |offset| offset,
    )
    assert(view.children.len() < 100)
}
```

### Load lazy branches as messages

For asynchronous branches, start the fetch when the tree requests an
expansion. Deliver success or failure as a typed message with the branch ID.

- Avoid doing the fetch in the view: a loading placeholder should not block
  scrolling.
- Asking for the same branch twice should not start two tasks.
- Keep loading and error state in the model, keyed by branch ID.

### Open a context menu on a row

`view_with_menu` reports a right click, the Menu key or Shift+F10 on a row, with
the row's key and the position to open at:

```carrot
use radish.{Input, Tree, TreeEntry, TreeEvent, TreeView}

enum Msg : Clone {
    Folders(TreeEvent),
    Menu(String, f64, f64),
}

fn main() {
    let mut folders = TreeView.new(100.0)
    assert(folders.push(TreeEntry.new("docs", "Documents")))
    let mut tree = Tree<Msg>.new(200.0, 100.0)
    tree.rebuild(folders.view_with_menu(
        200.0,
        |event| Msg.Folders(event),
        |key, x, y| Option.Some(Msg.Menu(key.to_string(), x, y)),
    ))
    if let Option.Some(Msg.Menu(key, _, _)) = tree.dispatch(Input.ContextMenu(40.0, 10.0)) {
        assert_eq(key.as_str(), "docs")
    } else {
        panic("expected a menu")
    }
}
```

Keep the key and position in the model and show `context_menu` there. The click
does not select the row; send `TreeEvent.Select` yourself if the menu needs it.

## Find a record by name

Wrap a `TreeView` in `TreeFind` to add a named search field. It checks
visible names in preorder, including rows outside the viewport. It does
not filter the tree, open branches, or load children. A match scrolls into
view and is announced while focus stays in the field. Enter selects the
match and moves focus to the row once, so arrow keys can navigate from
there. Scrolling that row out of view and back never steals focus from the
Find field. Escape clears the query without changing the selection.

In the [Market directory screenshot](../../#capture-find-commands), Radish
matches `STRASSE` with `Straße` without hiding the other records. The frame
also shows a [palette with recent commands](../styling/#show-recently-used-commands).
The palette has keyboard focus while it is open, not the Find field.

Reproduce this 900 × 532 software capture from the repository root. It
uses the real Radish widgets and headless input, not a browser demo or a
native window:

```sh
carrot run packages/radish/examples/find_commands.ct -- website/public/radish/find-commands.png
```

```carrot
use radish.{App, Driver, Effect, Element, Key, Modifiers, TreeEntry, TreeEvent, TreeFind, TreeFindEvent, TreeView}

enum Msg : Clone {
    Tree(TreeEvent),
    Find(TreeFindEvent),
}

struct Catalog {
    finder: TreeFind,
}

Catalog : App<Msg> {
    fn view(&self): Element<Msg> {
        self.finder.view(280.0, Msg.Tree, Msg.Find)
    }

    fn update_effect(&mut self, message: Msg): Effect<Msg> {
        match message {
            Msg.Tree(action) => {
                // If this returned a key for a lazy branch, start a load.
                let _ = self.finder.update_tree(action)
                Effect<Msg>.none()
            }
            Msg.Find(input) => self.finder.update(input).map<Msg>("catalog-find", Msg.Find),
        }
    }
}

fn main() {
    let mut tree = TreeView.new(100.0)
    assert(tree.push(TreeEntry.new("garden", "Garden")))
    assert(tree.push(TreeEntry.new("street", "Straße")))
    let mut d = Driver<Catalog, Msg>.new(Catalog { finder: TreeFind.new(tree) }, 300.0, 184.0)
    assert(d.focus("tree-find-query"))
    assert(d.type_text("STRASSE"))
    assert(d.program.model.finder.tree().selected().is_none())
    let _ = d.press(Key.Enter, Modifiers.none())
    assert_eq(d.program.model.finder.tree().selected().unwrap().key.as_str(), "street")
}
```

The real text editor accepts committed Unicode, not unfinished IME text.
Matching uses canonical normalization and full case folding. Accents
still matter. The field rejects input over 64 UTF-8 bytes. To bound work
on unusually long names, the matcher reads at most the first 384 label
bytes and drops a potentially incomplete last grapheme. A match beyond
that prefix, or inside an extreme first grapheme, is not guaranteed.

Return the finder's effect from your update, as above. Each step examines
up to 256 visible rows, then queues the next step for another clock turn.
Use a **different stable scope** with `Effect.map` for each independent
finder: they use the same internal continuation key. Cancel that scope
when removing its finder. If a tree change invalidates a search, the query
stays in the editor; change or resubmit it to search the new visible tree.
Use `tree_mut()` for changes such as adding records or supplying children.

The headless checks exercise preedit and committed text through Radish's
editor. Test an actual desktop IME before assuming every platform input
method behaves the same way.

## Mark rows for a batch action

Use `view_with_row_checks` for a leading checkbox column. Name each checkbox
for its record and keep marked insertion IDs in the app model. Space on the
focused checkbox, a click, and assistive activation send the same typed
toggle. Marking a row doesn't select a data cell or commit an edit.
`DataTable.view` still has no checkbox column.

```carrot
use radish.{App, DataTable, Driver, Element, Key, Modifiers, Role, TableCheckEvent, TableColumn, TableEvent, TableRow}

enum Msg : Clone {
    Table(TableEvent),
    Check(TableCheckEvent),
}

struct Packing {
    table: DataTable,
    marked: Set<usize>,
}

Packing : App<Msg> {
    fn view(&self): Element<Msg> {
        self.table.view_with_row_checks(
            &self.marked,
            |row| format("Mark {}", row.cells[0]),
            Msg.Table,
            Msg.Check,
        )
    }

    fn update(&mut self, message: Msg) {
        match message {
            Msg.Table(event) => { let _ = self.table.update(event) }
            Msg.Check(TableCheckEvent.Toggle(id)) => {
                if !self.table.row_is_visible(id) {
                    return
                }
                if !self.marked.remove(&id) {
                    let _ = self.marked.insert(id)
                }
            }
        }
    }
}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Produce", 150.0)])
    let mut table = DataTable.new(columns, 84.0)
    assert(table.push(TableRow.new("red", ["Radishes"])))
    assert(table.push(TableRow.new("gold", ["Squash"])))
    let red = table.source_id("red").unwrap()
    let mut d = Driver<Packing, Msg>.new(Packing { table, marked: Set<usize>.new() }, 240.0, 120.0)
    let mark = d.find_role(Role.Checkbox, "Mark Radishes").unwrap()
    assert(d.focus_id(mark))
    assert(d.press(Key.Space, Modifiers.none()))
    assert(d.program.model.marked.contains(&red))
    assert(d.program.model.table.selected().is_none())
    assert_eq(d.semantics().get(mark).unwrap().checked, Option.Some(true))
    assert_eq(d.program.model.table.row_by_source_id(red).unwrap().key.as_str(), "red")
}
```

Keep marked IDs consistent with the current table:

- On a queued checkbox action use `row_is_visible` to reject a deleted or
  newly filtered-out record. Use `row_by_source_id` when resolving saved
  members for a batch, including those still hidden.
- Sorting, refreshing, and filtering don't change the ID.
- When deleting a record, remove its mark by source ID.
- A record inserted later under the same key gets a new ID and starts unchecked.
- If you replace the whole table, reset its marks and discard queued messages
  for the old instance.
- Use domain keys, not table insertion IDs, if you need to save marks
  between sessions.

Membership is borrowed while building the view, not copied. A checkbox
is present when the center of its row is visible, even if the row is partly
clipped. Row checks mark individual records for batch work and stay independent
of the table's row selection; they do not add Select All or a separate native
protocol.

## Refresh a sorted table from a background effect

Use `replace_row` when a reply updates a record that is already in the
table. The key and insertion ID stay the same. A change to the sort column
moves only that record, preserving the order of equal values. The update
does not pull the viewport back to the selected row.

```carrot
use radish.{DataTable, TableColumn, TableRow}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Crate", 160.0)])
    let mut table = DataTable.new(columns, 120.0)
    assert(table.push(TableRow.new("red", ["Chard"])))
    assert(table.push(TableRow.new("gold", ["Squash"])))
    assert(table.sort(0, false))
    assert(table.replace_row(TableRow.new("gold", ["Broccoli"])))
    assert_eq(table.row(0).unwrap().key.as_str(), "gold")
}
```

If the person is editing that record, the draft stays open. Cancelling
reveals the new value. Committing updates the one edited cell and keeps
the other refreshed cells. The app still decides how to resolve conflicts
between local edits and a server version.

### Filter the table from the model

Call `set_row_filter` from your app's update when the search query or filter
changes. Pass a typed predicate over committed records. The table uses it
for subsequent inserts, replacements, and commits, rather than running it
inside the view. Call `clear_row_filter()` to restore the complete sorted
order. `visible_len()` counts matches, while `len()` still counts source
records. Here the app keeps exact category tags on each record:

```carrot
use radish.{DataTable, TableColumn, TableRow}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Crop", 120.0), TableColumn.new("Type", 100.0)])
    let mut table = DataTable.new(columns, 120.0)
    assert(table.push(TableRow.new("red", ["Radish", "Root"])))
    assert(table.push(TableRow.new("gold", ["Squash", "Fruit"])))
    let root = "Root".to_string()
    table.set_row_filter(|row: &TableRow| row.cells[1].as_str() == root.as_str())
    assert_eq(table.visible_len(), 1)
    assert_eq(table.len(), 2)
    assert_eq(table.row(0).unwrap().key.as_str(), "red")
    assert(table.clear_row_filter())
    assert_eq(table.visible_len(), 2)
}
```

Hidden rows keep their IDs, marked membership, and saved values. A selected
row stays selected in the model until you select a different cell; it has no
selection highlight or assistive node while filtered out. If a draft becomes
hidden, the text stays private in the model, and the table suspends selection
and edits rather than committing it on another click. Clear or change the
filter to resume its text, or explicitly commit or cancel it in your app.
The remounted editor starts a new widget session, not a saved caret or IME
composition. The header and its sort/resize actions remain when no records match. This is
a display filter, not an authorization boundary for model values.

<img src="../../filtered-table.png" width="900" height="532" loading="lazy" alt="Radish seed inventory showing three of five crops after selecting the Root crops filter" />

```sh
carrot run packages/radish/examples/filtered_table.ct -- --capture filtered-table.png
```

### Track an app-owned cell rectangle

Keep a `TableRange` in your model when an app command needs an anchor and a
second corner. Each `TableCell` addresses a stable source row and a configured
data column, not a position in the viewport or a leading check column. The
anchor's direction is preserved, but shape and membership use the current
filtered and sorted order in either direction. Matching rows outside the
viewport are included.

```carrot
use radish.{DataTable, TableCell, TableColumn, TableRange, TableRow}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Crop", 120.0), TableColumn.new("Type", 100.0)])
    let mut table = DataTable.new(columns, 28.0)
    assert(table.push(TableRow.new("red", ["Radish", "Root"])))
    assert(table.push(TableRow.new("gold", ["Squash", "Fruit"])))
    let red = TableCell.new(table.source_id("red").unwrap(), 1)
    let gold = TableCell.new(table.source_id("gold").unwrap(), 0)
    let range = TableRange.new(red, gold)
    assert_eq(range.shape(&table).unwrap(), (2 as usize, 2 as usize))
    assert(range.contains(&table, TableCell.new(red.source, 0)).unwrap())
    table.set_row_filter(|row: &TableRow| row.cells[1].as_str() == "Root")
    assert(range.shape(&table).is_err())
}
```

Both queries resolve just the corners and, for membership, the candidate.
They walk no rows, allocate no selection list, and leave single-cell selection,
focus, editing and the clipboard unchanged. A hidden or retired corner
invalidates the rectangle. Your app can clear it then; if you retain the
corners, showing a hidden row again restores the rectangle. Replacing the
table instance requires fresh corner IDs.

### Show the rectangle in a table

Call `view_with_range(range, wrap)` to mark the mounted data cells inside
your app-owned rectangle as selected, both visually and in the accessibility
snapshot. Invalid corners fall back to the ordinary single head. A valid
range does not move that head or focus: if the head is outside the rectangle,
it can still be focused without being presented as selected. A cell currently
being edited still renders its existing editor with its normal role.

```carrot
use radish.{DataTable, Role, TableCell, TableColumn, TableEvent, TableRange, TableRow, Tree, accessibility}

fn main() {
    let mut table = DataTable.new(List<TableColumn>.from([TableColumn.new("Crop", 120.0)]), 56.0)
    assert(table.push(TableRow.new("red", ["Radish"])))
    assert(table.push(TableRow.new("gold", ["Squash"])))
    let red = TableCell.new(table.source_id("red").unwrap(), 0)
    let gold = TableCell.new(table.source_id("gold").unwrap(), 0)
    let mut tree = Tree<TableEvent>.new(120.0, 86.0)
    tree.rebuild(table.view_with_range(TableRange.new(red, gold), |event: TableEvent| event))
    let mut selected = 0
    let snapshot = accessibility(&tree)
    for node in snapshot.nodes {
        if node.role == Role.Cell && node.selected == Option.Some(true) {
            selected += 1
        }
    }
    assert_eq(selected, 2)
    assert(table.selected().is_none())
}
```

Use `view_with_range_and_cells` for custom cell contents, or pass a horizontal
viewport width if needed. A custom cell only decorates by default. Set
`table.interactive_cells = true` to let a button, a link or a drawing inside it
receive clicks, focus and its own pointer shape; input it leaves alone still
selects the cell.
`view_with_range_and_row_checks` keeps the leading checks independent;
the range never selects the check column. The range views resolve the corners
once, mount the same viewport as the stock table, and leave clipped or
passive controls at their existing interactivity. These are presentation
APIs. They do not interpret keyboard input, modify drafts, or operate the
clipboard.

### Extend a rectangle with the keyboard

Keep a separate `Option<TableRange>` per table in your model, starting at
`Option.None`. In your view, use the stock view while it is None and
`view_with_range` for Some. If you have row checks or custom cell content,
use their matching stock and range views. Keep the surrounding viewport
key and layout stable when switching.

In your update function, forward the emitted `TableEvent` to
`table.update_with_range(event, &mut range)` instead of `update`. Focus a
data cell first (by clicking, Tab or an accessibility action). Hold Shift
with an arrow to extend or shrink the rectangle. Shift+Home/End and
Shift+PageUp/PageDown move vertically just like the unmodified keys.
The head is revealed, the anchor may move out of the viewport, and its
row still participates in the range without mounting it.

An ordinary cell click or unmodified move returns to single-cell selection.
Rows follow the current sort and filter; the next extension starts a new
range if the old anchor was hidden or removed. Editing and row checks
remain independent. This does not install a global shortcut or take over
an editor's Shift keys, nor does it read or write the clipboard.

### Copy a cell rectangle as text

For an app-owned Copy command, pass two `TableCell` corners to
`table.export_range_tsv(first, last)`. A corner uses a stable source ID
from `table.source_id(key)` and a zero-based column. The rectangle follows
the table's current filtered and sorted order, even when matching rows are
offscreen. A filtered-out corner is not valid. Corners can be passed in
either order. The export uses committed source values, not formatters or
uncommitted drafts.

The result is tab-separated text with quotes around embedded tabs,
line breaks, and quotes. The method does not change selection or write
the system clipboard. Only send the result to your clipboard API after
your app's Copy action. Treat values as literal data when pasting into
another application. A stale row, invalid column, embedded NUL, or a range
over 4096 cells or one MiB returns an error without a partial result.

### Validate a paste before applying it

Once your app has obtained text for an explicit Paste action, call
`table.plan_paste_tsv(anchor, text)` with the live top-left `TableCell`.
For clipboard text from spreadsheets or a CSV writer using tabs, use
`table.plan_paste_tsv_records(anchor, text)`: it treats one final LF or CRLF
as a record terminator. It preserves empty last fields, quoted multiline cells,
and intentionally empty rows. The strict method treats a final newline as a new row.
It returns a `TablePastePlan` containing the shape and ordered edits, each
with a stable destination source ID, column and proposed text. The method
does not read the clipboard or change selection, committed values, or drafts.

A live filtered-in anchor and editable destination columns are required;
matching rows outside the viewport can be planned. A hidden draft keeps the
table passive, so planning is rejected until the app resumes or resolves it.
The parser checks the whole rectangle against the displayed rows, editable
columns, 4096 cells and one MiB before allocating edits. Ragged rows,
malformed quotes, embedded NULs and overflows produce no partial plan.

LF and CRLF separate rows; tabs separate fields. Quoted cells preserve
embedded tabs and line endings, and double quotes escape quotes. No trailing
empty field or row is silently dropped, so the same bytes exported by Radish
round-trip. Empty input is one blank cell. If your clipboard layer reports
no text, or a source is documented to add an end-of-record terminator, handle
that before planning. All cells are literal strings, not spreadsheet formulas.

The app owns validation and application. For a delayed preview, check that
the same table and the planned destinations still match your app's edit
policy before applying. Use stable source IDs, not new display positions,
particularly when an edit changes a sort key.

```carrot
use radish.{DataTable, TableCell, TableColumn, TableRow}

fn main(): Result<()> {
    let columns = List<TableColumn>.from([TableColumn.new("Crop", 140.0)])
    let mut table = DataTable.new(columns, 120.0)
    assert(table.push(TableRow.new("r", ["Radish"])))
    assert(table.push(TableRow.new("b", ["Beet"])))
    let anchor = TableCell.new(table.source_id("r").unwrap(), 0)
    let plan = table.plan_paste_tsv(anchor, "Red radish\nGolden beet")?
    assert_eq(plan.rows, 2)
    assert_eq(plan.edits[1].target.source, table.source_id("b").unwrap())
    assert_eq(plan.edits[1].value.as_str(), "Golden beet")
    // Nothing changes while the app previews the proposed edits.
    assert_eq(table.row(1).unwrap().cells[0].as_str(), "Beet")
    Result.Ok(())
}
```

## Remove records without rebuilding the table

Call `remove_row(key)` when a sync reply removes a record. A draft stays open if
its row remains; deleting the edited row discards its draft. A surviving
selection stays on its record without pulling the viewport back to it. The
scroll position only clamps when the remaining content no longer reaches it.

```carrot
use radish.{DataTable, TableColumn, TableEvent, TableRow}

fn main() {
    let columns = List<TableColumn>.from([TableColumn.new("Crate", 160.0)])
    let mut table = DataTable.new(columns, 120.0)
    assert(table.push(TableRow.new("red", ["Chard"])))
    assert(table.push(TableRow.new("gold", ["Squash"])))
    let removed = table.source_id("red").unwrap()
    let kept = table.source_id("gold").unwrap()
    assert(table.remove_row("red"))
    assert(table.push(TableRow.new("red", ["Radishes"])))
    assert(!table.update(TableEvent.Select(removed, 0)))
    assert(table.update(TableEvent.Select(kept, 0)))
    assert_eq(table.selected().unwrap().key.as_str(), "gold")
}
```

`row(i)` reads the current display order. `Select` and `Edit` instead take
the immutable insertion ID from `source_id(key)`. A new row can reuse a
deleted key but not its ID.

> **Pass events straight through.** Pass events from `table.view` directly to
> `table.update` so queued clicks, navigation and edits keep their original
> targets. A hand-written `Commit` or `Input` is a command for the *current*
> draft, not a delayed edit for a particular record.

## Reorder by key

In the harvest queue, drag a crate to the red line or select it with the
arrow keys and press **Alt + Up** or **Alt + Down**. Escape cancels a drag.
Run the native example from the repository root, or pass a path to capture
the [mid-drag frame](../../#capture-reorder) without opening a window:

```shell
carrot run packages/radish/examples/reorder.ct
carrot run packages/radish/examples/reorder.ct -- reorder.png
```

Implement `ReorderItems` on your data and give the list a unique key. Keep
buttons and editors outside its passive rows. After each frame, forward
the event from `observe` so the list sees clipping and lost capture. Send
`Tick` events while `scrolling()` is true. When `update` returns a `Reorder`,
call `resolve` against the current data, remove the source, insert it at the
returned destination, and send `ReorderEvent.Refresh`. The source keeps its
identity even when it scrolls off screen.

The small complete model below wires the interface, view, typed events,
`resolve`/`Refresh`, and edge-scrolling timer. Its headless driver makes a
keyboard move, starts a pointer drag, advances one scroll tick, and cancels
with Escape without committing a second move.

```carrot
use radish.{
    App,
    Driver,
    Effect,
    Element,
    Input,
    Key,
    Modifiers,
    Program,
    ReorderEvent,
    ReorderItems,
    ReorderList,
    VirtualList,
    text,
}

struct Rows {
    keys: List<u64>,
}

Rows : ReorderItems {
    fn len(&self): usize {
        self.keys.len()
    }
    fn key_at(&self, index: usize): u64 {
        self.keys[index]
    }
    fn locate(&self, key: u64): Option<usize> {
        for i in 0..self.keys.len() {
            if self.keys[i] == key {
                return Option.Some(i)
            }
        }
        Option.None
    }
}

Rows {
    fn move_row(&mut self, from: usize, to: usize) {
        let key = self.keys[from]
        let mut i = from
        while i != to {
            let next = if i < to { i + 1 } else { i - 1 }
            self.keys[i] = self.keys[next]
            i = next
        }
        self.keys[to] = key
    }
}

struct Queue {
    items: Rows,
    list: ReorderList,
}

Queue : App<ReorderEvent> {
    fn view(&self): Element<ReorderEvent> {
        self.list
            .view(
                &self.items,
                "Packing order",
                240.0,
                |i, _selected, _dragging| text<ReorderEvent>("Crate {self.items.key_at(i)}"),
                |event| event,
            )
            .key("queue")
    }

    fn update_effect(&mut self, event: ReorderEvent): Effect<ReorderEvent> {
        let was_scrolling = self.list.scrolling()
        if let Option.Some(action) = self.list.update(event, &self.items) {
            if let Option.Some((from, to)) = self.list.resolve(action, &self.items) {
                self.items.move_row(from, to)
                let _ = self.list.update(ReorderEvent.Refresh, &self.items)
            }
        }
        if was_scrolling != self.list.scrolling() {
            if was_scrolling {
                return Effect.cancel_timer("queue-edge")
            }
            return Effect.every("queue-edge", 16, ReorderEvent.Tick(16))
        }
        Effect.none()
    }
}

fn observe(program: &mut Program<Queue, ReorderEvent>) {
    if let Option.Some(event) = program.model.list.observe(&program.tree, "queue") {
        program.send(event)
        let _ = program.frame()
    }
}

fn main() {
    let model = Queue {
        items: Rows { keys: List<u64>.from([10, 20, 30, 40, 50, 60]) },
        list: ReorderList.new(7, VirtualList.fixed(6, 28.0, 56.0)),
    }
    let mut d = Driver<Queue, ReorderEvent>.new(model, 240.0, 120.0)
    observe(&mut d.program)
    assert(d.focus("queue"))
    let _ = d.press(Key.Down, Modifiers.none())
    let mut alt = Modifiers.none()
    alt.alt = true
    let _ = d.press(Key.Down, alt)
    assert_eq(d.program.model.items.key_at(0), 20)
    assert_eq(d.program.model.items.key_at(1), 10)
    let area = d.bounds(d.find_key("queue").unwrap()).unwrap()
    let _ = d.input(Input.Down(area.x + 10.0, area.y + 14.0))
    let _ = d.input(Input.Move(area.x + 10.0, area.y + 55.0))
    assert(d.program.model.list.source().is_some())
    assert(d.program.model.list.scrolling())
    d.advance(16)
    observe(&mut d.program)
    let _ = d.press(Key.Escape, Modifiers.none())
    assert(d.program.model.list.source().is_none())
    assert(d.program.timers.is_empty())
    assert_eq(d.program.model.items.key_at(0), 20)
}
```

Call `observe` once after mount and after every frame, including a frame
that follows native focus loss. In a native app, use the same helper with
`runner.program` after `runner.step()`. Start or cancel the keyed timer only
when `scrolling()` changes; replacing it on every pointer event can starve
its tick. `Tick(16)` here corresponds to the timer's 16 logical milliseconds.

This six-row teaching model uses a linear `locate`. The
[full 100,000-crate example](https://github.com/RicardoMilos7/carrot/blob/main/packages/radish/examples/reorder.ct)
uses a dense reverse index, keeps identity through virtual unmounts, and
covers pointer, keyboard, accessibility and cancellation in its tests:

```shell
carrot test packages/radish/examples/reorder.ct
```

## Measure the workloads you care about

A tiny synthetic benchmark is useful for detecting regressions, not for
predicting frame rate. Measure layout, rendering, and native presentation
separately. The package's scroll benchmark moves a visible window through
100,000 rows; the software paint benchmark covers a first paint and then
unchanged or localized frames.

```shell
carrot bench packages/radish data_scroll --release
carrot bench packages/radish software_300_tiles --release
```

### Edit cost for a sorted table

To isolate the cost of editing a sorted table, build the standalone probe
from the repository root:

```shell
carrot build --release packages/radish/tools/table_edit_probe.ct -o radish-table-probe
./radish-table-probe
```

It prints microseconds for 300 edits of one cell in a table with 100,000
already-populated rows. Each edit changes the sort value without moving the
record to another part of the table. Rendering, window presentation, and
initial population are not timed. Use a separate benchmark for bulk
refreshes or edits that move records a long distance.

Reference run on a Linux x86-64 development VM: the median of seven paired
release runs went from **375.9 ms** with the previous full sort on every
edit to **0.056 ms** with the incremental update. A second paired run
measured **0.061 ms** after adding the stable row identities used for safe
deletion, about 17 ns more per edit. These numbers cover a single
unchanged-position edit sequence, not overall UI performance.

### Find cost per search turn

The Find probe reports median and p95 time per search turn for an ASCII
late match and a Unicode no-match in a 100,000-row tree:

```shell
carrot build --release packages/radish/tools/tree_find_probe.ct -o radish-find-probe
./radish-find-probe
```

Each case checks that it took 391 turns at a maximum of 256 rows per turn.
The timings include the logical-clock scheduler but not tree construction,
view layout, drawing, or native window presentation.

One optimized Linux x86-64 development VM run measured **4.52 µs median /
6.09 µs p95** per turn for the ASCII late match and **451 µs median /
754 µs p95** for the Unicode no-match. These are per-turn timings for the
two probe datasets, not end-to-end search latency or display performance.

## Build large galleries

Store a `VirtualGrid` in your model for an equal-column gallery. Use
`fixed` for an explicit column count or `auto_fit` for equal-width
columns based on the viewport. Update it with `resize` and `set_count`;
feed the scroll callback back to `scroll_by`. Give each cell an app-owned
key so a move between rows preserves identity while the cell stays mounted.
Resolve an ID to its new index before calling `reveal` after filtering.

To keep the same part of the gallery in view after a data change, call
`top_anchor()` before applying the change. It gives you the first source index
in the top visible row and the fraction of that row clipped above the viewport.
Save that item's stable key in your model. After applying the new order,
`set_count` and any `resize`, resolve the key to its new index and call
`restore_anchor(index, clipped_fraction)`. This puts its current row back at
the top, subject to the scroll bounds. If the item was removed, skip the
restore or pick a fallback key in your app. Unlike `reveal`, anchoring keeps
the partial row position; it does not select or focus an item.

For a keyboard picker, attach arrow, Page, Home and End key handlers to
its focusable cards. Use `navigate` and `reveal` in the update function
and request focus on the newly selected card. `set_rtl` mirrors columns
and arrow movement, not reading direction. The view keeps each card's
semantics and disables fully clipped overscan controls.

Fixed-column galleries can give a row a measured height with
`set_row_height(row, height)`. Cells in that row share the height, and
unmeasured rows keep the construction height. The visible row keeps its
clipped fraction through a measurement unless scroll bounds clamp it.
Measurements are by row position, not item key: clear or remeasure them
after a reorder. The measured index is bounded to 65,536 rows; growing
past that limit or emptying the gallery restores uniform heights.
Auto-fit galleries remain uniform. This is vertical virtualization, not
different widths within a row, masonry, or horizontal virtualization.

```shell
carrot run packages/radish/examples/virtual_gallery.ct
```

![Headless Radish gallery with a highlighted first tile and the visible window of a 100,000-item collection](/radish/virtual-gallery.png)

Save the example's headless screenshot or benchmark 60 scrolling layout
turns without GPU or window presentation:

```shell
carrot run packages/radish/examples/virtual_gallery.ct -- --capture gallery.png
carrot bench packages/radish virtual_grid_scroll --release
```

Reference run on a shared Linux x86-64 VM: **4.03 ms median per
60 scroll-and-layout turns** across 12 optimized samples (about 67 µs
per turn in this workload). The probe starts from an empty retained tree,
builds the visible 100,000-item gallery window and reconciles each scroll.
It does not paint or present frames, and is not a GPU or desktop latency
measurement.

## Arrange clips on a timeline

`TimelineEditor` shows tracks of `TimelineClip` values on a tick grid at a
fixed rate. Drag a clip to move it, or its edges to trim it; trims keep the
source offset in step. With the keyboard, arrows move the selected clip one
tick (Shift for ten), Alt+arrows trim its start and Ctrl+arrows its end.
Clips snap to the playhead and to other clips' edges within 8 pixels unless
snapping is off. A move that would overlap another clip on the track is
refused. `update` returns a `TimelineEdit` with the clip before and after,
and Undo and Redo keep 100 steps. Clips outside the visible range are not
built.

```carrot
use radish.{ClipPart, TimelineClip, TimelineEditor, TimelineEvent, TimelineTrack}

fn main() {
    let clips = List<TimelineClip>.from([TimelineClip.new(1, "Intro", 0, 24), TimelineClip.new(2, "Talk", 48, 96)])
    let mut edit = TimelineEditor.new(24, List<TimelineTrack>.from([TimelineTrack.new(1, "Voice", clips)])).unwrap()
    let change = edit.update(TimelineEvent.Nudge(2, ClipPart.Move, -10)).unwrap()
    assert_eq(change.after.start, 38)
    assert_eq(edit.timestamp(change.after.start).as_str(), "0:01:14")
    let _ = edit.view(640.0, |event| event)
}
```

`packages/radish/examples/timeline.ct` edits a two-track timeline.

## Dock panels in tabs and splits

`Dock` lays out `DockPanel`s in tab groups and resizable splits. Drag a tab onto
another group's center to join it, or onto an edge to split beside it; a
highlighted drop hint shows the target first, and Escape cancels. From the
keyboard, Alt+Shift+arrows move the focused tab to a side, Ctrl+Shift+Left
and Right reorder it, and Ctrl+W closes it. Closed panels stay in `panels()` and can be opened
again. `encode()` writes a small text layout, and `restore` reads one back,
reporting unknown, missing and duplicate panels instead of failing.

A tab under the pointer or being pressed uses the same quiet fill as a ghost
button, so its title keeps the theme's text color. High contrast draws a line
instead.

```carrot
use radish.{Dock, DockEvent, DockPanel, DockPlace, text}

fn main() {
    let panels = List<DockPanel>.from([DockPanel.new("files", "Files"), DockPanel.new("editor", "Editor")])
    let mut dock = Dock.new(panels).unwrap()
    assert(dock.update(DockEvent.Move("files".to_string(), "editor".to_string(), DockPlace.Left)))
    let saved = dock.encode()
    let mut again = Dock.new((*dock.panels()).clone()).unwrap()
    assert(again.restore(saved.as_str()).unwrap().missing.is_empty())
    assert_eq(again.encode(), saved)
    let _ = dock.view(800.0, 600.0, |id| text<DockEvent>(id), |event| event)
}
```

`packages/radish/examples/dock_workspace.ct` saves and restores a workspace.

## Review a text diff

`DiffView` shows `DiffBlock`s of unchanged lines and numbered changes,
side by side, or unified below 480 pixels or on request. Rows are virtual, so
long files stay fast. F7 and Shift+F7 (or Alt+Down and Alt+Up) move between
changes and announce their position. With `decide` set, every change offers
Accept and Reject buttons; your app applies the decisions. Tabs expand with
`expand_tabs` at `tab_width` columns, and wide characters count as two.

```carrot
use radish.{DiffBlock, DiffChange, DiffDecision, DiffEvent, DiffView}

fn main() {
    let change = DiffChange { id: 7, before: List<String>.from(["a".to_string()]), after: List<String>.from(["b".to_string()]) }
    let mut view = DiffView.new(List<DiffBlock>.from([DiffBlock.Change(change)]), true).unwrap()
    view.update(DiffEvent.Next)
    view.update(DiffEvent.Decide(7, Option.Some(DiffDecision.Accept)))
    assert_eq(view.decision(7), Option.Some(DiffDecision.Accept))
    let _ = view.view(|event| event)
}
```

`packages/radish/examples/diff_review.ct` reviews a small patch.

## Browse a folder of images

`packages/radish/examples/image_browser.ct` is a complete image browser built
from public pieces: a virtual grid, `Effect.latest` to decode the visible
thumbnails, `Effect.cancel_task` for rows that scroll away, at most 24 decodes
in flight, and a cache of 96 thumbnails evicted least recently used. A failed
decode shows Retry, sorting keeps the selection, and Enter opens a preview that
Escape closes with focus back on the thumbnail.

```shell
carrot run packages/radish/examples/image_browser.ct
carrot run packages/radish/examples/image_browser.ct -- --dir ~/Pictures
carrot test packages/radish/examples/image_browser.ct
```

Without `--dir` it generates 500 sample images. Decoding a real folder reads
only the files it shows.
