# Benchmarks

![RefDesk vs docs-mcp-server benchmark chart](benchmark.svg)

One measured run is recorded below (2026-12-17). Numbers depend on the machine and network; re-run before quoting them elsewhere.

## What we compare

RefDesk against [arabold/docs-mcp-server](https://github.com/arabold/docs-mcp-server), the closest open-source equivalent: both crawl a docs site into a local index and serve it over MCP. Each tool runs with its default settings, with full-text search only (no embeddings configured for docs-mcp-server).

## Fixed inputs

| Input | Value |
|---|---|
| Site | `https://doc.rust-lang.org/book/` (static HTML, 113 pages) |
| Page cap | 500 pages for both tools |
| Queries | The 20 [queries](#queries) below, run 10 times each after one warm-up pass |
| Machine | Record CPU, RAM, disk type and OS |
| Versions | Record `refdesk version`, the docs-mcp-server version and the Node version |

## Metrics

| Metric | How to measure it |
|---|---|
| Cold start | Time from launching the server to the response to `initialize` plus `tools/list`, over stdio. Median of 10 launches. |
| Idle memory | Peak RSS (resident memory) 5 s after start, with the index loaded |
| Peak memory | Peak RSS during the query run |
| Index size | Size on disk of the data directory after indexing |
| Query latency | p50 and p95 of `search_docs` (RefDesk) or the equivalent search tool, measured at the MCP client over stdio |
| Index time | Wall time to index the site from empty |
| Binary or install size | Size of `refdesk` (release build) against the installed size of the npm package and its dependencies |

Measure through the MCP protocol (stdio, JSON-RPC), not through internal APIs, so both tools pay the same transport cost.

## How to run (RefDesk)

```bash
cargo build --release -p refdesk
D=$(mktemp -d)
target/release/refdesk --data-dir "$D" add https://doc.rust-lang.org/book/
time target/release/refdesk --data-dir "$D" index <source-id>     # index time
du -sh "$D"                                                           # index size
```

Cold start, memory and latency come from [scripts/mcpbench.py](../scripts/mcpbench.py) (needs `pip install psutil`). It launches the server 10 times for cold start, then runs the query list over one stdio session, sampling the RSS of the server and its child processes:

```bash
python scripts/mcpbench.py search_docs '{"query": "{q}"}' -- target/release/refdesk --data-dir "$D" serve
```

## How to run (docs-mcp-server)

```bash
npm install @arabold/docs-mcp-server
S=$(mktemp -d)
time npx docs-mcp-server scrape rustbook https://doc.rust-lang.org/book/ --max-pages 500 --store-path "$S" --telemetry false
python scripts/mcpbench.py search_docs '{"library": "rustbook", "query": "{q}"}' -- \
  node node_modules/@arabold/docs-mcp-server/dist/index.js mcp --protocol stdio --store-path "$S" --telemetry false
```

No embedding API key is set, so docs-mcp-server runs with full-text search only.

## Queries

```text
ownership
borrowing rules
lifetimes in structs
error handling with Result
the ? operator
smart pointers Box
Rc and RefCell
traits and generics
trait objects dyn
closures capture environment
iterators and map
pattern matching match
enums and Option
modules and visibility
cargo workspaces
unit tests and integration tests
concurrency threads
message passing channels
unsafe Rust
macros
```

## Results

Machine: Intel Core i5-1035G1 (4 cores, 8 threads), 16 GB RAM, SSD, Windows 11 (build 26300). Date: 2026-12-17.
Versions: RefDesk 0.1.0 (release build), docs-mcp-server 3.6.1 on Node 24.21.0.

| Metric | RefDesk | docs-mcp-server |
|---|---|---|
| Pages indexed | 113 (2,029 chunks) | 113 |
| Cold start to `tools/list` (median of 10) | 49 ms | 4,915 ms |
| Idle RSS | 8 MiB | 349 MiB |
| Peak RSS during queries | 15 MiB | 360 MiB |
| Index size on disk | 10.2 MB | 8.9 MB |
| `search_docs` p50 / p95 (200 calls) | 2.0 ms / 12.8 ms | 24.5 ms / 42.0 ms |
| Index time (network-bound, default crawl settings) | 33 s | 114 s |
| Binary or install size | 18.9 MB binary | 478 MB `node_modules`, plus Node |
| MCP tools exposed | 5, all read-only | 12, including `scrape_docs`, `remove_docs` and `fetch_url` |

Notes:
- RefDesk's first of the 10 cold starts took 2.2 s, most likely an antivirus scan of a new executable; the median leaves it out.
- Index time depends mostly on the network and each tool's request pacing, so treat it as indicative.
- Both tools returned results for all 20 queries (`queries_with_results: 20/20`). A second run with the same setup landed in the same range (RefDesk p50 1.0 ms, docs-mcp-server 24.9 ms); the table keeps the first run.
- Sizes are decimal megabytes (1 MB = 10^6 bytes) of the files themselves, not disk blocks: the RefDesk data directory is 10,238,048 bytes (from the re-run below; the first run's directory measured the same 9.8 MiB), the docs-mcp-server store 8,884,260 bytes and its `node_modules` 478,396,361 bytes.
- Re-run on the same laptop later that day, with a fresh RefDesk index (113 pages, 2,029 chunks, 30 s to index): RefDesk cold start 19–25 ms, idle 8 MiB, peak 15 MiB, p50 0.9–1.2 ms, p95 1.5–2.9 ms; docs-mcp-server cold start 4,052 ms, idle 343 MiB, peak 364 MiB, p50 13.2 ms, p95 19.4 ms. Both servers were faster than in the recorded run, and every RefDesk lead held; the table keeps the first run.
- docs-mcp-server's index is slightly smaller. RefDesk stores both the full document text (SQLite) and a search index (Tantivy).

## Repeated pages

Many sites serve one page at several URLs. RefDesk indexes identical text once, under the shortest URL. These counts come from one crawl of each site on 2026-12-27, made while building the ready-made packs:

| Site | Pages crawled | Pages kept |
|---|---|---|
| ESLint | 416 | 410 |
| Zod | 389 | 24 |
| pytest | 284 | 283 |
| Vue | 203 | 110 |
| Prettier | 49 | 39 |

Zod is the extreme case: its sitemap lists every heading as its own page (`/api?id=...`), so without this its index held 16,809 chunks, of which 408 were distinct. These sites were picked because they had copies. Most of the other sites we packed had none.
