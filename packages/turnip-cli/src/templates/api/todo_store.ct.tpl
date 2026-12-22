// Where todos are kept: in memory, so they are lost on restart. Replace it with a database behind the same methods.

use std.sync.Mutex

use todo.Todo

priv struct Contents {
    next_id: u64,
    todos: List<Todo>,
}

/// A store shared between requests.
struct TodoStore {
    priv contents: Mutex<Contents>,
}

TodoStore {
    /// An empty store.
    fn new(): TodoStore {
        TodoStore { contents: Mutex.new(Contents { next_id: 1, todos: List<Todo>.new() }) }
    }

    /// Every todo, oldest first.
    fn all(&self): List<Todo> {
        self.contents.lock(|c|: List<Todo> { c.todos.clone() })
    }

    /// The todo with `id`.
    fn find(&self, id: u64): Option<Todo> {
        self.contents.lock(|c|: Option<Todo> {
            for todo in c.todos.iter() {
                if todo.id == id {
                    return Option.Some(todo.clone())
                }
            }
            Option.None
        })
    }

    /// Stores a new todo, unless the store already holds `limit`.
    fn add(&self, title: str, limit: usize): Option<Todo> {
        let title = title.to_string()
        self.contents.lock(|c|: Option<Todo> {
            if c.todos.len() >= limit {
                return Option.None
            }
            let todo = Todo { id: c.next_id, title: title.clone(), done: false }
            c.next_id += 1
            c.todos.push(todo.clone())
            Option.Some(todo)
        })
    }

    /// Marks a todo done.
    fn complete(&self, id: u64): Option<Todo> {
        self.contents.lock(|c|: Option<Todo> {
            for i in 0..c.todos.len() {
                if c.todos[i].id == id {
                    c.todos[i].done = true
                    return Option.Some(c.todos[i].clone())
                }
            }
            Option.None
        })
    }

    /// Removes a todo; `false` when there is none with `id`.
    fn remove(&self, id: u64): bool {
        self.contents.lock(|c|: bool {
            for i in 0..c.todos.len() {
                if c.todos[i].id == id {
                    let _ = c.todos.remove(i)
                    return true
                }
            }
            false
        })
    }
}
