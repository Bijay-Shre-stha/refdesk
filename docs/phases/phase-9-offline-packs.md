# Phase 9: Offline packs (post-V1)

**Goal:** `refdesk pack export <source> -o file.rdpack` writes a portable, verifiable bundle of one source. `refdesk pack import file.rdpack` loads it on another machine without any network access.

**Read:** spec §6 (writer lock, journal, generation, recovery), §7, §9, §16.4, §17. Also the Phase 5 code for `index` and `doctor --repair`.
**Skills:** `ponytail:ponytail`, `refdesk-index-mutation`, `ecc:security-review`, `ecc:rust-testing`.

## Design decisions

- **Pack SQLite rows, not Tantivy segments.** Segments hold every source's documents and are tied to the Tantivy version. Import writes the rows, then indexes the stored chunks through the existing journaled index path. Chunking is deterministic, so the result matches what a crawl would produce.
- **Format: JSON Lines, one file.**
  - Line 1 is the manifest.
  - Then one `source` line, followed by `document` and `chunk` lines.
  - Uses only `serde_json` and `sha2`, which are already dependencies.
  - `ponytail:` uncompressed; add compression (zstd or gzip) only when pack size becomes a real complaint.
- **Manifest:** `format_version`, `refdesk_version`, `schema_version`, source name, root URL and config, `created_at` (UTC, RFC 3339), document and chunk counts, and the sha256 of the body (every line after the manifest).
- **A pack is untrusted input.** It may come from anyone.

## Tasks

- [x] `pack export <source> [-o path]`:
  - read-only, so no writer lock
  - reads one consistent SQLite snapshot (a single read transaction)
  - writes to a temp file, then renames it into place
- [x] `pack import <path> [--as <name>] [--replace]`:
  - takes the writer lock
  - opens an `index_operations` row
  - verifies the manifest, the checksum and the counts **before** writing anything
  - writes rows in short transactions
  - indexes the chunks into Tantivy
  - commits in the order Tantivy → SQLite → generation
- [x] Name conflict: refuse by default. `--as` renames the source; `--replace` replaces it through the normal remove-then-index journal path.
- [x] Validation, with typed `RefDeskError` errors:
  - unknown `format_version` or a newer `schema_version` → clear error
  - checksum or count mismatch → reject
  - oversized pack or line → reject (configurable limit)
  - malformed JSON → reject
  - every chunk must reference a document in the pack, and every document must be under the source's host scope
- [x] An imported source keeps its original `fetched_at`/`indexed_at`, and `get_source_status` shows it as imported (field or note), so agents can see how old the data is.
- [x] `refresh` on an imported source behaves like any other: it re-crawls under the normal crawler safety rules.

### Notes from the build

- Conflicts are by base URL, because `sources.base_url` is unique and the source ID derives from it. `--as` only renames; replacing an existing source needs `--replace`.
- A pack carries no IDs. The importer derives source, document and chunk IDs from the URLs, recomputes each `content_hash`, and rejects any URL that isn't already canonical.
- `--replace` is one journaled op, not `remove` followed by an import as planned: Tantivy drops the old documents and adds the new ones in one commit, then one SQLite transaction swaps the source. Two separate ops would lose the source permanently if the import failed after the remove (found in review).
- Validation beyond the list above: the reader stops one byte past `pack_max_bytes` even when the file reports no size (a FIFO, `/dev/zero`). It also checks names (1–200 characters, no control characters), status (`indexed` or `partially_indexed` only), timestamps (`YYYY-MM-DDTHH:MM:SSZ`) and each chunk's `word_count`. The CLI runs `add`'s URL check on the base URL, which blocks private and loopback addresses. The checksum catches damage, not forgery, and the CLI and README say so.
- Migrations take an IMMEDIATE transaction (only when one is due), so two processes starting together on an old database can't both run one.
- Rows land in one SQLite transaction after the Tantivy commit, the same as `index`. The transaction spans no network I/O, so it stays short.
- `imported_at` needed migration v2 (`ALTER TABLE sources ADD COLUMN imported_at`). Read-only opens refuse an unmigrated database, so the CHANGELOG tells upgraders to run `refdesk doctor` once.
- The pack's source line has no per-source config, because sources don't have any (all crawl settings are global).

## Done when

- [x] Round trip: index a local-server site, export it, import it into a fresh data dir. Search results and `get_document` output are identical.
- [x] Tampered packs are rejected and the index is left untouched: a flipped byte, a truncated file, a count mismatch, a newer schema, a chunk pointing at a missing document, and an out-of-scope URL.
- [x] Crash during import (kill after the Tantivy commit) → the next start detects the incomplete op and recovers or asks for repair (§6.5).
- [x] Import while `serve` is running → the server picks up the new generation; there is no torn read.
- [x] `ponytail:ponytail-review` and `/ecc:rust-review` are clean. Commit-and-push checkpoint.
