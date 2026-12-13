---
name: refdesk-crawler-safety
description: The rules for every network fetch RefDesk makes, covering SSRF blocking (loopback, private, link-local, cloud metadata), DNS and redirect validation, proxy bypass, crawl scope, URL normalization, robots.txt, response-size, timeout and retry limits, and how to test all of this against a local server. Use it whenever you write or touch discovery, sitemaps, link extraction, the reqwest client, redirects, robots.txt, or any code that turns a user-supplied URL into an HTTP request, including `refdesk add` URL validation.
---

# RefDesk crawler safety

Spec: `docs/refdesk.md` §14, §16.1–16.3, §20.1.

Users supply URLs, and redirects and sitemaps supply more. Treat every URL as hostile until it has been checked. Send all fetches through **one** guarded client so that no code path can skip the checks.

## The guarded client

Build one `reqwest::Client` and use it for everything (pages, sitemaps, robots.txt):

1. **`.no_proxy()`**: reqwest picks up `HTTP(S)_PROXY` from the environment. With a proxy, the proxy resolves DNS and your IP check never runs.
2. **A custom DNS resolver** (`.dns_resolver(Arc<impl reqwest::dns::Resolve>)`). Resolve with `tokio::net::lookup_host`, **drop every disallowed IP**, and error if none remain. This runs for every connection, redirects included, and it closes the DNS-rebinding gap because the checked IP is the one that gets connected.
3. **IP-literal hosts skip the resolver.** So also check URLs whose host parses as an IP, both up front and inside the redirect policy. The `url` crate normalizes `http://2130706433/` and `http://0x7f.1/` to `127.0.0.1`, so check the *parsed* host.
4. **`redirect::Policy::custom`**: stop after N hops (`attempt.previous().len()`). Check scheme, IP literal and **crawl scope** on every hop.
5. Set `timeout(request_timeout_secs)` and a fixed User-Agent of `refdesk/<version>`. Never put user or personal info in headers.

### Disallowed addresses

Use std helpers where they exist (confirm them on your toolchain):
- IPv4: unspecified `0.0.0.0/8`, loopback `127/8`, private `10/8`, `172.16/12`, `192.168/16`, link-local `169.254/16` (this includes the cloud metadata address `169.254.169.254`), CGNAT `100.64/10`, multicast, broadcast, and documentation/benchmark ranges.
- IPv6: `::`, `::1`, unique-local `fc00::/7`, link-local `fe80::/10`, multicast, and **IPv4-mapped `::ffff:a.b.c.d`**. Unwrap it with `to_ipv4_mapped()` and re-check it as v4, otherwise `::ffff:127.0.0.1` gets through.

### The test-only loopback escape hatch

Deterministic tests need a local HTTP server on `127.0.0.1`, which the guard blocks. Make the policy a value, for example `NetworkPolicy { allow_loopback: bool }`. It defaults to `false`, only tests construct it with `true`, and it is **never** reachable from config or CLI flags. The tests that check blocking use the default policy.

## Scope

- Allowed schemes: `http` and `https` only.
- Default scope: **same host (exact, case-insensitive) and the base URL's path prefix**. With `https://docs.rs/tokio`, stay under `/tokio`, not all of docs.rs. Subdomains are out of scope unless a future explicit policy says otherwise (§14.3). This is a spec gap that this skill resolves, so keep it documented in `docs/`.
- External links are recorded nowhere and fetched never.

## URL normalization (also used for document IDs)

Drop the fragment, lowercase the host, resolve relative URLs against the page URL, remove tracking params (`utm_*`, `fbclid`, `gclid`, `ref`), and keep any other query params. Apply one trailing-slash rule everywhere. Dedupe on the normalized string. The function must be deterministic and pure, because `document_id` is a hash of its output.

## Response limits

- Accept only `text/html` (pages) and XML (sitemaps).
- Enforce `max_response_bytes` **while streaming** (`resp.chunk().await` and a running total), because `Content-Length` can be absent or false. The count applies to decoded bytes, which also catches decompression bombs.
- Enforce `max_pages` and `max_depth`, run at most `concurrency` requests at once (`tokio::sync::Semaphore`), and wait `delay_between_requests_ms` between requests.
- Retry only transient failures (timeouts, connection resets, 429, 5xx), up to `max_retries`, with backoff, and honor `Retry-After` when present. Never retry other 4xx responses.
- Log each failure to `crawl_errors`. Too many failures makes the crawl **partial**, not fatal (see `refdesk-index-mutation` for why that matters).

## robots.txt (RFC 9309)

- Fetch it once per crawl through the guarded client.
- 2xx → parse it for the `refdesk` user-agent group, falling back to `*`. The longest matching Allow/Disallow wins. Also read the `Sitemap:` lines, which come first in discovery order (§14.1).
- 4xx → no restrictions. 5xx or a network error → **disallow everything** for this crawl.
- Prefer a maintained parser crate over hand-rolling one; check that it handles groups, longest match and wildcards.

## Tests to leave behind

Use the default policy unless the test needs the local server:
- each blocked range as a literal URL, including `::ffff:127.0.0.1`, `http://2130706433/` and `169.254.169.254`
- a hostname that resolves to loopback (`localhost`)
- an allowed local server redirecting to `169.254.169.254`, to an out-of-scope host, and past the hop limit → all rejected
- a body larger than the limit without `Content-Length` → aborted
- robots: a Disallow is respected, 5xx → nothing fetched
- normalization table tests (fragments, case, tracking params, relative paths) are deterministic
