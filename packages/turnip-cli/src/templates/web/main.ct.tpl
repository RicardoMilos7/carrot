use turnip.{App, MemorySessionStore, SessionLayer, StaticFiles, Views}
use note_store.NoteStore
use notes_controller.Notes
use note_service.NoteService

// The templates and files are part of the program. In the `dev` profile templates are read again when they change.
priv fn views(): Views {
    Views
        .embedded([
            ("layout.html", embed("views/layout.html")),
            ("index.html", embed("views/index.html")),
        ])
        .reload_from("src/views")
        .assets("/assets", assets())
}

priv fn assets(): StaticFiles {
    StaticFiles.embedded().file("app.css", embed("public/app.css"))
}

/// The application, built the same way by `main` and by the tests.
fn app(): App {
    App
        .new()
        .layer(SessionLayer.new(MemorySessionStore.new(10000)))
        .views(views())
        .assets("/assets", assets())
        .provide(NoteStore.new())
        .service<NoteService>()
        .controller<Notes>()
}

fn main(): Result<()> {
    app().run()
}
