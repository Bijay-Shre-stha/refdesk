# Phase 8: Release

**Goal:** v0.1.0 is cross-platform, verified and documented.

**Read:** spec §20, §21, §23 (acceptance criteria), §25, §26.
**Skills:** `ponytail:ponytail-audit`, `ecc:verification-loop`, `/ecc:rust-review`, `ecc:security-review`.

## Tasks

- [x] Go through §23 line by line and confirm each criterion with a test or a command. List any gaps and fix them. See the [§23 evidence](#23-evidence) below. Gaps found and fixed:
  - end-to-end §20.2 flow (crawl → index → search → refresh → remove → not searchable): `crates/refdesk-search/tests/e2e.rs`
  - SQLite busy/locked handling (§20.3 item 7): `busy_database_waits_then_fails_cleanly`
  - `get_document` default page of 8,000 characters: `document_page_defaults_to_8000_chars`
  - the first real-site benchmark run found that URL normalization dropped trailing slashes, so `refdesk add https://doc.rust-lang.org/book/` crawled 0 pages. Fixed in `refdesk-discovery::normalize`, which now keeps the slash, with tests
  - "MCP never writes" as a structural check: CI job `read-only-mcp` fails if `refdesk-mcp` depends on the indexer or the crawler
- [x] CI (GitHub Actions): fmt, clippy `-D warnings` and tests on ubuntu, windows and macos (`.github/workflows/ci.yml`, plus a release build and the read-only dependency guard).
- [x] README following the §25.2 structure. Don't advertise anything that isn't implemented.
- [x] LICENSE (MIT or Apache-2.0), CONTRIBUTING.md, SECURITY.md, CHANGELOG.md and `examples/config.toml`. Both `LICENSE-MIT` and `LICENSE-APACHE` are included, matching `MIT OR Apache-2.0` in Cargo.toml. The config test now loads `examples/config.toml` itself, so the example can't drift.
- [x] Name checks from §26 (crates.io, GitHub, CLI conflicts). **Report them to the user; don't decide.** Reported 2026-12-17: free on crates.io, npm, PyPI and Homebrew; no live US trademark; the risk is confusion with the refdesk.com reference site. Decision is the user's.
- [ ] Release build and a tag. Publishing is the user's call. `.github/workflows/release.yml` builds Windows, Linux and macOS (arm64 + x86_64) binaries with checksums and publishes a GitHub Release when a `v*` tag matching the Cargo version is pushed. Waiting on the user to tag `v0.1.0`. crates.io: the CLI package is renamed `refdesk` (user decision) so `cargo install refdesk` works; all 10 crates carry the metadata crates.io needs, and `cargo publish --workspace --dry-run` packages them in dependency order. The upload itself needs the user's crates.io token.

### Positioning: safe and fast

- [x] README section **"Safe to hand to an agent"**. List each guarantee and link the test that proves it:
  - read-only MCP with exactly five tools (MCP contract tests)
  - server-side limits (search limits, per-document cap, snippet length, page size)
  - single writer behind an OS lock (§20.3 concurrency tests)
  - journaled recovery (recovery tests)
  - SSRF and redirect blocking (crawler safety tests)

  No claim without a test.
- [x] `docs/benchmarks.md` with a repeatable method. Measure on a fixed, representative docs site (the same URL and page cap for every tool):
  - cold start of `refdesk serve` until the first tool response
  - idle and peak RSS
  - index size on disk
  - p50/p95 `search` latency over a fixed query list
  - wall time to index the site

  Run the same set against `arabold/docs-mcp-server` with its default config. Record versions, machine and date.
- [x] A small, ignored-by-default benchmark helper (`scripts/mcpbench.py`, run by hand) (`cargo bench` or an `examples/` binary) only if measuring by hand proves too noisy. Benchmarks are run by hand because they use the network; tests never do.
- [x] Put numbers in the README only after they've been measured (§21), and link the method.

## §23 evidence

| §23 criterion | Evidence (test, or command) |
|---|---|
| Users can register documentation websites | `sources_add_list_get`, `add_validation_normalizes_and_blocks`, `e2e::crawl_index_search_refresh_remove` |
| Users can index accessible HTML pages | `local_site_is_discovered_within_limits`, `index_fills_both_stores`, e2e |
| Content is extracted and normalized | extractor golden tests `rustdoc_page`, `docusaurus_page`; `fallback_picks_largest_block_and_drops_chrome` |
| Documents are chunked deterministically | `deterministic`, `respects_max_and_overlaps`, `code_is_kept_whole_or_split_on_lines` |
| SQLite stores canonical content and metadata | `index_fills_both_stores`, `chunks_committed_to_tantivy_but_not_sqlite_are_not_served` |
| Tantivy stores searchable chunks | `index_fills_both_stores` (stores agree), `relevance_sanity` |
| CLI search works | e2e (same `SearchService` the CLI uses), plus a manual `refdesk search` in the Phase 7 check |
| Refresh updates changed content | `refresh_reindexes_only_changed_pages`, `partial_refresh_keeps_unreachable_pages_but_drops_gone_ones`, e2e |
| Remove deletes source content | `remove_clears_both_stores`, e2e (no longer searchable or retrievable) |
| CLI is the only index writer | `open_writer` requires a `WriterLock`; CI `read-only-mcp` |
| MCP server is read-only | `read_only_reads_but_cannot_write`, CI `read-only-mcp`, `exposes_exactly_the_five_read_only_tools` |
| `index`, `refresh` and `remove` acquire the exclusive lock | All three go through `Store::open`, which calls `WriterLock::acquire` (`mutation.rs`); `second_lock_fails_and_drop_releases` |
| Concurrent writers fail clearly | `second_lock_fails_and_drop_releases`, `lock_released_when_holder_process_dies` |
| SQLite WAL is enabled | `pragmas_are_set` |
| SQLite busy timeout is configured | `pragmas_are_set`, `busy_database_waits_then_fails_cleanly` |
| Index generations are tracked | `sees_new_content_after_a_generation_bump`, `starts_before_indexing_and_sees_later_generations` |
| Incomplete mutations can be detected and recovered | `journal_tracks_incomplete_operations`, `recovery_after_a_crash_at_each_step`, `a_dead_writers_journal_entry_requires_recovery`, `repair_rebuilds_a_damaged_index` |
| Exactly five tools are exposed | `exposes_exactly_the_five_read_only_tools` |
| Search defaults to five results / max twenty / 1,200-char snippets / two per document / IDs present | `search_limits_are_enforced_server_side`, `limits_default_max_and_per_document`, `snippets_are_capped_and_chunks_are_whole` |
| Complete chunk retrieval works | `get_chunk_returns_the_whole_stored_chunk` |
| Document pagination works | `document_pages_rejoin_exactly_over_multibyte_text`, `document_paging_over_multibyte_text` |
| Default document page size is 8,000 characters | `document_page_defaults_to_8000_chars` |
| No MCP refresh operation exists | `exposes_exactly_the_five_read_only_tools` (exact tool list) |
| Unit, integration, concurrency, recovery and URL security tests pass | `cargo test --all-targets` |
| Cross-platform builds are verified | CI matrix on ubuntu, windows and macos (once the PR runs) |

## Closed by the user (2026-12-17)

The user marked this phase done. Still open when it was marked:
- Windows CI on PR #9 had not finished (Linux and macOS passed).
- `ponytail-review` and `/ecc:rust-review` were not run: a file locked by rust-analyzer blocked local builds.
- The `cargo publish --workspace --dry-run` run was still going (7 of 10 crates verified).
- Tagging `v0.1.0` and `cargo publish` are left to the user. Revoke the crates.io token that was pasted into the chat before publishing.

## Done when

- [x] Every §23 box is ticked with evidence.
- [ ] CI is green on all three operating systems.
- [x] Every safety claim in the README links a passing test, and `docs/benchmarks.md` holds one measured run against docs-mcp-server.
- [ ] Commit-and-push checkpoint. Ask before tagging or publishing anything.
