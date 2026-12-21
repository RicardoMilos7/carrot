# The same notes model in a terminal and a window

This sample explores sharing application state across TUI and Radish without
sharing widgets. The model accepts Previous, Next, Archive and Restore messages.
Its update reports whether selection or notes changed; neither adapter dictates
how the domain updates work. Archive and restore are in-memory only, with a
single restore slot.

From the corresponding package directory:

| Directory | Command | What it does |
| --- | --- | --- |
| `model` | `carrot test --offline --interpret src/lib.ct` | Tests navigation, archive, empty state and restore without a UI |
| `terminal` | `carrot run --offline` | TUI view; arrows, a/r, q |
| `desktop` | `carrot run --offline` | Radish view; Previous, Next, Archive and Restore buttons |

Run `carrot tree` in each directory to compare the resolved package dependencies.
The model has no declared dependencies and both binaries include it. The terminal
binary adds TUI, not Radish. The desktop binary adds Radish and its transitive
dependencies, not TUI. If the model pulled in either UI package, both adapters
would inherit that dependency even though only one needs it. This compares
resolved package dependencies; it does not measure native dynamic links or binary
sizes after dead-code elimination.
