# Phase 7: MCP server

**Goal:** `refdesk serve` runs a read-only stdio MCP server that exposes exactly five tools.

**Read:** spec §11, §16.5, §20.4.
**Skills:** `ponytail:ponytail`, `refdesk-mcp-tools`, `ecc:mcp-server-patterns`. Check rmcp's docs for the version pinned in Cargo.lock first.

## Tasks

- [x] `crates/refdesk-mcp` (rmcp 3.15, stdio transport), depending on `refdesk-search` and `refdesk-storage` (read-only) but **not** on `refdesk-indexer`. The indexer is a dev-dependency only, for writing test fixtures.
- [x] Tools `search_docs`, `get_chunk`, `get_document`, `list_sources` and `get_source_status`. Each is a thin adapter over the Phase 6 service, with JSON shapes exactly as in §11.
- [x] Argument validation, with expected failures returned as tool errors. Integers arrive as i64, so a negative value gets a readable message instead of a decode error. Tools decode their own arguments (while still advertising the typed schema), so a wrong type or a missing field is also a tool error. rmcp would otherwise return a protocol error the model never sees.
- [x] Logs go only to stderr (no colour codes unless stderr is a terminal), and nothing is printed to stdout outside the protocol.
- [x] Generation check: `SearchService` compares the generation before **every** search and reloads the reader when it's newer. That covers what the `reader_reload_interval_secs` timer was for, so no timer was added and the config key is unused (documented in `docs/mcp-tools.md`).
- [x] `docs/mcp-tools.md` with a client config example (for example a Claude Code `.mcp.json` entry running `refdesk serve`).
- [x] The server opens the search index on first use, so it starts before anything is indexed and `list_sources` works then.

## Done when

- [x] All the contract tests from the `refdesk-mcp-tools` skill pass (exactly five tools, limits, Unicode paging, not-found errors, generation reload). See `crates/refdesk-mcp/src/tests.rs`: 7 tests over a real rmcp client and in-memory pipe.
- [x] Manual smoke test: add `refdesk serve` as an MCP server in Claude Code, then search and fetch a chunk.
- [x] Commit-and-push checkpoint.
