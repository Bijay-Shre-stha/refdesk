---
name: refdesk-mcp-tools
description: How to build and change RefDesk's read-only MCP server and its five tools (search_docs, get_chunk, get_document, list_sources, get_source_status). It covers server-side limits, Unicode-safe pagination, snippets, the per-document cap, generation-based reader reload, stdio logging, and the MCP contract tests. Use it for any work in the MCP layer, `refdesk serve`, rmcp, search result shaping, snippet truncation, document paging, or the CLI `search`/`get` commands that share these services, and whenever someone asks to "add an MCP tool".
---

# RefDesk MCP tools

Spec: `docs/refdesk.md` §10.3–10.4, §11, §16.5, §20.4.

## Read-only by construction, not by convention

The server must not be *able* to mutate anything:
- The MCP crate does **not** depend on `refdesk-indexer`, so there is no `IndexWriter` in scope.
- Open SQLite with `OpenFlags::SQLITE_OPEN_READ_ONLY` (plus `busy_timeout`).
- Open Tantivy through an `IndexReader` only.

**Exactly five tools.** If someone asks for a sixth (refresh, add source, crawl...), push back: it's out of scope for v1 (§2.2, §6.6). A contract test asserts the tool list.

## Limits: enforce on the server, whatever the client sends

| Input | Rule |
|---|---|
| `search_docs.limit` | default 5; clamp to max 20; `0` → validation error |
| results per `document_id` | ≤ 2 |
| snippet | ≤ 1,200 **chars** (Unicode scalar values), never the full chunk |
| `get_document.max_chars` | default 8,000; `0` → error; clamp to the server max (`mcp.document_max_chars`) |
| `get_document.offset` | ≥ 0 (negative or non-integer → clear validation error) |
| empty/whitespace `query`, unknown IDs | clear tool error (`DocumentNotFound`, `ChunkNotFound`, `SourceNotFound`) |

Return expected failures as **tool errors** with a readable message, not protocol errors, so the AI client can see the message and adjust.

## Search shaping

- BM25 over `title`, `heading` and `content` with field boosts. Validate the boosts with a few real queries, not by guessing.
- The per-document cap needs **over-fetching**: ask Tantivy for more hits (for example `limit * 4`), keep at most 2 per `document_id`, and stop at `limit`. Otherwise one big page fills every slot.
- `source_id` filter: a term query on `source_id` combined with `Must`.
- Every result carries `document_id`, `chunk_id`, `source_id`, `title`, `url`, `heading`, `snippet` and `score`. The score is a rank value, so never label it as a confidence.

## Unicode-safe text cutting

All offsets and lengths are in **chars**, never bytes. Slicing `&s[a..b]` with char counts panics on multi-byte text. Convert with `char_indices`:

```rust
fn char_slice(s: &str, start: usize, max: usize) -> (&str, usize /*chars returned*/) {
    let mut it = s.char_indices().map(|(i, _)| i).chain(std::iter::once(s.len()));
    let Some(b0) = it.by_ref().nth(start) else { return ("", 0) };
    let mut n = 0; let mut b1 = b0;
    for b in it.take(max) { b1 = b; n += 1; }
    (&s[b0..b1], n)
}
```

Use the same helper for snippets and for `get_document` (verify it with a test, see below).

`get_document` paging:
- `returned_chars = n`. `truncated = offset + n < total_chars`. `next_offset = Some(offset + n)` only when truncated, otherwise `null`.
- `offset >= total_chars` → empty `content`, `truncated: false`, `next_offset: null`. The spec doesn't define this case, so this choice is recorded here; keep it consistent and tested.

## Seeing new index generations (§6.4)

Build the `IndexReader` with a **manual** reload policy. Before each search (or every `reader_reload_interval_secs`, default 2), read `generation` from `index_metadata`. If it is greater than the loaded value, call `reader.reload()`, check that it worked, then update the loaded generation. If reload fails, keep serving the old reader and log a warning. Check the reload API against the tantivy version in `Cargo.lock`.

## stdio transport: logs go to stderr

MCP over stdio uses **stdout for the protocol**. Configure `tracing_subscriber` with `.with_writer(std::io::stderr)` in `serve`, and never `println!` in the server path, or clients will get corrupted frames. Never log document content.

## rmcp

rmcp's macros and handler traits have changed across releases. Read docs.rs for the exact version in `Cargo.lock` (or use `ecc:mcp-server-patterns` / the docs-lookup agent) before you write handler code. Keep each tool a thin adapter over the shared search and retrieval service, which the CLI `search`/`get` commands also use, so the limits live in one place.

## Contract tests to leave behind (§20.4)

Build a small fixture index in a `tempfile` dir, then assert:
- the tool list is exactly the five names (and contains nothing like refresh, add or remove)
- the default is 5 results; `limit: 50` → ≤ 20; ≤ 2 results per document
- every snippet has `chars().count() <= 1200`; every result has a document_id and a chunk_id
- `get_chunk` returns the full stored content (equal to the SQLite row)
- `get_document` paging over a doc containing emoji/CJK at the page boundary: joining all pages equals the original, offsets line up, and there is no panic
- unknown IDs → not-found tool errors
- after a writer bumps `generation`, a search sees the new content without restarting the server
