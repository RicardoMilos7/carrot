// The rules of the application, away from HTTP: the controller only translates requests and answers.

use std.serialize.default

use turnip.{Error, Service, Settings, settings}

use todo.Todo
use todo_store.TodoStore

/// The `[todos]` section of the configuration.
#[settings("todos")]
struct TodoSettings : Deserialize, Settings {
    #[default("default_max_items")] max_items: usize,
}

// lint: allow(dead_code)
priv fn default_max_items(): usize {
    100
}

/// What can be done with todos.
struct TodoService : Service {
    store: Shared<TodoStore>,
    settings: Shared<TodoSettings>,
}

TodoService {
    fn list(&self): List<Todo> {
        self.store.get().all()
    }

    fn get(&self, id: u64): Result<Todo, Error> {
        match self.store.get().find(id) {
            Option.Some(todo) => Result.Ok(todo),
            Option.None => Result.Err(Error.not_found("there is no such todo")),
        }
    }

    fn create(&self, title: str): Result<Todo, Error> {
        match self.store.get().add(title.trim(), self.settings.get().max_items) {
            Option.Some(todo) => Result.Ok(todo),
            Option.None => Result.Err(Error.conflict("the list is full")),
        }
    }

    fn complete(&self, id: u64): Result<Todo, Error> {
        match self.store.get().complete(id) {
            Option.Some(todo) => Result.Ok(todo),
            Option.None => Result.Err(Error.not_found("there is no such todo")),
        }
    }

    fn delete(&self, id: u64): Result<(), Error> {
        if self.store.get().remove(id) {
            Result.Ok(())
        } else {
            Result.Err(Error.not_found("there is no such todo"))
        }
    }
}
