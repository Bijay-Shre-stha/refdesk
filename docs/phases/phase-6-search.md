# Phase 6: Search & retrieval

**Goal:** a shared read-only search and retrieval service, exposed through `refdesk search` and `refdesk get`. Phase 7 wraps the same service.

**Read:** spec §10, §11.3–11.5 (limits and shapes), §12.6–12.7.
**Skills:** `ponytail:ponytail`, `refdesk-mcp-tools` (limits, Unicode slicing, over-fetch), `ecc:rust-testing`.

## Tasks

- [x] `crates/refdesk-search`: BM25 query over title, heading and content with field boosts, plus an optional `source_id` filter.
- [x] Over-fetch, then cap at 2 results per document. Clamp `limit` to [1, 20] with a default of 5.
- [x] Snippets of ≤ 1,200 chars, centered on the match where practical, cut on char boundaries.
- [x] `get_chunk(id)` returns the full content. `get_document(id, offset, max_chars)` pages in chars with `truncated`/`next_offset`.
- [x] A reader with a manual reload policy and a generation check before each search.
- [x] CLI: `search "<q>" [--source] [--limit]`, `get document <id> [--offset] [--max-chars]` and `get chunk <id>`, with human-readable output and a `--json` flag.

## Done when

- [x] Relevance sanity test: a handful of fixture queries return the expected top document.
- [x] Limit tests: default 5, max 20, ≤ 2 per document, snippet ≤ 1,200 chars.
- [x] Paging test over multi-byte text: the pages join back to the original, and offsets are correct.
- [x] Search sees new content after another process commits (generation bump).
- [x] Search on a modest fixture index takes well under 100 ms (a quick timing check, not a benchmark claim).
- [x] Commit-and-push checkpoint.
