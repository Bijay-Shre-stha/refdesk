# Phase 2: Storage & index ownership

**Goal:** a SQLite metadata store with migrations, a Tantivy schema, the OS writer lock, generation metadata and the operation journal, plus the `add`, `sources` and `status` commands working end to end.

**Read:** spec §6, §7, §9, §10.1.
**Skills:** `ponytail:ponytail`, `refdesk-index-mutation`, `ecc:rust-patterns`, `ecc:rust-testing`.

## Tasks

- [x] Shared models in `refdesk-core`: `DocumentationSource` and `SourceStatus`, plus `stable_id()` (SHA-256 based, pinned by a test). `Document`, `DocumentChunk` and `SearchResult` arrive in Phases 5 and 6 with their first users.
- [x] `crates/refdesk-storage` (rusqlite, `bundled` + `fallible_uint`): open with `journal_mode=WAL`, `busy_timeout` from config, and `foreign_keys=ON`. Migrations for all §9 tables plus indexes, with the version tracked in `PRAGMA user_version`; a DB newer than the binary is refused.
- [x] Repository functions for sources, index_metadata and index_operations, plus read-only document/chunk counts and the last crawl for `status`. Write functions for documents, chunks and crawl_runs/errors come in Phases 3 and 5 with their callers. Timestamps are produced by SQLite (`strftime`, UTC RFC 3339).
- [x] Read-only open mode (`SQLITE_OPEN_READ_ONLY`) for `serve`, `search` and `get`. It works after all writers close and the WAL files are gone.
- [x] `crates/refdesk-indexer`: the Tantivy 0.27 schema from §10.1 (all fields stored), open-or-create in `index/`, and a reader with a manual reload policy.
- [x] Writer lock: `std::fs::File::try_lock` on `locks/writer.lock` in an RAII guard, returning `WriterLockUnavailable` with the §6.2 message. `open_writer()` requires `&WriterLock`, so you can't get a writer without the lock.
- [x] `index_metadata`: `generation` (starts at 0) and `schema_version` (1) are seeded by the migration. `last_commit_at` and the generation bump come in Phase 5, inside the commit transaction.
- [x] Journal helpers: `start_operation`, `set_operation_status` and `incomplete_operations`.
- [x] CLI: `add <url> [--name]` (http/https and host only; SSRF checks and normalization come in Phase 3), `sources`, `status <id>`, and a `doctor` that reports the database, index, generation, lock and incomplete operations.

## Done when

- [x] Migrations apply to a fresh DB and are idempotent on re-run.
- [x] Lock tests: the second lock fails with the right error, the lock is released on drop, and it is released when the holding **child process** is killed.
- [x] A Tantivy index opens read-only while a writer holds the lock (and sees new commits only after `reload()`).
- [x] `refdesk add https://example.com/docs` → `sources` lists it → `status` shows `pending`.
- [x] Clippy is clean and all tests pass (23).
- [x] Commit-and-push checkpoint.
