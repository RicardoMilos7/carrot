use turnip.{Service, Settings, settings}

use note_store.NoteStore

/// The `[notes]` section of the configuration.
#[settings("notes")]
struct NoteSettings : Deserialize, Settings {
    max_items: usize,
}

/// What can be done with notes.
struct NoteService : Service {
    store: Shared<NoteStore>,
    settings: Shared<NoteSettings>,
}

NoteService {
    fn list(&self): List<String> {
        self.store.get().all()
    }

    fn add(&self, text: str) {
        self.store.get().add(text.trim(), self.settings.get().max_items)
    }
}
