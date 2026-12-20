# CLAUDE.md

RefDesk: local-first Rust tool that crawls documentation sites, stores them in SQLite + Tantivy, and serves them through a **read-only** MCP server. The full spec is `docs/refdesk.md` (v3.0.0). Treat it as the source of truth and read the relevant section before you implement a component.

## Status

This is a fresh `cargo new` (single package `refdesk`, edition 2024, no deps). The spec (§19) targets a Cargo workspace under `crates/` (`refdesk-core`, `-discovery`, `-crawler`, `-extractor`, `-chunker`, `-storage`, `-indexer`, `-search`, `-mcp`, `-cli`). Only split out a crate when its phase begins; don't pre-scaffold empty crates.

## How to work: one phase at a time

The roadmap is split into `docs/phases/`. Start with `docs/phases/README.md`, which holds the phase table, the status of each phase and the phase loop.
- **One branch per phase.** Before starting a phase, update main (`git checkout main && git pull`) and create `phase-N-<slug>` from it (for example `phase-1-foundation`, matching the phase file name). Never commit phase work directly to `main`.
- Work only on the first phase that isn't ✅. Read **that phase file and the spec sections it lists**, not the whole spec.
- Write all code with the **Ponytail** skill (`ponytail:ponytail`): reuse what exists, prefer std, write the smallest working diff, and leave one test per piece of non-trivial logic. Ponytail never overrides the invariants below, security, or error handling that prevents data loss.
- Tick task checkboxes in the phase file as they land.

### Phase completion: ask the user to commit and push

When every **Done when** check for a phase passes and both `ponytail:ponytail-review` and `/ecc:rust-review` are clean:
1. Show a short summary: what was built, and the test and clippy results.
2. Propose a Conventional Commit message (for example `feat(storage): phase 2 - sqlite store, writer lock, op journal`).
3. **Ask the user**: "Phase N is complete. Shall I commit and push?" Do not commit or push without a yes, and do not start the next phase before they answer.
4. On a yes: mark the phase ✅ in `docs/phases/README.md`, `git add` the phase's files (never `target/` or secrets), commit on the phase branch, and run `git push -u origin phase-N-<slug>`. Remote: `origin` = https://github.com/Bijay-Shre-stha/refdesk.git.
5. Then ask whether to open a PR into `main` (`gh pr create`) or merge it locally. Do neither without a yes. The next phase branches from the updated `main`.

## Commands

```bash
cargo build
cargo test                      # all tests
cargo test <name>               # single test
cargo clippy --all-targets -- -D warnings
cargo fmt
```

## Stack (§4)

Tokio, reqwest, scraper, tantivy, rusqlite, serde, clap, rmcp, tracing, thiserror (libs) and anyhow (bin), tempfile (tests). Check the current API of tantivy and rmcp before you use them, because both change between versions. The reader-reload mechanism in particular has to be verified (§6.4).

## Non-negotiable invariants

- **The CLI is the only index writer.** `index`, `refresh`, `sync` and `remove` take an exclusive **OS-backed** file lock at `~/.refdesk/locks/writer.lock`. Never use file existence as the lock (§6.2).
- **The MCP server is read-only.** It never crawls, writes, refreshes or removes. It exposes **exactly five** tools: `search_docs`, `get_chunk`, `get_document`, `list_sources`, `get_source_status` (§11).
- **SQLite** runs with `journal_mode=WAL`, `busy_timeout=5000` and `foreign_keys=ON`. Keep transactions short, and never hold a write transaction during network I/O (§6.3).
- **SQLite and Tantivy are not atomic together.** Every mutation goes through the `index_operations` journal (pending → index_committed → metadata_committed → completed/failed). Commit Tantivy, then SQLite, then bump `generation`. On startup, detect incomplete ops and recover or ask for repair; never silently serve inconsistent data (§6.5).
- **MCP limits are enforced server-side whatever the client sends.** Search returns 5 results by default and at most 20, at most 2 per document, and snippets of at most 1,200 chars (never the full chunk). `get_document` pages are 8,000 chars by default, offsets count **Unicode scalar values**, and offsets are converted to UTF-8 byte positions safely (§10.3, §11.5).
- **Chunking is deterministic.** Target 300 words, minimum 50, maximum 500, overlap 50. Split on headings and keep code blocks whole where possible (§8).
- **Crawler security.** Block SSRF: reject loopback, private, link-local and cloud-metadata addresses. Validate the resolved IP on every redirect. Respect robots.txt, stay in source host scope, and enforce size, page, depth, timeout and redirect limits (§14, §16).
- A partial refresh must never delete documents just because they weren't rediscovered (§12.4).
- Never log full document content or sensitive headers.

## Conventions

- Typed errors (`RefDeskError`, §17) in library code; `anyhow` only at the CLI edge. Error messages follow the wording in §6.2 and §17.
- Timestamps are UTC (RFC 3339). Keep the data dir layout in §6.2 and the naming in §26.
- Tests use local HTTP servers and `tempfile`, never the network. The concurrency, recovery and MCP-contract tests in §20.3–20.4 are mandatory.
- Don't build non-goals (§2.2) or future items (§24): no JS rendering, embeddings, GUI, MCP refresh or background crawling.

## Skills to use

Project skills (`.claude/skills/`) hold the detailed procedures behind the invariants above:

| When | Skill |
|---|---|
| index / refresh / sync / remove / recovery / writer lock | `refdesk-index-mutation` |
| MCP server, search shaping, snippets, paging | `refdesk-mcp-tools` |
| Any HTTP fetch, URLs, robots, redirects | `refdesk-crawler-safety` |
| All code-writing; end-of-phase review | `ponytail:ponytail`, `ponytail:ponytail-review` |

ECC plugin skills:

| When | Skill / agent |
|---|---|
| Writing Rust | `ecc:rust-patterns` |
| Tests / TDD | `ecc:rust-testing`, `ecc:tdd-workflow` |
| MCP server (Phase 7) | `ecc:mcp-server-patterns` |
| Crawler / SSRF (Phase 3) | `ecc:security-review` |
| Error types | `ecc:error-handling` |
| Before declaring done | `ecc:verification-loop` |
| Review / build failures | `/ecc:rust-review`, `/ecc:rust-build`, `/ecc:rust-test` |
