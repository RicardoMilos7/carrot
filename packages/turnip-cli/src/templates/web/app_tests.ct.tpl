// Requests through the whole application, with no socket. The client keeps the session cookie, as a browser does.

use turnip.{TestClient, TestResponse}

use main.app

// The value of the form's hidden token.
priv fn token_of(page: &TestResponse): String {
    let text = page.text()
    let marker = "name=\"_csrf\" value=\""
    let start = text.find_str(marker).unwrap() + marker.len()
    let rest = text[start..text.len()]
    rest[0..rest.find('"').unwrap()].to_string()
}

test "a note is added by the form" {
    let client = TestClient.new(app())
    let page = client.get("/").send().expect_status(200).expect_contains("No notes yet.")
    let token = token_of(&page)
    client.post("/notes").form([("_csrf", token.as_str()), ("text", "Buy milk")]).send().expect_status(303)
    client.get("/").send().expect_contains("Note added").expect_contains("Buy milk")
}

test "a form without its token is refused" {
    let client = TestClient.new(app())
    let _ = client.get("/").send()
    client.post("/notes").form([("text", "forged")]).send().expect_status(403)
}

test "a blank note is refused and the page says why" {
    let client = TestClient.new(app())
    let page = client.get("/").send()
    let token = token_of(&page)
    client.post("/notes").form([("_csrf", token.as_str()), ("text", "   ")]).send().expect_status(303)
    client.get("/").send().expect_contains("class=\"error\"")
}

test "the stylesheet is served" {
    let client = TestClient.new(app())
    client.get("/assets/app.css").send().expect_status(200).expect_contains("font")
}
