# Phase 5: Indexing & recovery

**Goal:** `refdesk index`, `refresh` and `remove` work end to end and survive a crash at any step.

**Read:** spec §6.4–6.5, §12.3–12.5, §20.3.
**Skills:** `ponytail:ponytail`, `refdesk-index-mutation` (follow it exactly), `ecc:rust-testing`.

## Tasks

- [ ] Wrap `crawler::crawl` in `start_crawl_run` / `finish_crawl_run`. If `crawl()` returns `Err`, still finish the run (status `failed`) so it never stays `running`. Run the crawl on a multi-thread runtime, because `sink` does SQLite writes.
- [ ] Stable IDs via `refdesk_core::stable_id`: `document_id = stable_id("doc", [source_id, canonical_url])`, `chunk_id = stable_id("chk", [document_id, chunk_index])`.
- [ ] `Document`/`DocumentChunk` models, storage write functions for documents and chunks, and the generation bump plus `last_commit_at` inside the metadata transaction (deferred from Phase 2).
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
