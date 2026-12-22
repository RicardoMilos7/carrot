use turnip.{
    Controller,
    Error,
    Flash,
    Form,
    Redirect,
    Request,
    Validate,
    View,
    ViewResponse,
    get,
    length,
    not_blank,
    post,
    routes,
}

use note_service.NoteService

priv struct Page : Serialize {
    notes: List<String>,
}

/// The form of the front page. Every rule is checked before the note is stored.
struct NewNote : Deserialize, Validate {
    #[not_blank, length(max: 200)] text: String,
}

/// The front page and its form.
#[routes("/")]
struct Notes : Controller {
    service: Shared<NoteService>,
}

Notes {
    /// The notes and the form that adds one.
    #[get("/")]
    fn index(&self): ViewResponse {
        View("index", Page { notes: self.service.get().list() })
    }

    /// Adds a note and goes back to the page, keeping what was typed when the form is refused.
    #[post("/notes")]
    fn create(&self, form: Result<Form<NewNote>, Error>, flash: Flash, req: &Request): Redirect {
        match form {
            Result.Ok(found) => {
                self.service.get().add(found.value.text.as_str())
                flash.success("Note added")
                Redirect.to("/")
            }
            Result.Err(rejected) => flash.back_with(req, &rejected),
        }
    }
}
