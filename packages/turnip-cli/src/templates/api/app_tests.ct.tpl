// Requests through the whole application, with no socket.

use turnip.TestClient

use main.app
use todo.Todo

test "a todo is created, read, completed, and removed" {
    let client = TestClient.new(app())
    client.post("/todos").header("Content-Type", "application/json").text("not json").send().expect_status(400)
    client
        .post("/todos")
        .header("Content-Type", "application/json")
        .text("{{\"title\":\"Write tests\"}}")
        .send()
        .expect_status(201)
    client.get("/todos/1").send().expect_json(&Todo { id: 1, title: "Write tests".to_string(), done: false })
    client.post("/todos/1/done").send().expect_contains("\"done\":true")
    client.delete("/todos/1").send().expect_status(204)
    client.get("/todos/1").send().expect_status(404)
}

test "a blank title is refused" {
    let client = TestClient.new(app())
    client
        .post("/todos")
        .header("Content-Type", "application/json")
        .text("{{\"title\":\"  \"}}")
        .send()
        .expect_status(422)
        .expect_contains("/title")
}

test "the store limit is a setting" {
    let client = TestClient.new(app().set("todos.max_items", "0"))
    client
        .post("/todos")
        .header("Content-Type", "application/json")
        .text("{{\"title\":\"a\"}}")
        .send()
        .expect_status(409)
}
