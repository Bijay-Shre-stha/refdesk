# Phase 2: Storage & index ownership

**Goal:** a SQLite metadata store with migrations, a Tantivy schema, the OS writer lock, generation metadata and the operation journal, plus the `add`, `sources` and `status` commands working end to end.

**Read:** spec §6, §7, §9, §10.1.
**Skills:** `ponytail:ponytail`, `refdesk-index-mutation`, `ecc:rust-patterns`, `ecc:rust-testing`.

## Tasks

- [ ] Shared models from §7 (`DocumentationSource`, `Document`, `DocumentChunk`, `SourceStatus`, `SearchResult`) in `refdesk-core` (moved here from Phase 1).
- [ ] `crates/refdesk-storage` (rusqlite): open with `journal_mode=WAL`, `busy_timeout` from config, and `foreign_keys=ON`. Migrations for all §9 tables plus indexes on `documents(source_id)`, `chunks(document_id)`, `chunks(source_id)` and `index_operations(status)`, with the version tracked in `PRAGMA user_version`.
- [ ] Repository functions for sources, documents, chunks, crawl_runs, crawl_errors, index_metadata and index_operations. Use prepared statements, short transactions and UTC RFC 3339 timestamps.
- [ ] Read-only open mode (`SQLITE_OPEN_READ_ONLY`) for `serve`, `search` and `get`.
- [ ] `crates/refdesk-indexer`: the Tantivy schema from §10.1, open-or-create the index in `index/`, and a writer handle.
- [ ] Writer lock: `std::fs::File::try_lock` on `locks/writer.lock` in an RAII guard, returning `WriterLockUnavailable` with the §6.2 message.
- [ ] `index_metadata`: `generation` (starting at 0), `schema_version` and `last_commit_at`.
- [ ] Journal helpers: create a pending op, advance its status, and find incomplete ops.
- [ ] CLI: `add <url> [--name]` (validates http/https only; full SSRF checks come in Phase 3), `sources` and `status <id>`.

## Done when

- [ ] Migrations apply to a fresh DB and are idempotent on re-run.
- [ ] Lock tests: the second lock fails with the right error, the lock is released on drop, and it is released when the holding **child process** is killed.
- [ ] A Tantivy index opens read-only while a writer holds the lock.
- [ ] `refdesk add https://example.com/docs` → `sources` lists it → `status` shows `pending`.
- [ ] Clippy is clean and all tests pass.
- [ ] Commit-and-push checkpoint.
