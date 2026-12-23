//! Built-in derive bodies are themselves parsed, generated Carrot source. Reuse that pure parse
//! independently of the surrounding file's identity; attributes and type checking always run again.
use carrot_ctlib::ast_codec::{decode_file, encode_file};
use carrot_ctlib::codec::{DResult, Decode, Decoder, Encode, Encoder};
use carrot_ctlib::format::Error;
use carrot_diag::{Diagnostics, FileId, Span};
use carrot_syntax::ast::File;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

// A large generated impl is still fully supported; if it would monopolize the memo, parse it normally.
const ENTRIES: usize = 128;
const ENTRY_BYTES: usize = 64 * 1024;
const TOTAL_BYTES: usize = 1024 * 1024;
const MIN_TEXT: usize = 96;
type Key = Arc<str>;

#[derive(Clone)]
struct Entry {
    lo: u32,
    hi: u32,
    bytes: Arc<[u8]>,
}

#[derive(Default)]
struct Table {
    entries: BTreeMap<Key, Entry>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct Cache {
    table: Mutex<Table>,
    hits: AtomicUsize,
    parses: AtomicUsize,
}

impl Cache {
    pub fn counts(&self) -> (usize, usize) {
        (self.hits.load(Ordering::Relaxed), self.parses.load(Ordering::Relaxed))
    }

    pub fn evict(&mut self, limit: usize) {
        let table = self.table.get_mut().unwrap();
        while table.entries.len() > limit {
            if let Some((key, entry)) = table.entries.pop_last() {
                table.bytes -= key.len() + entry.bytes.len();
            }
        }
    }

    pub fn parse(&self, id: FileId, text: &str, diags: &mut Diagnostics, limit: usize) -> File {
        if limit == 0 {
            return carrot_syntax::parse(id, text, diags);
        }
        carrot_syntax::parse_with_derives(id, text, diags, &mut |generated, span| {
            self.generated(generated, span, limit)
        })
    }

    fn generated(&self, text: &str, span: Span, limit: usize) -> File {
        if !(MIN_TEXT..=ENTRY_BYTES).contains(&text.len()) {
            return carrot_syntax::derive::parse_generated(span.file, text, span).0;
        }
        // The small bounded key is the generated text itself. Exact comparison avoids both a hash
        // collision assumption and spending more time hashing short generated text than parsing it.
        // Unlock before decoding. Parallel parsing shares immutable byte buffers only. No target-
        // or order-dependent policy can enter this parse: the input is the complete generated text.
        let cached = self.table.lock().unwrap().entries.get(text).cloned();
        if let Some(entry) = cached {
            match decode_file(&entry.bytes, span.file) {
                Ok(mut ast) => {
                    // The decoder already relocates file IDs. An edit after the derive doesn't
                    // move it: avoid walking the generated body just to rewrite identical spans.
                    if entry.lo != span.lo || entry.hi != span.hi {
                        carrot_syntax::spans::map_spans(&mut ast, &mut |s| *s = span);
                    }
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    return ast;
                }
                Err(_) => {
                    let mut table = self.table.lock().unwrap();
                    if table.entries.get(text).is_some_and(|now| Arc::ptr_eq(&now.bytes, &entry.bytes)) {
                        table.entries.remove(text);
                        table.bytes -= text.len() + entry.bytes.len();
                    }
                }
            }
        }
        self.parses.fetch_add(1, Ordering::Relaxed);
        let (ast, ok) = carrot_syntax::derive::parse_generated(span.file, text, span);
        let limit = limit.min(ENTRIES);
        if ok {
            let can_store = |table: &Table| table.entries.len() < limit && table.bytes < TOTAL_BYTES;
            if can_store(&self.table.lock().unwrap()) {
                let bytes = encode_file(span.file, &ast);
                let mut table = self.table.lock().unwrap();
                if can_store(&table)
                    && bytes.len() <= ENTRY_BYTES
                    && table.bytes + text.len() + bytes.len() <= TOTAL_BYTES
                    && !table.entries.contains_key(text)
                {
                    table.bytes += text.len() + bytes.len();
                    table.entries.insert(Arc::from(text), Entry { lo: span.lo, hi: span.hi, bytes: bytes.into() });
                }
            }
        }
        ast
    }

    pub fn write(&self, e: &mut Encoder) {
        let table = self.table.lock().unwrap();
        e.uint(table.entries.len() as u128);
        for (key, entry) in &table.entries {
            e.bytes(key.as_bytes());
            entry.lo.encode(e);
            entry.hi.encode(e);
            e.bytes(&entry.bytes);
        }
    }

    /// Check count, individual sizes, aggregate allocation and duplicate keys before publishing
    /// anything. The enclosing file checks compiler identity/format/checksum before this is read.
    pub fn read(d: &mut Decoder) -> DResult<Self> {
        let n = d.count()?;
        if n > ENTRIES {
            return Err(Error::Malformed("too many derive memo entries"));
        }
        let mut table = Table::default();
        for _ in 0..n {
            let raw = d.bytes()?;
            if !(MIN_TEXT..=ENTRY_BYTES).contains(&raw.len()) {
                return Err(Error::Malformed("invalid derive memo source length"));
            }
            let key = std::str::from_utf8(raw).map_err(|_| Error::Malformed("invalid derive memo source"))?;
            let lo = u32::decode(d)?;
            let hi = u32::decode(d)?;
            if lo > hi {
                return Err(Error::Malformed("inverted derive source span"));
            }
            let bytes = d.bytes()?;
            if bytes.len() > ENTRY_BYTES
                || bytes.len() + key.len() + table.bytes > TOTAL_BYTES
                || table.entries.contains_key(key)
            {
                return Err(Error::Malformed("invalid derive memo entry"));
            }
            table.bytes += key.len() + bytes.len();
            table.entries.insert(Arc::from(key), Entry { lo, hi, bytes: Arc::from(bytes) });
        }
        Ok(Self { table: Mutex::new(table), ..Default::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_undecodable_row_is_replaced_and_zero_budget_releases_its_storage() {
        let text = concat!(
            "fn a_generated_body_with_more_than_ninety_six_bytes_for_the_test(): i32 { ",
            "let n = 2\n    n + n + n + n + n\n}"
        );
        let span = Span::new(FileId(1), 142, 147);
        let mut cache = Cache::default();
        let table = cache.table.get_mut().unwrap();
        table.entries.insert(text.into(), Entry { lo: 0, hi: 5, bytes: Arc::from([0xff_u8; 3]) });
        table.bytes = text.len() + 3;
        let first = cache.generated(text, span, 1);
        assert_eq!(first.items.len(), 1);
        assert_eq!(cache.counts(), (0, 1));
        let moved = Span::new(FileId(5), 522, 527);
        let second = cache.generated(text, moved, 1);
        let (fresh, good) = carrot_syntax::derive::parse_generated(moved.file, text, moved);
        assert!(good);
        assert_eq!(encode_file(moved.file, &second), encode_file(moved.file, &fresh));
        assert_eq!(cache.counts(), (1, 1));
        cache.evict(0);
        assert_eq!(cache.table.get_mut().unwrap().bytes, 0);
    }
}
