# Contributing to RefDesk

Thanks for helping. Useful areas: documentation extraction, search relevance, cross-platform support, crawler reliability, MCP compatibility, benchmarks, tests and docs.

## Before you start

- Read the part of the spec ([docs/refdesk.md](docs/refdesk.md)) that covers what you're changing. It's the source of truth.
- For anything bigger than a fix, open an issue first so we can agree on the approach.
- Features listed as non-goals (spec §2.2) are out of scope for v0.1: JavaScript rendering, embeddings, a GUI, MCP-triggered indexing, background crawling.

## Rules that PRs must keep

- **The CLI is the only index writer.** `index`, `refresh` and `remove` take the OS-backed writer lock.
- **The MCP server is read-only,** with exactly five tools. `refdesk-mcp` must not depend on `refdesk-indexer` or `refdesk-crawler` (CI checks this).
- **Every index change goes through the `index_operations` journal:** Tantivy commits, then SQLite, then the generation goes up.
- **MCP limits are enforced on the server,** and offsets count Unicode characters.
- **The crawler blocks SSRF** and re-checks the resolved IP on every redirect.
- **Tests never use the network:** use the local test server (`refdesk-crawler`'s `test-server` feature) and `tempfile`.
- Typed `RefDeskError` errors in library code; `anyhow` only in the CLI.
- Don't log document content or sensitive headers.

## Workflow

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

All three must pass; CI runs them on Linux, Windows and macOS. Keep changes small, reuse what exists, and leave a test for each piece of non-trivial logic. Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages (`feat(search): ...`, `fix(crawler): ...`).

## License

By contributing, you agree that your contributions are dual-licensed under MIT or Apache-2.0, as in the README, without additional terms.

## Releasing

1. Bump `version` in the root `Cargo.toml` (and the internal `refdesk-*` dependency versions in `crates/*/Cargo.toml`), and move the `[Unreleased]` notes in `CHANGELOG.md` under a `## [x.y.z]` heading.
2. Merge to `main`. That's all.

Every push to `main` runs `.github/workflows/release.yml`. Its first job reads the version from `Cargo.toml`. If `vx.y.z` is already tagged, it stops, so merges without a version bump release nothing. Otherwise it builds the binaries, publishes the GitHub Release (creating the `vx.y.z` tag at the merge commit) with notes from `CHANGELOG.md`, then publishes every crate to crates.io through Trusted Publishing. A missing `## [x.y.z]` CHANGELOG section fails the release before anything is published. Pushing a `vx.y.z` tag by hand still works and must match `Cargo.toml`. No token is stored; each crate lists this repository and `release.yml` under its crates.io Settings → Trusted Publishing.
