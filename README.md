# RefDesk

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/refdesk/)
[![M8ven Score](https://m8ven.ai/badge/mcp/bijay-shre-stha/refdesk)](https://m8ven.ai/mcp/bijay-shre-stha/refdesk?s=readme)

**Your AI assistant guesses at crate APIs. RefDesk gives it the docs for the exact versions in your `Cargo.lock`.**

RefDesk indexes documentation on your machine and serves it to Claude Code, Codex, Cursor, VS Code and other MCP clients through a **read-only** server. It works for Rust crates and for most public documentation sites. One native binary: no Docker, Python, Node or cloud account.

**[Website](https://bijay-shre-stha.github.io/refdesk/)** · **[Full docs](https://bijay-shre-stha.github.io/refdesk/docs.html)**

## Quick start

In a Rust project:

```bash
cargo install refdesk   # needs Rust; for prebuilt binaries, see Installation below
refdesk setup --yes     # connect Claude Code, Codex, VS Code and Cursor (without --yes: only list the changes)
refdesk sync            # index the docs.rs pages for the direct dependencies in Cargo.lock
```

Restart your AI client and ask it about one of your dependencies. A project with many dependencies can take a while to index; `refdesk sync --dry-run` lists them first.

For any other documentation site:

```bash
refdesk add https://doc.rust-lang.org/book/      # prints the source id, e.g. src_3f9a1c2b7d4e8f01
refdesk index src_3f9a1c2b7d4e8f01               # crawl, extract, chunk, index
refdesk search "ownership and borrowing"
```

To connect a client by hand, see [MCP integration](#mcp-integration).

## Why

AI coding assistants guess when they don't have the docs for the library version you use, and pasting docs into a chat wastes context. RefDesk indexes the docs you choose, once, locally, and gives the assistant small, bounded search results it can follow up on. It never dumps whole sites into the context.

## Features

- **Match your project:** `refdesk sync` indexes the docs for the dependencies in `Cargo.lock`, `package-lock.json` and `uv.lock`.
- **Skip the crawl:** `refdesk pack get react` downloads ready-made docs. There are 28 packs so far; `refdesk pack search` finds them.
- **Connect your AI clients** with `refdesk setup`: Claude Code, Codex, VS Code and Cursor.
- **Share an index offline** as a single pack file (`refdesk pack export` and `pack import`).
- **Crawl documentation sites** through sitemaps and in-scope links, with robots.txt support and page, depth, size and timeout limits.
- **Extract the content** (headings, paragraphs, lists, links, code blocks) and **chunk it deterministically**: about 300 words per chunk, with code blocks kept whole where possible.
- **Full-text search** (BM25, title and heading boosts) from the CLI or over MCP.
- **Refresh** re-indexes only pages that changed. **Remove** deletes a source from both stores.
- **Read-only MCP server** with exactly five tools and limits enforced by the server.
- **Safe concurrent use:** index from the CLI while the MCP server keeps answering.
- Windows, Linux and macOS.

## Performance

[![RefDesk performance: 49 ms cold start, 2.0 ms search p50, 8 MiB idle memory, 18.9 MB binary](docs/refdesk-metrics.svg)](docs/benchmarks.md)

<details>
<summary>Same numbers as a table</summary>

| Metric | RefDesk |
|---|---|
| Cold start to `tools/list` (median of 10) | 49 ms |
| Idle memory (RSS) | 8 MiB |
| Peak memory during queries | 15 MiB |
| `search_docs` latency p50 / p95 (200 calls) | 2.0 ms / 12.8 ms |
| Index size on disk | 10.2 MB |
| Index time (network-bound) | 33 s |
| Binary size | 18.9 MB, no runtime needed |

</details>

### Comparison

Against [docs-mcp-server](https://github.com/arabold/docs-mcp-server), the closest open-source equivalent, with the same site, queries and machine (full-text search only):

[![RefDesk vs docs-mcp-server: 101× faster cold start, 43× less idle memory, 13× faster search (p50), 25× smaller install](docs/benchmark.svg)](docs/benchmarks.md)

| Metric | RefDesk | docs-mcp-server |
|---|---|---|
| Cold start | 49 ms | 4,915 ms |
| Idle memory | 8 MiB | 349 MiB |
| Search p50 / p95 | 2.0 / 12.8 ms | 24.5 / 42.0 ms |
| Install size | 18.9 MB binary | 478 MB `node_modules`, plus Node |

See [docs/benchmarks.md](docs/benchmarks.md) for the method, every number and the caveats.

### No repeated pages

Documentation sites often serve one page at several URLs, and the copies crowd other results out of a search. RefDesk indexes identical pages once:

[![Pages kept and copies left out: Zod 24 of 389 pages kept, Vue 110 of 203, Prettier 39 of 49, ESLint 410 of 416, pytest 283 of 284](docs/repeated-pages.svg)](docs/benchmarks.md#repeated-pages)

## Safe to hand to an agent

Every guarantee below is enforced in code and checked by a test.

| Guarantee | How | Proof |
|---|---|---|
| The MCP server can't write, crawl or delete | `refdesk-mcp` doesn't depend on the indexer or the crawler; SQLite opens read-only | CI job `read-only-mcp` ([ci.yml](.github/workflows/ci.yml)), `read_only_reads_but_cannot_write` ([storage](crates/refdesk-storage/src/lib.rs)) |
| Exactly five tools, no refresh or mutation tool | Fixed tool router | `exposes_exactly_the_five_read_only_tools` ([MCP tests](crates/refdesk-mcp/src/tests.rs)) |
| Bounded responses, whatever the client asks for | Server-side limits: 5 results by default, at most 20, at most 2 per document, snippets up to 1,200 chars, document pages up to 8,000 chars | `search_limits_are_enforced_server_side` ([MCP tests](crates/refdesk-mcp/src/tests.rs)) |
| Unicode-safe paging | Offsets count characters, not bytes | `document_pages_rejoin_exactly_over_multibyte_text` ([MCP tests](crates/refdesk-mcp/src/tests.rs)) |
| One writer at a time | Exclusive OS file lock for `index`, `refresh`, `sync` and `remove`; released even if the process dies | `second_lock_fails_and_drop_releases`, `lock_released_when_holder_process_dies` ([indexer](crates/refdesk-indexer/src/lib.rs)) |
| No silently inconsistent data after a crash | Every change is journaled; interrupted operations are recovered or flagged for repair | `recovery_after_a_crash_at_each_step` ([indexer](crates/refdesk-indexer/src/mutation.rs)), `a_dead_writers_journal_entry_requires_recovery` ([search](crates/refdesk-search/src/tests.rs)) |
| The crawler can't be pointed at your network | Loopback, private, link-local and cloud-metadata addresses are blocked, and the resolved IP is checked on every redirect | `blocked_literal_urls`, `redirects_are_validated_on_every_hop`, `loopback_hostname_is_blocked_by_the_resolver` ([crawler](crates/refdesk-crawler/src)) |

## Installation

**Prebuilt binary:** download the archive for your platform from the [latest release](https://github.com/Bijay-Shre-stha/refdesk/releases/latest): Windows (x86_64), Linux (x86_64), macOS (Apple silicon and Intel). Unpack it, put `refdesk` (or `refdesk.exe`) on your `PATH`, and check it against `SHA256SUMS.txt`.

**With [cargo-binstall](https://github.com/cargo-bins/cargo-binstall)**, which downloads the same prebuilt binary instead of compiling:

```bash
cargo binstall refdesk
```

**From source**, with a stable Rust toolchain:

```bash
cargo install refdesk
```

Both cargo commands install `refdesk` into `~/.cargo/bin`. Whichever you use, check it with `refdesk version`.

### Updating

```bash
refdesk update --check   # print the current and latest version, change nothing
refdesk update           # download the latest release, verify it against SHA256SUMS.txt, replace the binary
```

`refdesk update` waits for no one: if an `index`, `refresh`, `sync`, `remove` or `pack import` is running, it refuses and asks you to retry. If you installed with cargo, run `cargo install refdesk` instead; `refdesk update` leaves cargo's copy alone.

Other commands print a one-line notice on stderr, at most once a day, when a newer release exists. `refdesk serve` never checks. To turn the notice off, set `update_check = false` under `[general]` in `config.toml`.

## CLI usage

| Command | What it does |
|---|---|
| `refdesk add <url> [--name <name>]` | Register a source; prints its id |
| `refdesk add --cargo-lock Cargo.lock [--only a,b] [--direct-only] [--yes]` | List (or with `--yes`, register) one docs.rs source per crates.io package version, named `<crate>@<version>` (see [Project dependencies](#project-dependencies)) |
| `refdesk sync [--lock <path>] [--all \| --only a,b] [--dry-run]` | Index the docs for this project's Rust, npm and Python dependencies that aren't indexed yet (see [Project dependencies](#project-dependencies)) |
| `refdesk setup [--client claude,codex,vscode,cursor] [--yes]` | Connect AI clients to the MCP server (see [MCP integration](#mcp-integration)) |
| `refdesk sources` | List sources with id, status and last index time |
| `refdesk index <source-id>` | First crawl and index |
| `refdesk refresh <source-id>` | Re-crawl; re-index only changed pages |
| `refdesk remove <source-id>` | Delete a source and everything indexed from it |
| `refdesk status <source-id>` | Counts and last crawl results |
| `refdesk search <query> [--source <id>] [--limit <n>]` | Search |
| `refdesk get chunk <chunk-id>` | One complete chunk |
| `refdesk get document <document-id> [--offset <n>] [--max-chars <n>]` | One page of a document |
| `refdesk serve` | Start the read-only MCP server (stdio) |
| `refdesk update [--check]` | Update to the latest release (see [Updating](#updating)) |
| `refdesk doctor [--repair]` | Check storage; `--repair` rebuilds the index from SQLite |
| `refdesk pack search <text>` | Find documentation in the built-in catalog |
| `refdesk pack get <name>[@version] [--replace]` | Download a ready-made pack and import it, with no crawl. Its size and SHA-256 are built into RefDesk, so a changed file is refused |
| `refdesk pack export <source-id> [-o file.rdpack]` | Write one source to a portable, checksummed pack |
| `refdesk pack import <file> [--as <name>] [--replace]` | Load a pack on another machine, with no network access. The checksum catches damage, not forgery: import only packs you trust |

Global flags: `--data-dir <path>` (default `~/.refdesk`), and `--json` for `search`, `get`, `sources` and `status` output.

A refresh that can't reach some pages keeps them; it doesn't delete documents just because they weren't rediscovered.

### Project dependencies

Index the docs for what your project depends on, from the `Cargo.lock`, `package-lock.json` and `uv.lock` in this directory or its nearest parent that has one:

```bash
refdesk sync                      # direct dependencies
refdesk sync --only serde,react   # just these packages
refdesk sync --all                # indirect dependencies too
```

- **Rust:** the docs.rs pages for the exact crate version.
- **npm and Python:** packages in RefDesk's built-in catalog. `sync` lists the ones it doesn't know, for you to add with `refdesk add <url>`. Most of these sites document only the latest version, so `sync` says so when that may not be what you have installed.
- **Ready-made packs:** used instead of a crawl when the catalog has one. If a pack can't be downloaded or fails its checks, `sync` crawls the site.

`sync` skips docs that are already indexed, so run it again after a lockfile changes or if it was interrupted. One site failing doesn't stop the others. It holds the writer lock until it finishes; the MCP server keeps answering meanwhile. It exits with 1 if a site failed, and with 2 if only some pages did. A crate that has no docs on docs.rs fails each time; use `--only` to leave it out.

To choose sources one at a time instead:

```bash
refdesk add --cargo-lock Cargo.lock --direct-only          # list what would be registered
refdesk add --cargo-lock Cargo.lock --direct-only --yes    # register them, one source per crate@version
refdesk index <source-id>                                   # for each id it prints
```

Only crates.io packages are listed: path, git and other-registry packages have no docs.rs pages. Each source covers one crate version's directory on docs.rs, so other versions, `src/` pages and `all.html` are never crawled, and docs.rs's robots.txt and your crawler limits still apply. Rustdoc pages are titled by their item path (`tokio::sync::Mutex`), and each declaration is kept as one code block.

With `add`, run the `--yes` command again after `Cargo.lock` changes: it registers the new versions and leaves existing ones alone. Old versions are never removed for you; use `refdesk remove <source-id>`.

## MCP integration

`refdesk setup` finds Claude Code, Codex, VS Code and Cursor, and lists what it would change; `refdesk setup --yes` makes the changes. It registers the MCP server for your user, never replaces an existing `refdesk` entry, and adds a short rule telling Claude Code and Codex to search RefDesk first. For VS Code and Cursor it prints that rule for you to paste.

To undo it: `claude mcp remove refdesk -s user` and delete `~/.claude/rules/refdesk.md`; `codex mcp remove refdesk` and delete the `refdesk:start` to `refdesk:end` block in `~/.codex/AGENTS.md`; in VS Code and Cursor, delete the `refdesk` entry from the user `mcp.json`.

To set a client up by hand: any MCP client that launches stdio servers works: the command is `refdesk`, and the arguments are `["serve"]`.

| Client | Setup |
|---|---|
| Claude Code | `claude mcp add refdesk --scope user -- refdesk serve` |
| Claude Desktop | `claude_desktop_config.json`: the `mcpServers` block below |
| Cursor | `~/.cursor/mcp.json` (or `.cursor/mcp.json` in a project): the `mcpServers` block below |
| Windsurf | `~/.codeium/windsurf/mcp_config.json`: the `mcpServers` block below |
| VS Code (Copilot) | `.vscode/mcp.json`: the `servers` block below |
| Codex CLI | `~/.codex/config.toml`: the TOML block below |

Claude Desktop, Cursor and Windsurf:

```json
{
  "mcpServers": {
    "refdesk": { "command": "refdesk", "args": ["serve"] }
  }
}
```

VS Code:

```json
{
  "servers": {
    "refdesk": { "type": "stdio", "command": "refdesk", "args": ["serve"] }
  }
}
```

Codex CLI:

```toml
[mcp_servers.refdesk]
command = "refdesk"
args = ["serve"]
```

If the client can't find `refdesk` on its `PATH`, use the full path, for example `"C:\\Users\\you\\.cargo\\bin\\refdesk.exe"` in JSON. Restart the client after editing its config. The tools are `search_docs`, `get_chunk`, `get_document`, `list_sources` and `get_source_status`. See [docs/mcp-tools.md](docs/mcp-tools.md) for arguments, limits and errors.

The server never indexes. Index with the CLI; the running server picks up new content without a restart.

## Configuration

Optional: `~/.refdesk/config.toml` (or `<data-dir>/config.toml`). See [examples/config.toml](examples/config.toml) for every key and its default. Invalid values stop startup with a message naming the key.

## Supported sources

- Public HTML documentation websites, discovered through sitemaps and links within the source's host and path.

Not supported yet: pages that need JavaScript to render, sites behind a login, local Markdown folders, Git repositories, PDFs.

## Security

- **Network:** the crawler blocks private, loopback, link-local and cloud-metadata targets, checks the resolved IP on every redirect, follows robots.txt, stays on the source's host, and enforces size, page, depth, timeout and redirect limits.
- **Local data:** everything stays in your data directory. RefDesk doesn't log document content or sensitive headers.
- **MCP:** read-only, with bounded responses (see [Safe to hand to an agent](#safe-to-hand-to-an-agent)).

To report a vulnerability, see [SECURITY.md](SECURITY.md).

## Architecture

```text
refdesk CLI ──writes──▶ SQLite (canonical content, metadata, op journal)
   │                    Tantivy (search index)
   │ index / refresh / sync / remove: exclusive writer lock
   ▼
refdesk serve (MCP, stdio) ──reads only──▶ SQLite + Tantivy
```

The workspace has one crate per stage: `discovery` → `crawler` → `extractor` → `chunker` → `storage` + `indexer` → `search` → `mcp` / `cli`. SQLite and Tantivy can't commit atomically together, so every change goes through a journal: Tantivy commits first, then SQLite, then the index generation goes up. The MCP server reloads its reader when the generation changes.

## Development

```bash
cargo build
cargo test                               # all tests; local HTTP servers only, never the network
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The full specification is [docs/refdesk.md](docs/refdesk.md). The build phases are in [docs/phases/](docs/phases/README.md).

## Roadmap

Shipped in v0.2.0: **shareable offline packs** (`refdesk pack export` / `pack import`).
Shipped in v0.3.0: **self-update** (`refdesk update`, checked against `SHA256SUMS.txt`).
Shipped in v0.4.0: **Rust docs desk** (`refdesk add --cargo-lock`, rustdoc pages titled by item path).
Shipped in v0.5.0: **setup and sync** (`refdesk setup`, `refdesk sync`).
Shipped in v0.6.0: **ready-made packs** (`refdesk pack get`), and `sync` for npm and Python.

Next ([phase 12](docs/phases/phase-12-setup-and-sync.md)): `llms.txt` and Markdown pages, local folders and Git repositories, local semantic search.

## Contributing

Contributions are welcome, especially in documentation extraction, search relevance, cross-platform support, crawler reliability, MCP compatibility, benchmarks and tests. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Links

- [Crate on crates.io](https://crates.io/crates/refdesk)
- [RefDesk on Rustyard](https://rustyard.store/apps/refdesk/)
- MCP Registry name: `mcp-name: io.github.Bijay-Shre-stha/refdesk`

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.
