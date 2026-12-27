# Phase 3: Discovery & crawling

**Goal:** given a source, safely discover its pages and fetch their HTML within every limit. No extraction yet; the output is `(url, html)` pairs plus crawl stats and errors.

**Read:** spec §14, §16.1–16.3, §9.4–9.5.
**Skills:** `ponytail:ponytail`, `refdesk-crawler-safety`, `ecc:security-review`, `ecc:rust-testing`.

## Tasks

- [x] `crates/refdesk-discovery`: URL normalization (a pure, deterministic function), scope checks (host and base-path prefix), sitemap parsing including sitemap index files, and internal-link extraction.
- [x] `crates/refdesk-crawler`: one guarded reqwest client (`no_proxy`, a filtering DNS resolver, an IP-literal check, a custom redirect policy, timeouts, and the `refdesk/<ver>` UA).
- [x] A `NetworkPolicy { allow_loopback }` that defaults to false and is used only by tests.
- [x] Streaming body-size limit, content-type filter, concurrency semaphore, delay, max pages/depth, and retries with backoff for transient errors only.
- [x] robots.txt following RFC 9309 (4xx = allow, 5xx = disallow), with `Sitemap:` lines feeding discovery.
- [x] Discovery order: robots sitemaps → `/sitemap.xml` → link crawl.
- [x] Record `crawl_runs` and `crawl_errors`, and mark a crawl partial when it has failures.
- [x] Apply the same SSRF validation **and URL normalization** to `refdesk add` (replacing the basic `validate_source_url` in the CLI). Today `https://a.test/x` and `https://a.test/x/` register as two separate sources.
- [x] Storage write functions for `crawl_runs` and `crawl_errors` (deferred from Phase 2).

## Done when

- [x] All the tests listed in the `refdesk-crawler-safety` skill exist and pass (blocked ranges, mapped IPv6, decimal IP, redirect to metadata or out of scope, hop limit, oversize body, robots).
- [x] A local test site with a sitemap and links is fully discovered, respects max_pages/depth, and dedupes normalized URLs.
- [x] No test touches the real network.
- [x] `/ecc:security-review` on the crawler crates finds no open issues.
- [x] Commit-and-push checkpoint.

## Scope policy (resolves the §14.3 gap)

- A source's scope is the base URL's **exact host and port** plus its **path prefix**. `https://docs.rs/tokio` covers `/tokio` and `/tokio/...`, never `/tokio-util` or any other docs.rs path.
- When the last path segment looks like a file (`/docs/index.html`), the prefix is its directory (`/docs`). A version (`/en/6.0`, `/5.x`) or a path with a trailing slash is a directory itself.
- http and https share a scope, so an `http → https` upgrade redirect stays in scope.
- **Subdomains are out of scope.** `sub.docs.rs` is a different source. Register it separately if you want it.
- robots.txt and sitemaps may live anywhere on the same host. Sitemap entries and links outside the prefix are dropped.
- Redirect hops may not leave the host, and at most 5 are followed. A page whose final URL leaves the prefix is recorded as a crawl error.
- `refdesk add` normalizes the URL the same way as crawled URLs and refuses IP literals in blocked ranges and `localhost` names. It does no DNS lookup, so hostnames are checked by the guarded resolver on every connection.

### Known, accepted gaps (from the Phase 3 reviews)

- A same-host redirect that leaves the path prefix is still *requested* (then recorded as an error). Robots-disallowed hops are refused before the request.
- An https → http redirect on the same host is followed.
- 6to4 (`2002::/16`) and Teredo (`2001::/32`) addresses aren't unwrapped. They route via public relays, not to local hosts.
- `cargo audit` hasn't been run (`cargo-audit` isn't installed).
