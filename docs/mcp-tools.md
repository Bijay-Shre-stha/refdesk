# RefDesk MCP tools

`refdesk serve` runs a **read-only** MCP server over stdio. It exposes exactly five tools. It never crawls, writes, refreshes or removes anything: indexing happens only through the `refdesk` CLI (spec §6.1, §11).

## Connect a client

Index at least one source first:

```bash
refdesk add https://doc.rust-lang.org/book/
refdesk index <source-id>
```

### Claude Code

```bash
claude mcp add refdesk -- refdesk serve
```

Or, as a project `.mcp.json`:

```json
{
  "mcpServers": {
    "refdesk": {
      "command": "refdesk",
      "args": ["serve"]
    }
  }
}
```

Add `"--data-dir", "/path/to/data"` to `args` to use a data directory other than `~/.refdesk`.

### Other clients

Any MCP client that launches stdio servers works the same way: the command is `refdesk`, and the arguments are `["serve"]`.

## Tools

| Tool | Arguments | Returns |
|---|---|---|
| `search_docs` | `query` (required), `source_id`, `limit` | Ranked results with snippets |
| `get_chunk` | `chunk_id` | One complete chunk |
| `get_document` | `document_id`, `offset`, `max_chars` | One page of a document |
| `list_sources` | none | All sources with their status, and `imported_at` for sources loaded from an offline pack |
| `get_source_status` | `source_id` | Counts, the last crawl's results, and `imported_at` |

Output shapes follow spec §11.3–11.7. Each result is returned as structured JSON and as the same JSON in text form.

### Limits (enforced by the server, whatever the client sends)

- `search_docs`:
  - `limit` defaults to 5 and is clamped to 20.
  - At most 2 results per document.
  - Snippets are at most 1,200 characters, never the full chunk.
  - `score` is a BM25 rank value, not a confidence.
- `get_document`:
  - `max_chars` defaults to 8,000 and is clamped to `mcp.document_max_chars`.
  - `offset` and `max_chars` count Unicode characters (scalar values), not bytes.
  - When `truncated` is true, call again with `offset = next_offset`.
  - An offset past the end returns empty content with `truncated: false`.
- `get_chunk` returns the full stored chunk, with no truncation.

### Errors

Problems come back as **tool errors** with a readable message, so the assistant can see them and adjust:

- Invalid input: an empty query, `limit` or `max_chars` of 0, a negative number, a wrong type (`"limit": "3"`) or a missing required field.
- Not found: an unknown chunk, document or source ID.
- `Unable to open the search index (nothing indexed yet; run refdesk index <source-id> first)`: nothing has been indexed. `list_sources` and `get_source_status` still work.
- `An incomplete indexing operation was detected`: a writer died mid-operation. Run `refdesk doctor` (and `refdesk doctor --repair` if needed).

## Behaviour notes

- **New content without a restart.** Before every search, the server checks the index `generation` in SQLite and reloads its Tantivy reader when the CLI has committed something newer (spec §6.4). The check is one small SQLite read. It runs on every search, so the `mcp.reader_reload_interval_secs` timer isn't needed and is unused.
- **The server can start before indexing.** The search index is opened on first use, so the server can start right after `refdesk add`.
- **stdout carries only MCP messages.** Logs go to stderr; set `RUST_LOG=debug` for more detail. Document content is never logged.
