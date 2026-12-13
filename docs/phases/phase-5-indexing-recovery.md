# Phase 5: Indexing & recovery

**Goal:** `refdesk index`, `refresh` and `remove` work end to end and survive a crash at any step.

**Read:** spec §6.4–6.5, §12.3–12.5, §20.3.
**Skills:** `ponytail:ponytail`, `refdesk-index-mutation` (follow it exactly), `ecc:rust-testing`.

## Tasks

- [ ] Stable IDs: `document_id = hash(source_id + canonical_url)`, `chunk_id = hash(document_id + chunk_index)`.
- [ ] `index <source-id>`: lock → recover → journal → crawl/extract/chunk (no transaction open) → Tantivy commit → a single SQLite transaction (data + generation bump + op status) → completed → unlock.
- [ ] `refresh`: skip docs whose hash is unchanged, replace changed docs' chunks wholesale, delete stale docs only after a clean crawl, and mark the source `PartiallyIndexed` after a partial crawl.
- [ ] `remove`: delete the Tantivy terms for the `source_id` and cascade-delete in SQLite, both under the journal.
- [ ] Recovery: rebuild the op's Tantivy scope from SQLite and set the op to failed or completed. If the rebuild fails, return `RecoveryRequired`.
- [ ] `doctor`: report the data dir, schema version, generation, incomplete ops and lock state, and offer a repair (full rebuild from SQLite).
- [ ] Progress output on stderr (`INFO` lines as in §18).

## Done when

- [ ] Integration test: local site → `index` → chunks exist in both stores with matching ID sets.
- [ ] Refresh test: change one page → only that doc is re-indexed, and the generation is bumped.
- [ ] Partial-refresh test: an unreachable page is **not** deleted.
- [ ] Crash-injection tests at each step → recovery leaves both stores consistent.
- [ ] After `remove`, the source's content is gone from both stores.
- [ ] Commit-and-push checkpoint.
