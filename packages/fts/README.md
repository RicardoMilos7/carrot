# fts

Portable, self-contained embedded full-text search index for Carrot applications (issue #1836).

## Capabilities

- **Document lifecycle**: `add_document` (upsert), `update_document`, and `delete_document` (fully prunes postings and updates corpus statistics).
- **Unicode tokenization**: lowercase folding and Unicode letter/digit token boundaries (handling ASCII, accented Latin such as `café`, `naïve`, `über`, Greek, Cyrillic, CJK, and combining diacritical marks) with 0-based token positions for phrase matching.
- **Deterministic BM25 ranking**: Okapi BM25 (`k1 = 1.2`, `b = 0.75`) with deterministic lexicographical `doc_id` tie-breaking.
- **Query engine**: single-term, multi-term (`QueryMode.And` / `QueryMode.Or` or explicit `OR`), and exact quoted phrase queries (`"quick brown fox"`) backed by positional postings, returning `SearchHit { doc_id, score, matched_positions }`.
- **Atomic versioned persistence**: `save(path)` writes a deterministic binary format (`CFTS` v1) through `tempfile.TempFile` + `sync_all` + `persist`, and `Index.open(path)` reloads cleanly under configurable `IndexLimits`.

## Example

```carrot
use fts

let mut idx = fts.Index.new()
idx.add_document("doc1", "The quick brown fox jumps over a café").unwrap()
idx.add_document("doc2", "The quick fox in a naïve brown coat").unwrap()

let hits = idx.search("\"quick brown fox\"").unwrap()
assert_eq(hits.len(), 1)
assert_eq(hits[0].doc_id.as_str(), "doc1")
```
