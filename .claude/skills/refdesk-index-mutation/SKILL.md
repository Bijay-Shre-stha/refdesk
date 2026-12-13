---
name: refdesk-index-mutation
description: The required protocol for any RefDesk code that writes to the Tantivy index or changes indexed content in SQLite. It covers the exclusive writer lock, the index_operations journal, generation bumps, and crash recovery. Use it whenever you implement or change `index`, `refresh`, `remove`, `doctor`/repair, the writer lock, the Tantivy writer, the generation marker, or the recovery logic, even when the request only says "add refresh" or "delete a source".
---

# RefDesk index mutations

Spec: `docs/refdesk.md` §6, §9.6–9.7, §12.3–12.5, §20.3.

## Why this is delicate

- Tantivy allows **one writer per index**, and several `refdesk` processes can run at once.
- SQLite (canonical content) and Tantivy (search) **share no transaction**. A crash between the two commits leaves them disagreeing.
- `refdesk serve` reads both while a writer runs. It notices new data only through the `generation` marker.

So every mutation follows the same sequence, and **SQLite is the source of truth**: recovery always rebuilds Tantivy *toward* SQLite, never the reverse.

## The sequence (index, refresh, remove, repair)

1. **Take the writer lock.** Open `~/.refdesk/locks/writer.lock` and call `try_lock()` for an exclusive OS lock. `std::fs::File::try_lock` is stable since Rust 1.89, so use std before reaching for a crate. Hold it in an RAII guard so it is released on drop, panic or process death. If it would block, return `RefDeskError::WriterLockUnavailable` with this exact message:
   ```
   Error: Another process is currently modifying the RefDesk index.

   Wait for the indexing operation to finish, then retry.
   ```
   File existence is never the lock: a crashed process leaves a stale file behind.
2. **Recover first.** If any `index_operations` row is not `completed` or `failed`, run recovery (below) before starting new work.
3. **Journal the op.** Insert `{id, operation_type, source_id, status: 'pending', started_at}` in its own short transaction.
4. **Do the slow work with no DB transaction open.** Discovery, crawl, extract and chunk all happen outside any transaction, because holding a write transaction across network I/O blocks the MCP server's reads (busy timeout) for minutes. Build the full set of new documents and chunks in memory or in a staging structure.
5. **Tantivy.** Delete the affected terms (`document_id` for changed docs, `source_id` for remove or full reindex), add the new chunk docs, and call `commit()`. Then set the op to `index_committed`.
6. **SQLite, in one transaction:** upsert documents and chunks, delete stale rows, update the source status and `crawl_runs`, **increment `generation`** in `index_metadata`, and set the op to `metadata_committed`. Bumping the generation in the same transaction means readers never see a generation that is ahead of the metadata.
7. Mark the op `completed`, then drop the lock guard.

## Stable IDs (recovery depends on them)

Derive IDs deterministically so that a re-run produces the same keys:
- `document_id = hash(source_id + canonical_url)`
- `chunk_id = hash(document_id + chunk_index)`

Hash the canonical URL **after** normalization (see `refdesk-crawler-safety`). When a document changes, replace **all** of its chunks; never patch individual chunk indexes.

## Recovery

Recovery runs for any op found in `pending`, `index_committed` or `metadata_committed`. Whatever the state, the same steps work, because SQLite is canonical:

1. Under the writer lock, delete every Tantivy entry for the op's scope (`source_id`, or the whole index if `source_id` is null).
2. Re-add the scope's chunks from SQLite and commit.
3. Increment `generation`, set the op to `failed` if its SQLite commit never happened (`pending`/`index_committed`) or `completed` if it did, and record `error_message = "recovered after interruption"`.

Consequences to report honestly: an interrupted `refresh` keeps the *old* content, and an interrupted `remove` leaves the source in place. Tell the user to re-run the command, and don't retry it automatically. If the rebuild itself fails, return `RecoveryRequired` and point to `refdesk doctor`; never serve a half-reconciled index.

## Refresh-specific rules (§12.4)

- Compare `content_hash` (of the normalized Markdown) and skip unchanged docs entirely, with no Tantivy delete or add.
- Delete a previously indexed doc **only** if the crawl completed cleanly and the page returned 404/410 or fell out of scope. If the crawl was partial (network errors, hitting `max_pages`), keep undiscovered docs and set the source to `PartiallyIndexed`.

## `add` is not a mutation

`add` only inserts into `sources`. It takes no lock and writes nothing to Tantivy.

## Tests to leave behind (§20.3)

Use `tempfile` data dirs, never `~/.refdesk`.
- Second writer → `WriterLockUnavailable`. Lock released after success. Lock released after the holder **process** dies: spawn a child process (re-exec the test binary or use a tiny bin) and kill it, because a thread can't simulate this.
- Crash injection: structure the sequence as separate step functions. In tests, run steps 1–5 only and drop everything, then run recovery and assert that SQLite and Tantivy agree (same chunk_id set per source) and that `generation` increased.
- Partial refresh does not delete undiscovered docs.
- `remove` → source content is no longer searchable.

## Check API details against Cargo.lock

The Tantivy writer, delete-term and commit APIs change between versions. Check the version pinned in `Cargo.lock` (docs.rs for that exact version) rather than relying on memory.
