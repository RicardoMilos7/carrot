use turnip.{App, TestClient}

/// The application, built the same way by `main` and by the tests.
fn app(): App {
    App
        .new()
        .get("/", || { "Hello from __NAME__!".to_string() })
}

fn main(): Result<()> {
    app().run()
}

test "the front page answers" {
    let client = TestClient.new(app())
    client.get("/").send().expect_text("Hello from __NAME__!")
}
