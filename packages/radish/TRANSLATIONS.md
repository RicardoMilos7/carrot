# Static app translations

Mark app-owned strings with `radish_text`. The prototype Radish CLI source
extractor recognizes explicitly marked top-level functions. It does not import or
execute the app, and does not change `UiLocale`, its built-in widget labels, or
runtime rendering:

```carrot
use radish.radish_text

#[radish_text(id: "home.greeting", fallback: r"Welcome, {name}!")]
fn greeting() {}
```

The catalog keeps stable IDs, fallback text, placeholder names, and a
zero-based half-open byte span in the source file. Duplicate source IDs,
stale localizations, and mismatched placeholder sets are reported with
the responsible declaration span. Translators may reorder and repeat named
placeholders. Literal braces use `{{` or `}}`.

Export a catalog to JSON on stdout:

```sh
radish catalog src/home.ct src/feed.ct > source-catalog.json
```

Add one or more `--translation path.ct` arguments to validate one
localization against that catalog. Stale keys and placeholder mismatches
exit unsuccessfully and report source spans on stderr. Missing keys remain
allowed so apps can retain their original fallback text.
