# Phase 3: Discovery & crawling

**Goal:** given a source, safely discover its pages and fetch their HTML within every limit. No extraction yet; the output is `(url, html)` pairs plus crawl stats and errors.

**Read:** spec §14, §16.1–16.3, §9.4–9.5.
**Skills:** `ponytail:ponytail`, `refdesk-crawler-safety`, `ecc:security-review`, `ecc:rust-testing`.

## Tasks

- [ ] `crates/refdesk-discovery`: URL normalization (a pure, deterministic function), scope checks (host and base-path prefix), sitemap parsing including sitemap index files, and internal-link extraction.
- [ ] `crates/refdesk-crawler`: one guarded reqwest client (`no_proxy`, a filtering DNS resolver, an IP-literal check, a custom redirect policy, timeouts, and the `refdesk/<ver>` UA).
- [ ] A `NetworkPolicy { allow_loopback }` that defaults to false and is used only by tests.
- [ ] Streaming body-size limit, content-type filter, concurrency semaphore, delay, max pages/depth, and retries with backoff for transient errors only.
- [ ] robots.txt following RFC 9309 (4xx = allow, 5xx = disallow), with `Sitemap:` lines feeding discovery.
- [ ] Discovery order: robots sitemaps → `/sitemap.xml` → link crawl.
- [ ] Record `crawl_runs` and `crawl_errors`, and mark a crawl partial when it has failures.
- [ ] Apply the same SSRF validation **and URL normalization** to `refdesk add` (replacing the basic `validate_source_url` in the CLI). Today `https://a.test/x` and `https://a.test/x/` register as two separate sources.
- [ ] Storage write functions for `crawl_runs` and `crawl_errors` (deferred from Phase 2).

## Done when

- [ ] All the tests listed in the `refdesk-crawler-safety` skill exist and pass (blocked ranges, mapped IPv6, decimal IP, redirect to metadata or out of scope, hop limit, oversize body, robots).
- [ ] A local test site with a sitemap and links is fully discovered, respects max_pages/depth, and dedupes normalized URLs.
- [ ] No test touches the real network.
- [ ] `/ecc:security-review` on the crawler crates finds no open issues.
- [ ] Commit-and-push checkpoint.
