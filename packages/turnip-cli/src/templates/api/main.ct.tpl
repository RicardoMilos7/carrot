use turnip.{ApiInfo, App}

use todo_controller.Todos
use todo_service.TodoService
use todo_store.TodoStore

/// The application, built the same way by `main` and by the tests.
fn app(): App {
    App
        .new()
        .provide(TodoStore.new())
        .service<TodoService>()
        .controller<Todos>()
        .openapi(ApiInfo.new("__NAME__", "0.1.0"))
}

fn main(): Result<()> {
    app().run()
}
