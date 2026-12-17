# Phase 11: Rust docs desk (post-V1)

**Goal:** `refdesk add --cargo-lock Cargo.lock` registers the docs.rs pages for the exact crate versions a project uses, and rustdoc pages are searchable by item path and signature.

**Read:** spec §12.2, §14 (scope, limits, robots), §15 (extraction), §8 (chunking), §10.1 (schema).
**Skills:** `ponytail:ponytail`, `refdesk-crawler-safety`, `refdesk-index-mutation`, `ecc:rust-testing`.

## Design decisions

- **Each crate version is a normal source.**
  - Root: `https://docs.rs/<crate>/<version>/<crate_lib_name>/`
  - Scope: that path prefix.
  - Source name: `<crate>@<version>`.
  - No new source type in the search engine.
- **docs.rs is static HTML,** so the existing crawler is enough: no JS rendering, and robots.txt and the rate limits stay in force.
- **The MCP contract doesn't change.** Rustdoc structure goes into the fields that already exist:
  - the item path (`tokio::sync::Mutex`) becomes the document title and the heading path
  - the item declaration (`pre.item-decl`) is kept as a code block, which chunking keeps whole
- `ponytail:` add a dedicated Tantivy `item_path` field only if ranking on title and headings proves too weak; it needs a schema bump and a rebuild.

## Tasks

- [ ] Parse `Cargo.lock` with the existing `toml` dependency.
  - Take only packages from the crates.io registry: skip path and git dependencies, and the workspace's own crates.
  - Deduplicate to one source per crate version.
  - Flags: `--only <crates>` and `--direct-only` (with `Cargo.toml`) to keep the source list small.
- [ ] Dry run by default: print the sources that would be registered, and register them only with `--yes`.
- [ ] Default per-crate page and depth caps tuned for docs.rs: skip `all.html`, `src/` and versioned links outside the scope.
- [ ] A rustdoc-aware extraction step, used when the page is rustdoc (detected from the generator meta tag or the rustdoc markup):
  - item path from the main heading
  - declaration block kept whole
  - sidebar and navigation stripped
  - falls back to the generic extractor
- [ ] `refresh` after `Cargo.lock` changes:
  - register the new versions
  - never delete old ones automatically (§12.4 spirit)
  - `refdesk remove` cleans them up explicitly

## Done when

- [ ] A fixture `Cargo.lock` with registry, path and git dependencies produces exactly the expected source list.
- [ ] Rustdoc fixture pages, served from a local server (never docs.rs in tests), give chunks whose title is the item path and whose declaration code block is intact.
- [ ] Searching `Mutex lock` against a fixture crate returns the item page first.
- [ ] A manual check against real docs.rs for one small crate, with the crawler limits respected.
- [ ] `ponytail:ponytail-review` and `/ecc:rust-review` are clean. Commit-and-push checkpoint.
