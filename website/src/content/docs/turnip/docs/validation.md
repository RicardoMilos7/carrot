---
title: Validation
description: Declare rules on fields and get every violation back as a 422 with JSON pointers.
---

List `Validate` on a struct and annotate its fields. `Json<T>`, `Form<T>`, and `Query<T>` check the value before the
handler runs.

```carrot
use turnip.{App, Json, TestClient, Validate, email, length, range}

struct NewUser : Deserialize, Serialize, Validate {
    #[length(min: 1, max: 20)] name: String,
    #[email] email: String,
    #[range(min: 13.0)] age: u8,
}

fn create(body: Json<NewUser>): String {
    body.value.name.clone()
}

fn app(): App {
    App.new().post("/users", create)
}

test "every wrong field is reported" {
    let bad = NewUser { name: String.new(), email: "nope".to_string(), age: 9 }
    let answer = TestClient.new(app()).post("/users").json(&bad).send()
    let _ = answer
        .expect_status(422)
        .expect_contains("\"pointer\":\"/name\"")
        .expect_contains("\"pointer\":\"/email\"")
        .expect_contains("\"pointer\":\"/age\"")
}
```

The answer is [Problem Details](/turnip/docs/responses/) with an `errors` list. Each entry has a JSON `pointer` (with
the names used on the wire), a `code`, and a `message`. At most 1000 entries are reported.

## Rules

| Annotation | Checks |
| --- | --- |
| `length(min:, max:)` | characters of a `String` |
| `items(min:, max:)` | entries of a `List`, `Map`, or `Set` |
| `range(min:, max:)` | a number; write the bounds as `1.0` |
| `not_blank` | text with a character that is not white space |
| `email` | the shape of an email address, not that it exists |
| `url` | an absolute `http` or `https` URL with a host |
| `pattern("regex")` | a match; use `^` and `$` to match the whole text |
| `one_of("a,b")` | one of the listed values |
| `required` | an `Option` that must be present |
| `matches_field("other")` | the same value as another field |
| `check(fn)`, `check_number(fn)` | your own function; its `Err` is the message |
| `nested` | asserts that the inner type has rules |

Nested structs, options, lists, maps, and `Shared` values with rules are checked without `nested`. A validated field
is not `priv`. A mistake in an annotation, such as a bad regular expression, is a compile-time error that names the
type and field once a handler uses the type.

## Rules across fields

Leave `Validate` out of the struct's list and write the interface yourself. The field annotations still apply.

```carrot
use turnip.{Validate, Violations, length}

struct Signup : Deserialize {
    #[length(min: 8)] password: String,
    repeat: String,
}

Signup : Validate {
    fn rules(&self, violations: &mut Violations) {
        if self.password != self.repeat {
            violations.add("/repeat", "mismatch", "must match the password")
        }
    }
}
```

## Translated messages

Messages are English. To translate them, provide an `i18n` catalog:
`app.provide(ValidationMessages.new(catalog))`. The catalog is looked up for the request's `Accept-Language` under
`validation-<code>` (`-min` and `-max` for one bound of `length`, `range`, and `items`).

`check_valid(&value)` runs the rules anywhere, such as in a job.
