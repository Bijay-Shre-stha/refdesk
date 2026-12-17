# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.0]

### Added

- Offline packs: `refdesk pack export <source-id>` writes one source to a single checksummed file, and `refdesk pack import <file>` loads it on another machine without network access. Imports are journaled like `index`, and every pack is validated (format and schema version, checksum, counts, URL scope, line and file size limits) before anything is written.
- `get_source_status`, `list_sources` and `refdesk status` show `imported_at` for a source loaded from a pack, so agents can see how old the data is. The next successful `refresh` clears it.
- `storage.pack_max_bytes` and `storage.pack_max_line_bytes` settings.

### Changed

- The metadata database moves to schema v2. Read-only commands (`serve`, `search`, `get`, `pack export`) never migrate, so after upgrading run `refdesk doctor` (or any write command) once before starting the MCP server.

## [0.1.0]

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
