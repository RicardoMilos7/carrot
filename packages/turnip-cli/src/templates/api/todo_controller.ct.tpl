use turnip.{Controller, Error, Json, delete, get, post, routes, status}

use todo.{NewTodo, Todo}
use todo_service.TodoService

/// The `/todos` resource.
#[routes("/todos")]
struct Todos : Controller {
    service: Shared<TodoService>,
}

Todos {
    /// Every todo.
    #[get("/")]
    fn list(&self): Json<List<Todo>> {
        Json(self.service.get().list())
    }

    /// One todo.
    #[get("/:id")]
    fn show(&self, id: u64): Result<Json<Todo>, Error> {
        Result.Ok(Json(self.service.get().get(id)?))
    }

    /// Adds a todo.
    #[post("/"), status(201)]
    fn create(&self, body: Json<NewTodo>): Result<Json<Todo>, Error> {
        Result.Ok(Json(self.service.get().create(body.value.title.as_str())?))
    }

    /// Marks a todo done.
    #[post("/:id/done")]
    fn complete(&self, id: u64): Result<Json<Todo>, Error> {
        Result.Ok(Json(self.service.get().complete(id)?))
    }

    /// Removes a todo.
    #[delete("/:id")]
    fn remove(&self, id: u64): Result<(), Error> {
        self.service.get().delete(id)
    }
}
