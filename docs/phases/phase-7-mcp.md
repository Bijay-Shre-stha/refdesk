# Phase 7: MCP server

**Goal:** `refdesk serve` runs a read-only stdio MCP server that exposes exactly five tools.

**Read:** spec §11, §16.5, §20.4.
**Skills:** `ponytail:ponytail`, `refdesk-mcp-tools`, `ecc:mcp-server-patterns`. Check rmcp's docs for the version pinned in Cargo.lock first.

## Tasks

- [ ] `crates/refdesk-mcp` (rmcp, stdio transport), depending on `refdesk-search` and `refdesk-storage` (read-only) but **not** on `refdesk-indexer`.
- [ ] Tools `search_docs`, `get_chunk`, `get_document`, `list_sources` and `get_source_status`. Each is a thin adapter over the Phase 6 service, with JSON shapes exactly as in §11.
- [ ] Argument validation, with expected failures returned as tool errors.
- [ ] Logs go only to stderr, and nothing is printed to stdout outside the protocol.
- [ ] A periodic generation check (`reader_reload_interval_secs`).
- [ ] `docs/mcp-tools.md` with a client config example (for example a Claude Code `.mcp.json` entry running `refdesk serve`).

## Done when

- [ ] All the contract tests from the `refdesk-mcp-tools` skill pass (exactly five tools, limits, Unicode paging, not-found errors, generation reload).
- [ ] Manual smoke test: add `refdesk serve` as an MCP server in Claude Code, then search and fetch a chunk.
- [ ] Commit-and-push checkpoint.
