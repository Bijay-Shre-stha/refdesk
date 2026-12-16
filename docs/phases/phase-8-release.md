# Phase 8: Release

**Goal:** v0.1.0 is cross-platform, verified and documented.

**Read:** spec §20, §21, §23 (acceptance criteria), §25, §26.
**Skills:** `ponytail:ponytail-audit`, `ecc:verification-loop`, `/ecc:rust-review`, `ecc:security-review`.

## Tasks

- [ ] Go through §23 line by line and confirm each criterion with a test or a command. List any gaps and fix them.
- [ ] CI (GitHub Actions): fmt, clippy `-D warnings` and tests on ubuntu, windows and macos.
- [ ] README following the §25.2 structure. Don't advertise anything that isn't implemented.
- [ ] LICENSE (MIT or Apache-2.0), CONTRIBUTING.md, SECURITY.md, CHANGELOG.md and `examples/config.toml`.
- [ ] Name checks from §26 (crates.io, GitHub, CLI conflicts). **Report them to the user; don't decide.**
- [ ] Release build and a tag. Publishing is the user's call.

### Positioning: safe and fast

- [ ] README section **"Safe to hand to an agent"**. List each guarantee and link the test that proves it:
  - read-only MCP with exactly five tools (MCP contract tests)
  - server-side limits (search limits, per-document cap, snippet length, page size)
  - single writer behind an OS lock (§20.3 concurrency tests)
  - journaled recovery (recovery tests)
  - SSRF and redirect blocking (crawler safety tests)

  No claim without a test.
- [ ] `docs/benchmarks.md` with a repeatable method. Measure on a fixed, representative docs site (the same URL and page cap for every tool):
  - cold start of `refdesk serve` until the first tool response
  - idle and peak RSS
  - index size on disk
  - p50/p95 `search` latency over a fixed query list
  - wall time to index the site

  Run the same set against `arabold/docs-mcp-server` with its default config. Record versions, machine and date.
- [ ] A small, ignored-by-default benchmark helper (`cargo bench` or an `examples/` binary) only if measuring by hand proves too noisy. Benchmarks are run by hand because they use the network; tests never do.
- [ ] Put numbers in the README only after they've been measured (§21), and link the method.

## Done when

- [ ] Every §23 box is ticked with evidence.
- [ ] CI is green on all three operating systems.
- [ ] Every safety claim in the README links a passing test, and `docs/benchmarks.md` holds one measured run against docs-mcp-server.
- [ ] Commit-and-push checkpoint. Ask before tagging or publishing anything.
