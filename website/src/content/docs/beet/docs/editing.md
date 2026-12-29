---
title: Text editing and forms
description: Single-line inputs, multiline editors with grapheme cursors and undo/redo, plus forms with sync and async validation.
---

Beet separates editing state (`TextState`) from presentation (`TextInput` and `TextArea`) so your application owns the
text and can inspect or test it directly.

## Single-line and multiline editing

Length limits count visible glyphs in the edited text. A split accent or emoji joiner can extend the last glyph even at the limit; an additional independent glyph is refused.

`TextState.line()` and `TextState.multiline()` support grapheme-cluster cursor motion, word and line jumps, selection,
bracketed paste, undo/redo history, placeholders, max length, read-only mode, and password masking:

```carrot
use beet.{Buffer, Rect, TextInput, TextState, Theme, key_script}

test "text input edits, masks, and undoes" {
    let mut state = TextState.line().masked('*')
    for input in key_script("\"secret\"").unwrap().iter() {
        let _ = state.handle(&input)
    }
    assert_eq(state.text().as_str(), "secret")?
    let mut buf = Buffer.empty(Rect.new(0, 0, 10, 1))
    TextInput.new().theme(Theme.beet()).render_stateful(Rect.new(0, 0, 10, 1), &mut buf, &mut state)
    assert(buf.plain().contains("******"))?
    assert(!buf.plain().contains("secret"))?
}
```

## Forms and validation

`Form` coordinates multiple fields, labels, required/custom checks, cross-field checks, and ticketed asynchronous
validation (so stale network checks never clear or overwrite a newer edit). Errors appear once a field is blurred or
submission is attempted.

See [`packages/beet/examples/signup.ct`](https://github.com/RicardoMilos7/carrot/blob/main/packages/beet/examples/signup.ct)
for a complete multi-field registration form with async username availability checks.
