# User Interfaces with Radish

Radish builds desktop, browser, and native Android and iOS interfaces from one
Carrot program. The import is `use radish`; it never goes in `carrot.toml`. For
a **terminal** interface use the `beet` package, or `console` for colors, progress
bars, prompts, and tables.

Docs: [Radish handbook](https://ricardomilos7.github.io/carrot/radish/docs/)
(forms, data tables, styling, desktop, browser, mobile, testing) and the
[API](https://ricardomilos7.github.io/carrot/api/). In a Carrot checkout, see
`packages/radish/examples/`. Radish is under development; read the handbook's
support status before you promise a platform.

## Model, View, Message, Update

- The **model** is an ordinary struct that owns the durable state.
- `view(&self)` is pure and returns an owned `Element<Msg>`.
- A **message** is an enum of user intent. It must be `Clone`.
- `update(&mut self, msg)` is the only place that changes the model. Implement
  `update_effect` **instead** when a message starts work.

```carrot
use radish.{App, Driver, Element, button, column, row, text, text_input}

enum Msg : Clone {
    Edited(String),
    Add,
    Remove(u64),
}

struct Item : Clone {
    id: u64,
    title: String,
}

struct Todo {
    draft: String,
    items: List<Item>,
    next_id: u64,
}

Todo {
    fn new(): Todo {
        Todo { draft: String.new(), items: .new(), next_id: 1 }
    }
}

Todo : App<Msg> {
    fn view(&self): Element<Msg> {
        let mut rows = List<Element<Msg>>.new()
        for item in self.items.iter() {
            rows.push(row([
                text<Msg>(item.title),
                button("Remove").on_press(Msg.Remove(item.id)).key("remove"),
            ]).spacing(8.0).key("item-{item.id}"))
        }
        column([
            row([
                text_input<Msg>(self.draft, "What next?").on_input(Msg.Edited).key("draft"),
                button("Add").on_press(Msg.Add).key("add"),
            ]).spacing(8.0),
            radish.column_of<Msg>(rows).spacing(4.0),
            text<Msg>("{self.items.len()} left").key("count"),
        ]).padding(16.0).spacing(8.0)
    }

    fn update(&mut self, message: Msg) {
        match message {
            Msg.Edited(value) => { self.draft = value }
            Msg.Add => {
                if !self.draft.trim().is_empty() {
                    self.items.push(Item { id: self.next_id, title: self.draft.clone() })
                    self.next_id += 1
                    self.draft = String.new()
                }
            }
            Msg.Remove(id) => { self.items.retain(|item| item.id != id) }
        }
    }
}

test "an item is added" {
    let mut d = Driver<Todo, Msg>.new(Todo.new(), 480.0, 320.0)
    assert(d.click("draft"))?
    assert(d.type_text("milk"))?
    assert(d.click("add"))?
    assert_eq(d.program.model.items.len(), 1)?
    assert(d.find_text("1 left").is_some())?
}
```

- **Keys are identity.** Give siblings stable, unique keys from the model's id,
  not the index: they keep focus, selection, and undo across rebuilds.
- `column`, `row`, `stack`, `wrap`, and `grid` take an array; use `column_of`,
  `row_of`, and so on for a `List` built in a loop.
- **Compose** by giving a child its own message type and wrapping it:
  `child_view().map<Msg>(Msg.Child)`.
- `Driver` runs the real app with no display: `click(key)`, `type_text`,
  `press(key, mods)`, `find_text`, and `d.program.model`. Test this way first.

## Background Work

Return an `Effect<Msg>` from `update_effect`, or from `init_effect` for work
before the first view. Never block in `view` or `update`.

| Effect | Does |
| --- | --- |
| `Effect<Msg>.none()`, `.batch([a, b])` | nothing; several |
| `.perform(\|\| Msg.Loaded(load()))` | runs owned work on a worker and delivers the message |
| `.latest("search", \|\| ...)` | the same, replacing the last one with that key |
| `.after(ms, msg)`, `.debounce(key, ms, msg)`, `.every(key, ms, msg)` | timers |
| `.cancel_task(key)`, `.cancel_timer(key)`, `.cancel_scope(name)` | stop delivery (not side effects already made) |

Closures given to an effect own their captures: clone what the work needs out
of the model first. In a headless test, `program.advance(ms)` moves the timers.

## Running and Packaging

Mark the function that makes the first model. The runner writes `main`, so an
annotated app has none of its own:

```carrot fragment
use radish.{App, Element, radish_app}

#[radish_app(model: Todo, message: Msg)]
fn initial(): Todo {
    Todo.new()
}
```

The `radish` command (`packages/radish-cli`, installed from a matching checkout
with `carrot install --path packages/radish-cli --offline`) reads `radish.toml`:

| Command | Does |
| --- | --- |
| `radish new counter`, `radish init` | a new project; a manifest for an existing one |
| `radish check`, `radish config`, `radish doctor --target android` | type-check; settings; tool setup |
| `radish dev`, `radish serve` | rebuild and restart on edits; the same in a browser |
| `radish build --release --target wasm32-browser` | build for `native`, `wasm32-browser`, `android`, `ios-simulator`, `ios` |
| `radish bundle --target native` | a release archive |

An annotated entry is built as a standalone source file: it can use official
packages, but not the surrounding `carrot.toml` dependencies. Set `entry = "."`
for a package with its own `main` (not possible for mobile).
