# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.6.1] - 2026-12-27

### Added

- `refdesk sources` and `refdesk status` print JSON with `--json`, with the same fields as the MCP tools `list_sources` and `get_source_status`. `sources` prints a plain list, `[]` when there is none.

### Fixed

- `refdesk sync` indexes crates whose library name differs from the package name, such as `md-5`: it reads the name from docs.rs's redirect. A failed source left by an earlier version can be removed with `refdesk remove`.

## [0.6.0] - 2026-12-27

### Added

- All five MCP tools declare the read-only, destructive, idempotent and open-world hints, so clients can see that they only read local data.
- `refdesk sync` also reads `package-lock.json` and `uv.lock`. npm and Python packages are looked up in a built-in catalog of documentation sites; the ones it doesn't know are listed.
- `refdesk pack search` and `refdesk pack get`: find and import ready-made packs, with the size and SHA-256 of each pack built into RefDesk. The first 28 packs include tokio, React, Next.js, Vue, TypeScript, Django, NumPy and pandas. `sync` uses a pack instead of crawling when there is one.

### Fixed

- A source URL ending in a version, such as `https://docs.djangoproject.com/en/6.0`, was taken for a file, so every other version was crawled too. It now covers only that version. For a source you already have, a `refdesk refresh` in which no page fails drops the others; otherwise remove it and add it again. A pack exported from such a source by an older version can't be imported: export it again.

### Changed

- Pages with identical text, such as `/a`, `/a.html` and `/a?id=heading`, are indexed once, under the shortest URL, so copies no longer crowd out other results. `refdesk refresh` cleans up existing sources.
- `refdesk sync` without `--lock` reads every supported lockfile in the nearest directory that has one, not only `Cargo.lock`.

## [0.5.1] - 2026-12-21

### Added

- `cargo binstall refdesk` installs the prebuilt binary.
- `server.json`, and the server name in the README, for the MCP Registry.

### Changed

- The README starts with the quick start. No behaviour changes.

## [0.5.0] - 2026-12-20

### Added

- `refdesk sync` indexes the docs.rs pages for the dependencies in a project's `Cargo.lock` that aren't indexed yet, in one command. Direct dependencies by default; `--all`, `--only` and `--dry-run` change that. Running it again continues where it stopped.
- `refdesk setup` connects Claude Code, Codex, VS Code and Cursor to the MCP server, and tells the agent to search RefDesk first. It only lists the changes unless you pass `--yes`, and never replaces an existing `refdesk` entry.

### Changed

- The MCP server's instructions now tell clients when to use it. The five tools are unchanged.

## [0.4.0] - 2026-12-17

### Added

- Rust docs desk: `refdesk add --cargo-lock Cargo.lock` lists one docs.rs source per crates.io package version in the lockfile (named `<crate>@<version>`). It registers them only with `--yes`. Narrow the list with `--only serde,tokio` or `--direct-only` (the workspace's own dependencies). Path, git and other-registry packages are skipped.
- Rustdoc pages are titled by their item path (`tokio::sync::Mutex`) instead of "Struct Mutex". The declaration stays one intact code block, and the auto-trait and blanket impl lists, identical on every type page, are dropped. The MCP contract is unchanged.

### Changed

- Crawls skip rustdoc's `all.html` (one huge page duplicating every item), and docs.rs sources don't read docs.rs's site-wide sitemaps.
- Re-running `add --cargo-lock --yes` after `Cargo.lock` changes registers only the new versions. Old versions are never removed automatically: use `refdesk remove`.
- Releases are automatic: merging a version bump to `main` builds, tags and publishes it (GitHub Release and crates.io). Merges without a version bump release nothing.

### Notes

- Pages indexed before 0.4.0 keep their old titles until the next `refresh` of their source. No schema change.

## [0.3.0] - 2026-12-17

### Added

- `refdesk update` replaces the binary with the latest GitHub release for this platform, after checking the archive against the release's `SHA256SUMS.txt`. A mismatch or missing entry is refused before anything is replaced. It takes the writer lock, so it never runs during `index`, `refresh`, `remove` or `pack import`. `refdesk update --check` only prints the current and latest version.
- CLI commands (never `serve`) print a one-line notice on stderr, at most once a day, when a newer release exists. Turn it off with `update_check = false` under `[general]` in `config.toml`.

### Notes

- A binary installed with `cargo install` isn't replaced: `refdesk update` tells you to run `cargo install refdesk` instead. Platforms without a release binary (for example Linux on ARM) get the same advice.
- No schema change in this release: no re-index or `refdesk doctor` needed after updating.

## [0.2.0] - 2026-12-17

### Added

- Offline packs: `refdesk pack export <source-id>` writes one source to a single checksummed file, and `refdesk pack import <file>` loads it on another machine without network access. Imports are journaled like `index`, and every pack is validated (format and schema version, checksum, counts, URL scope, line and file size limits) before anything is written.
- `get_source_status`, `list_sources` and `refdesk status` show `imported_at` for a source loaded from a pack, so agents can see how old the data is. The next successful `refresh` clears it.
- `storage.pack_max_bytes` and `storage.pack_max_line_bytes` settings.
- `refdesk pack export` refuses a source that hasn't been indexed yet, instead of writing an empty pack.

### Changed

- The metadata database moves to schema v2. Read-only commands (`serve`, `search`, `get`, `pack export`) never migrate, so after upgrading run `refdesk doctor` (or any write command) once before starting the MCP server.

## [0.1.0] - 2026-12-17

First release.

### Added

- `refdesk add`, `sources`, `index`, `refresh`, `remove` and `status` to manage documentation sources.
- Crawler with sitemap and link discovery, robots.txt support, host scope, size, page, depth, timeout and redirect limits, and SSRF protection (resolved IPs checked on every redirect).
- HTML extraction to normalized Markdown, and deterministic chunking (target 300 words, code blocks kept whole where possible).
- SQLite (WAL) for canonical content and metadata; Tantivy for full-text search.
- An exclusive OS-backed writer lock, a journal for every index change, crash recovery and `refdesk doctor --repair`.
- Incremental refresh: only changed pages are re-indexed, and pages that couldn't be reached aren't deleted.
- `refdesk search` and `refdesk get chunk|document`, with `--json`.
- `refdesk serve`: a read-only MCP server over stdio with five tools (`search_docs`, `get_chunk`, `get_document`, `list_sources`, `get_source_status`) and limits enforced by the server.
- CI on Linux, Windows and macOS.
- Install with `cargo install refdesk`, or download a prebuilt binary for Windows, Linux or macOS from the GitHub Release.

[Unreleased]: https://github.com/Bijay-Shre-stha/refdesk/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Bijay-Shre-stha/refdesk/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Bijay-Shre-stha/refdesk/releases/tag/v0.1.0
