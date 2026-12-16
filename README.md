# RefDesk

A local reference desk for your documentation. Search and retrieve technical docs through MCP.

RefDesk crawls documentation websites, stores them on your machine (SQLite + Tantivy), and serves them to AI assistants through a **read-only** MCP server. It ships as one native binary: no Docker, Python, Node or hosted backend.

## Why

AI coding assistants guess when they don't have the docs for the library version you use, and pasting docs into a chat wastes context. RefDesk indexes the docs you choose, once, locally, and gives the assistant small, bounded search results it can follow up on. It never dumps whole sites into the context.

## Features

- **Crawl documentation sites** through sitemaps and in-scope links, with robots.txt support and page, depth, size and timeout limits.
- **Extract the content** (headings, paragraphs, lists, links, code blocks) and **chunk it deterministically**: about 300 words per chunk, with code blocks kept whole where possible.
- **Full-text search** (BM25, title and heading boosts) from the CLI or over MCP.
- **Refresh** re-indexes only pages that changed. **Remove** deletes a source from both stores.
- **Read-only MCP server** with exactly five tools and limits enforced by the server.
- **Safe concurrent use:** index from the CLI while the MCP server keeps answering.
- Windows, Linux and macOS.

## Performance

[![RefDesk vs docs-mcp-server: 101× faster cold start, 43× less idle memory, 13× faster search (p50), 27× smaller install](docs/benchmark.svg)](docs/benchmarks.md)

On one laptop (i5-1035G1, Windows 11), serving the 113-page Rust book over MCP: RefDesk starts in about 50 ms, idles at 8 MiB of memory and answers `search_docs` in 2 ms (p50). That's against about 4.9 s, 349 MiB and 25 ms for docs-mcp-server with full-text search. See [docs/benchmarks.md](docs/benchmarks.md) for the method, every number and the caveats.

## Safe to hand to an agent

Every guarantee below is enforced in code and checked by a test.

| Guarantee | How | Proof |
|---|---|---|
| The MCP server can't write, crawl or delete | `refdesk-mcp` doesn't depend on the indexer or the crawler; SQLite opens read-only | CI job `read-only-mcp` ([ci.yml](.github/workflows/ci.yml)), `read_only_reads_but_cannot_write` ([storage](crates/refdesk-storage/src/lib.rs)) |
| Exactly five tools, no refresh or mutation tool | Fixed tool router | `exposes_exactly_the_five_read_only_tools` ([MCP tests](crates/refdesk-mcp/src/tests.rs)) |
| Bounded responses, whatever the client asks for | Server-side limits: 5 results by default, at most 20, at most 2 per document, snippets up to 1,200 chars, document pages up to 8,000 chars | `search_limits_are_enforced_server_side` ([MCP tests](crates/refdesk-mcp/src/tests.rs)) |
| Unicode-safe paging | Offsets count characters, not bytes | `document_pages_rejoin_exactly_over_multibyte_text` ([MCP tests](crates/refdesk-mcp/src/tests.rs)) |
| One writer at a time | Exclusive OS file lock for `index`, `refresh` and `remove`; released even if the process dies | `second_lock_fails_and_drop_releases`, `lock_released_when_holder_process_dies` ([indexer](crates/refdesk-indexer/src/lib.rs)) |
| No silently inconsistent data after a crash | Every change is journaled; interrupted operations are recovered or flagged for repair | `recovery_after_a_crash_at_each_step` ([indexer](crates/refdesk-indexer/src/mutation.rs)), `a_dead_writers_journal_entry_requires_recovery` ([search](crates/refdesk-search/src/tests.rs)) |
| The crawler can't be pointed at your network | Loopback, private, link-local and cloud-metadata addresses are blocked, and the resolved IP is checked on every redirect | `blocked_literal_urls`, `redirects_are_validated_on_every_hop`, `loopback_hostname_is_blocked_by_the_resolver` ([crawler](crates/refdesk-crawler/src)) |

## Architecture

```text
refdesk CLI ──writes──▶ SQLite (canonical content, metadata, op journal)
   │                    Tantivy (search index)
   │ index / refresh / remove: exclusive writer lock
   ▼
refdesk serve (MCP, stdio) ──reads only──▶ SQLite + Tantivy
```

The workspace has one crate per stage: `discovery` → `crawler` → `extractor` → `chunker` → `storage` + `indexer` → `search` → `mcp` / `cli`. SQLite and Tantivy can't commit atomically together, so every change goes through a journal: Tantivy commits first, then SQLite, then the index generation goes up. The MCP server reloads its reader when the generation changes.

## Installation

**Prebuilt binary:** download the archive for your platform from the [latest release](https://github.com/Bijay-Shre-stha/refdesk/releases/latest): Windows (x86_64), Linux (x86_64), macOS (Apple silicon and Intel). Unpack it, put `refdesk` (or `refdesk.exe`) on your `PATH`, and check it against `SHA256SUMS.txt`.

**From source**, with a stable Rust toolchain:

```bash
cargo install --git https://github.com/Bijay-Shre-stha/refdesk refdesk-cli
```

This installs `refdesk` into `~/.cargo/bin`. Either way, check it with `refdesk version`.

## Quick start

```bash
refdesk add https://doc.rust-lang.org/book/      # prints the source id, e.g. src_3f9a1c2b7d4e8f01
refdesk index src_3f9a1c2b7d4e8f01               # crawl, extract, chunk, index
refdesk search "ownership and borrowing"
```

Then connect your assistant (see [MCP integration](#mcp-integration)).

## CLI usage

| Command | What it does |
|---|---|
| `refdesk add <url> [--name <name>]` | Register a source; prints its id |
| `refdesk sources` | List sources with id, status and last index time |
| `refdesk index <source-id>` | First crawl and index |
| `refdesk refresh <source-id>` | Re-crawl; re-index only changed pages |
| `refdesk remove <source-id>` | Delete a source and everything indexed from it |
| `refdesk status <source-id>` | Counts and last crawl results |
| `refdesk search <query> [--source <id>] [--limit <n>]` | Search |
| `refdesk get chunk <chunk-id>` | One complete chunk |
| `refdesk get document <document-id> [--offset <n>] [--max-chars <n>]` | One page of a document |
| `refdesk serve` | Start the read-only MCP server (stdio) |
| `refdesk doctor [--repair]` | Check storage; `--repair` rebuilds the index from SQLite |

Global flags: `--data-dir <path>` (default `~/.refdesk`), and `--json` for `search` and `get` output.

A refresh that can't reach some pages keeps them; it doesn't delete documents just because they weren't rediscovered.

## MCP integration

```bash
claude mcp add refdesk -- refdesk serve
```

Any MCP client that launches stdio servers works: the command is `refdesk`, and the arguments are `["serve"]`. The tools are `search_docs`, `get_chunk`, `get_document`, `list_sources` and `get_source_status`. See [docs/mcp-tools.md](docs/mcp-tools.md) for arguments, limits and errors.

The server never indexes. Index with the CLI; the running server picks up new content without a restart.

## Configuration

Optional: `~/.refdesk/config.toml` (or `<data-dir>/config.toml`). See [examples/config.toml](examples/config.toml) for every key and its default. Invalid values stop startup with a message naming the key.

## Supported sources

- Public HTML documentation websites, discovered through sitemaps and links within the source's host and path.

Not supported in v0.1: pages that need JavaScript to render, sites behind a login, local Markdown folders, Git repositories, PDFs.

## Security

- **Network:** the crawler blocks private, loopback, link-local and cloud-metadata targets, checks the resolved IP on every redirect, follows robots.txt, stays on the source's host, and enforces size, page, depth, timeout and redirect limits.
- **Local data:** everything stays in your data directory. RefDesk doesn't log document content or sensitive headers.
- **MCP:** read-only, with bounded responses (see [Safe to hand to an agent](#safe-to-hand-to-an-agent)).

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Development

```bash
cargo build
cargo test                               # all tests; local HTTP servers only, never the network
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The full specification is [docs/refdesk.md](docs/refdesk.md). The build phases are in [docs/phases/](docs/phases/README.md).

## Roadmap

After v0.1.0:
- **Shareable offline packs:** `refdesk pack export` and `refdesk pack import` to move a verified index between machines.
- **Rust docs desk:** register docs.rs pages for the exact crate versions in a `Cargo.lock`.

Later, from spec §24: local Markdown and Git ingestion, hybrid search with local embeddings, a TUI.

## Contributing

Contributions are welcome, especially in documentation extraction, search relevance, cross-platform support, crawler reliability, MCP compatibility, benchmarks and tests. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
