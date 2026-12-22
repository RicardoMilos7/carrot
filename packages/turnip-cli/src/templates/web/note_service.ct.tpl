use std.serialize.default

use turnip.{Service, Settings, settings}

use note_store.NoteStore

/// The `[notes]` section of the configuration.
#[settings("notes")]
struct NoteSettings : Deserialize, Settings {
    #[default("default_max_items")] max_items: usize,
}

// lint: allow(dead_code)
priv fn default_max_items(): usize {
    50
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
