# RefDesk build phases

The spec `docs/refdesk.md` §22 is split into one file per phase. **Work on one phase at a time.** Read only the current phase file and the spec sections it lists, not the whole 1,900-line spec.

| # | Phase | File | Status |
|---|---|---|---|
| 1 | Foundation | [phase-1-foundation.md](phase-1-foundation.md) | ✅ done |
| 2 | Storage & index ownership | [phase-2-storage.md](phase-2-storage.md) | ✅ done |
| 3 | Discovery & crawling | [phase-3-crawling.md](phase-3-crawling.md) | ✅ done |
| 4 | Extraction & chunking | [phase-4-extraction-chunking.md](phase-4-extraction-chunking.md) | ✅ done |
| 5 | Indexing & recovery | [phase-5-indexing-recovery.md](phase-5-indexing-recovery.md) | ✅ done |
| 6 | Search & retrieval | [phase-6-search.md](phase-6-search.md) | ✅ done |
| 7 | MCP server | [phase-7-mcp.md](phase-7-mcp.md) | ✅ done |
| 8 | Release | [phase-8-release.md](phase-8-release.md) | ✅ done |
| 9 | Offline packs (post-V1) | [phase-9-offline-packs.md](phase-9-offline-packs.md) | ✅ done |
| 10 | Self-update (post-V1) | [phase-10-self-update.md](phase-10-self-update.md) | ✅ done |
| 11 | Rust docs desk (post-V1) | [phase-11-rust-docs.md](phase-11-rust-docs.md) | ✅ done |
| 12 | Easier setup, more sources, better search (post-V1, parts A to E) | [phase-12-setup-and-sync.md](phase-12-setup-and-sync.md) | 🟨 in progress |

Phases 9 to 12 start only after v0.1.0 has shipped. They go beyond spec §24 and keep every invariant in `CLAUDE.md`.

Status values: ⬜ todo · 🟨 in progress · ✅ done (committed and pushed).

## Phase loop

1. Pick the first phase that isn't ✅, create branch `phase-N-<slug>` from the latest `main`, set the phase to 🟨, and read its file and the spec sections it lists.
2. Load the skills it lists (project skills are in `.claude/skills/`). **Ponytail** (`ponytail:ponytail`) governs all code you write.
3. Work through the task checkboxes and tick each one as it lands. Every non-trivial piece of logic leaves at least one test behind.
4. Run the **Done when** checks and make sure every one passes.
5. Review: `ponytail:ponytail-review` (over-engineering), then `/ecc:rust-review` (correctness). Fix what they find.
6. **Stop and ask the user to commit and push** the phase branch (see the *Phase completion* section in `CLAUDE.md`). Don't start the next phase until they answer.
7. Mark the phase ✅ here in that commit, then ask whether to open a PR or merge into `main`.
