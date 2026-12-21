# Test support

`check_model` runs the same seed-driven commands against a reference model and
a system under test. It returns the first mismatch with both results, the seed,
and the exact input prefix. Use it with `#[property]`, which provides
deterministic seeds, shrinking through `std.testing.Arbitrary`, and saved
regression replay. Identical initial states and generators reproduce a trace. If you have the
actual commands, `replay_model` checks them directly without regenerating
them. `reduce_model` tries removing chunks from that sequence, retaining the
same expected/observed mismatch. Each attempt starts from cloned model and
subject states; avoid callbacks that mutate shared external state. The
budget limits additional replay attempts after the baseline run.

For snapshots, prepare structured text with `snapshot_json` or
`snapshot_yaml`, then use the existing inline or file `assert_snapshot`.
Use `display: true` to snapshot raw rendered text. The JSON helper redacts an
entire value when its key exactly matches a configured name, at any nesting
depth. It keeps existing key order and numeric spellings. For readable YAML
block output, pass a safe caller-selected projection to `snapshot_yaml`.
For key-based redaction, use `snapshot_yaml_redacted`, which produces
JSON-compatible YAML flow text and does not expose the original values.

```carrot
use test_support.snapshot_json

struct Status : Serialize {
    state: String,
    request_id: String,
}

test "stable response" {
    let value = Status { state: "ready".to_string(), request_id: "varying".to_string() }
    let keys = ["request_id"]
    let text = snapshot_json(&value, keys[0..1])?
    assert_snapshot(text.as_str(), @r#"{"state":"ready","request_id":"<redacted>"}"#, display: true)
}
```

By default, changed snapshots fail tests and show a diff. Use `carrot test
--review` to accept individual changes or `--bless` to accept all selected
snapshots. In CI, leave both flags off.
