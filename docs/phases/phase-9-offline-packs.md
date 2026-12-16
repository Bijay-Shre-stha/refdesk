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

- [ ] `pack export <source> [-o path]`:
  - read-only, so no writer lock
  - reads one consistent SQLite snapshot (a single read transaction)
  - writes to a temp file, then renames it into place
- [ ] `pack import <path> [--as <name>] [--replace]`:
  - takes the writer lock
  - opens an `index_operations` row
  - verifies the manifest, the checksum and the counts **before** writing anything
  - writes rows in short transactions
  - indexes the chunks into Tantivy
  - commits in the order Tantivy → SQLite → generation
- [ ] Name conflict: refuse by default. `--as` renames the source; `--replace` replaces it through the normal remove-then-index journal path.
- [ ] Validation, with typed `RefDeskError` errors:
  - unknown `format_version` or a newer `schema_version` → clear error
  - checksum or count mismatch → reject
  - oversized pack or line → reject (configurable limit)
  - malformed JSON → reject
  - every chunk must reference a document in the pack, and every document must be under the source's host scope
- [ ] An imported source keeps its original `fetched_at`/`indexed_at`, and `get_source_status` shows it as imported (field or note), so agents can see how old the data is.
- [ ] `refresh` on an imported source behaves like any other: it re-crawls under the normal crawler safety rules.

## Done when

- [ ] Round trip: index a local-server site, export it, import it into a fresh data dir. Search results and `get_document` output are identical.
- [ ] Tampered packs are rejected and the index is left untouched: a flipped byte, a truncated file, a count mismatch, a newer schema, a chunk pointing at a missing document, and an out-of-scope URL.
- [ ] Crash during import (kill after the Tantivy commit) → the next start detects the incomplete op and recovers or asks for repair (§6.5).
- [ ] Import while `serve` is running → the server picks up the new generation; there is no torn read.
- [ ] `ponytail:ponytail-review` and `/ecc:rust-review` are clean. Commit-and-push checkpoint.
