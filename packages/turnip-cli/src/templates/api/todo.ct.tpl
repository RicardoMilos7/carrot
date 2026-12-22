// The data the API reads and writes.

use turnip.{Validate, length, not_blank}

/// A stored todo.
struct Todo : Serialize, Deserialize, Clone, Eq, Debug {
    id: u64,
    title: String,
    done: bool,
}

/// The body of a request to create one. Every rule is checked before the handler runs.
struct NewTodo : Deserialize, Validate {
    #[not_blank, length(max: 200)]
    title: String,
}
