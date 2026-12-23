// Where notes are kept: in memory, so they are lost on restart. Replace it with a database behind the same methods.

use std.sync.Mutex

/// A store shared between requests.
struct NoteStore {
    priv notes: Mutex<List<String>>,
}

NoteStore {
    /// An empty store.
    fn new(): NoteStore {
        NoteStore { notes: Mutex.new(List<String>.new()) }
    }

    /// Every note, newest first.
    fn all(&self): List<String> {
        self.notes.lock(|notes|: List<String> { (*notes).clone() })
    }

    /// Adds a note, keeping at most `limit`.
    fn add(&self, text: str, limit: usize) {
        let text = text.to_string()
        self.notes.lock(|notes| {
            notes.insert(0, text.clone())
            while notes.len() > limit {
                let _ = notes.pop()
            }
        })
    }
}
