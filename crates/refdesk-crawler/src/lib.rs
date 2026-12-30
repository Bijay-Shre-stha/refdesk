//! Crawl one source (spec §14): robots.txt → sitemaps → link crawl, all through the guarded
//! `Fetcher`. Output is a stream of [`CrawlEvent`]s; extraction and storage come later.

mod guard;
/// Local HTTP server for tests in this and downstream crates (`test-server` feature).
#[cfg(any(test, feature = "test-server"))]
pub mod test_server;

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use encoding_rs::{Encoding, UTF_8};
use refdesk_core::{CrawlStats, RefDeskError, Result, config::Crawler};
use refdesk_discovery::{Robots, Scope, extract_links, normalize, parse_sitemap};
use tokio::task::JoinSet;
use tokio::time::Instant;
use url::Url;

use guard::{FetchError, Fetched, Fetcher, Kind};
pub use guard::{NetworkPolicy, validate_source_url};

/// Cap on sitemap files read per crawl (indexes can nest).
const MAX_SITEMAP_FILES: usize = 50;

#[derive(Debug)]
pub struct FetchedPage {
    /// Normalized final URL (after redirects): the document's identity.
    pub url: Url,
    pub html: String,
    pub depth: u32,
}

#[derive(Debug)]
pub enum CrawlEvent {
    Page(FetchedPage),
    /// A URL that failed; record it in `crawl_errors`.
    Error {
        url: String,
        message: String,
        /// HTTP 404/410 or redirected out of scope: the page is gone, so refresh may
        /// delete it even after a partial crawl (§12.4). Other failures keep the document.
        gone: bool,
    },
}

/// Crawl the source at `base` (already normalized), calling `sink` per page and per failure
/// as they happen. A `sink` error aborts the crawl. Page failures never abort: they make
/// the run partial (see [`CrawlStats::status`]).
///
/// `sink` runs on the crawl task: keep it short (one small SQLite write is fine), or run the
/// crawl on a multi-thread runtime so in-flight fetches keep moving while it works.
pub async fn crawl(
    cfg: &Crawler,
    base: &Url,
    policy: NetworkPolicy,
    sink: impl FnMut(CrawlEvent) -> Result<()>,
) -> Result<CrawlStats> {
    let mut c = Crawl::new(cfg, base, policy, sink)?;
    c.run(base).await?;
    c.stats.discovered = c.seen.len() as u64;
    Ok(c.stats)
}

/// The URL that `url` redirects to, or `url` itself. Guarded like a crawl: robots.txt, the same
/// host and the address checks on every hop. Blocking, so never call it from async code.
pub fn resolve(cfg: &Crawler, url: &Url, policy: NetworkPolicy) -> Result<Url> {
    let failed = |m: String| RefDeskError::CrawlFailed(format!("{url}: {m}"));
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut c = Crawl::new(cfg, url, policy, |_| Ok(()))?;
            c.load_robots(url).await?;
            if !c.fetcher.robots().allowed(url) {
                return Err(failed("disallowed by robots.txt".into()));
            }
            c.pace().await;
            match c.fetcher.get(url, Kind::Html).await {
                Ok(f) if (200..300).contains(&f.status) => {
                    normalize(None, f.url.as_str()).map_err(RefDeskError::InvalidUrl)
                }
                Ok(f) => Err(failed(format!("HTTP {}", f.status))),
                Err(e) => Err(failed(e.to_string())),
            }
        })
}

/// docs.rs's sitemaps index every crate on the site (dozens of large files) and never list a
/// crate version's item pages, so a crate source skips them: rustdoc's own links reach every item.
fn uses_sitemaps(base: &Url) -> bool {
    base.host_str() != Some("docs.rs")
}

struct Crawl<'a, F> {
    cfg: &'a Crawler,
    fetcher: Fetcher,
    scope: Scope,
    seen: HashSet<String>,
    frontier: VecDeque<(Url, u32)>,
    stats: CrawlStats,
    last_request: Option<Instant>,
    sink: F,
}

impl<'a, F: FnMut(CrawlEvent) -> Result<()>> Crawl<'a, F> {
    fn new(cfg: &'a Crawler, base: &Url, policy: NetworkPolicy, sink: F) -> Result<Self> {
        let scope = Scope::new(base);
        Ok(Self {
            fetcher: Fetcher::new(cfg, scope.clone(), policy)?,
            cfg,
            scope,
            seen: HashSet::new(),
            frontier: VecDeque::new(),
            stats: CrawlStats::default(),
            last_request: None,
            sink,
        })
    }

    async fn run(&mut self, base: &Url) -> Result<()> {
        self.load_robots(base).await?;
        if matches!(self.fetcher.robots(), Robots::DisallowAll) {
            return Ok(());
        }
        self.enqueue(base.clone(), 0);
        if uses_sitemaps(base) {
            self.read_sitemaps(base).await?;
        }

        let mut tasks = JoinSet::new();
        loop {
            while tasks.len() < self.cfg.concurrency as usize {
                let Some((url, depth)) = self.frontier.pop_front() else {
                    break;
                };
                self.pace().await;
                let f = self.fetcher.clone();
                tasks.spawn(async move {
                    let res = f.get(&url, Kind::Html).await;
                    (url, depth, res)
                });
            }
            let Some(joined) = tasks.join_next().await else {
                return Ok(());
            };
            let (url, depth, res) =
                joined.map_err(|e| RefDeskError::CrawlFailed(format!("crawl task failed: {e}")))?;
            self.handle(url, depth, res)?;
        }
    }

    fn handle(
        &mut self,
        url: Url,
        depth: u32,
        res: std::result::Result<Fetched, FetchError>,
    ) -> Result<()> {
        let f = match res {
            Ok(f) if (200..300).contains(&f.status) => f,
            Ok(f) => {
                let gone = matches!(f.status, 404 | 410);
                return self.fail(&url, format!("HTTP {}", f.status), gone);
            }
            // The seed page itself not being HTML is an error; elsewhere it's just a skip.
            Err(FetchError::Unsupported(m)) if depth == 0 => return self.fail(&url, m, false),
            Err(FetchError::Unsupported(m)) => {
                tracing::debug!("skipped {m}");
                return Ok(());
            }
            Err(e) => return self.fail(&url, e.to_string(), false),
        };
        let final_url = normalize(None, f.url.as_str()).unwrap_or_else(|_| url.clone());
        if final_url != url {
            // Redirects may only stay on the host (guard); the page itself must be in scope.
            if !self.scope.contains(&final_url) {
                return self.fail(
                    &url,
                    format!("redirected outside the source: {final_url}"),
                    true,
                );
            }
            if self.seen.len() >= self.cfg.max_pages as usize
                || !self.seen.insert(final_url.to_string())
            {
                return Ok(()); // over the page cap, or a page we already have or will fetch
            }
        }
        let html = decode_html(&f.content_type, f.body);
        if depth < self.cfg.max_depth {
            // A rustdoc page's `all.html` lists every item: one huge page duplicating the rest.
            let rustdoc = html.contains(r#"<meta name="generator" content="rustdoc">"#);
            for link in extract_links(&html, &f.url) {
                if !(rustdoc && link.path().ends_with("/all.html")) {
                    self.enqueue(link, depth + 1);
                }
            }
        }
        self.stats.processed += 1;
        (self.sink)(CrawlEvent::Page(FetchedPage {
            url: final_url,
            html,
            depth,
        }))
    }

    fn fail(&mut self, url: &Url, message: String, gone: bool) -> Result<()> {
        tracing::warn!(url = %url, "crawl error: {message}");
        self.stats.failed += 1;
        (self.sink)(CrawlEvent::Error {
            url: url.to_string(),
            message,
            gone,
        })
    }

    /// Queue an in-scope, robots-allowed, unseen URL while under `max_pages`.
    fn enqueue(&mut self, url: Url, depth: u32) {
        if self.seen.len() >= self.cfg.max_pages as usize
            || !self.scope.contains(&url)
            || !self.fetcher.robots().allowed(&url)
        {
            return;
        }
        if self.seen.insert(url.to_string()) {
            self.frontier.push_back((url, depth));
        }
    }

    /// RFC 9309: 2xx → rules, 5xx or unreachable → disallow all, anything else → allow all.
    async fn load_robots(&mut self, base: &Url) -> Result<()> {
        if !self.cfg.respect_robots_txt {
            return Ok(());
        }
        let url = join(base, "/robots.txt")?;
        self.pace().await;
        let problem = match self.fetcher.get(&url, Kind::Any).await {
            Ok(f) if (200..300).contains(&f.status) => {
                self.fetcher.set_robots(Robots::parse(&f.body));
                return Ok(());
            }
            Ok(f) if f.status < 500 => return Ok(()),
            Ok(f) => format!("HTTP {}", f.status),
            Err(e) => e.to_string(),
        };
        self.fetcher.set_robots(Robots::DisallowAll);
        self.fail(
            &url,
            format!("robots.txt unavailable ({problem}); nothing crawled"),
            false,
        )
    }

    /// Robots `Sitemap:` lines first, else `/sitemap.xml`; indexes are followed.
    /// Sitemap problems are logged, not counted: link crawling still covers the site.
    async fn read_sitemaps(&mut self, base: &Url) -> Result<()> {
        let mut queue: VecDeque<Url> = self
            .fetcher
            .robots()
            .sitemaps()
            .iter()
            .filter_map(|s| normalize(None, s).ok())
            .collect();
        if queue.is_empty() {
            queue.push_back(join(base, "/sitemap.xml")?);
        }
        let mut done = HashSet::new();
        while let Some(sm) = queue.pop_front() {
            if done.len() >= MAX_SITEMAP_FILES {
                break;
            }
            if !self.scope.same_host(&sm)
                || !self.fetcher.robots().allowed(&sm)
                || !done.insert(sm.to_string())
            {
                continue;
            }
            self.pace().await;
            let body = match self.fetcher.get(&sm, Kind::Xml).await {
                Ok(f) if (200..300).contains(&f.status) => f.body,
                Ok(f) => {
                    tracing::debug!(url = %sm, "sitemap: HTTP {}", f.status);
                    continue;
                }
                Err(e) => {
                    tracing::debug!(url = %sm, "sitemap: {e}");
                    continue;
                }
            };
            match parse_sitemap(&String::from_utf8_lossy(&body)) {
                Ok(s) => {
                    for p in s.pages.iter().filter_map(|p| normalize(None, p).ok()) {
                        self.enqueue(p, 1);
                    }
                    queue.extend(s.sitemaps.iter().filter_map(|x| normalize(None, x).ok()));
                }
                Err(e) => tracing::warn!(url = %sm, "sitemap ignored: {e}"),
            }
        }
        Ok(())
    }

    /// Wait so request starts are at least `delay_between_requests_ms` apart.
    async fn pace(&mut self) {
        let delay = Duration::from_millis(self.cfg.delay_between_requests_ms);
        if let Some(last) = self.last_request {
            tokio::time::sleep_until(last + delay).await;
        }
        self.last_request = Some(Instant::now());
    }
}

fn decode_html(content_type: &str, body: Vec<u8>) -> String {
    let mime = content_type.parse::<mime::Mime>().ok();
    let encoding = match mime.as_ref().and_then(|m| m.get_param(mime::CHARSET)) {
        Some(label) => Encoding::for_label(label.as_str().as_bytes()),
        None => {
            // HTML charset declarations belong in the first 1024 bytes. Only parse that prefix.
            let prefix = String::from_utf8_lossy(&body[..body.len().min(1024)]);
            let doc = scraper::Html::parse_document(&prefix);
            let meta = scraper::Selector::parse("meta[charset]").expect("static selector");
            doc.select(&meta)
                .next()
                .and_then(|tag| tag.attr("charset"))
                .and_then(|label| Encoding::for_label(label.as_bytes()))
        }
    };
    if let Some(enc) = encoding
        && enc != UTF_8
    {
        return enc.decode_without_bom_handling(&body).0.into_owned();
    }
    // Reuse the response buffer for valid UTF-8, including when the label is unknown.
    String::from_utf8(body).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn join(base: &Url, path: &str) -> Result<Url> {
    base.join(path)
        .map_err(|e| RefDeskError::InvalidUrl(format!("{base}{path}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use test_server::{Resp, serve};

    const LOCAL: NetworkPolicy = NetworkPolicy {
        allow_loopback: true,
    };

    fn cfg() -> Crawler {
        Crawler {
            max_pages: 100,
            max_depth: 2,
            concurrency: 2,
            request_timeout_secs: 5,
            max_retries: 0,
            delay_between_requests_ms: 0,
            max_response_bytes: 10_000,
            respect_robots_txt: true,
        }
    }

    fn url(s: &str) -> Url {
        normalize(None, s).unwrap()
    }

    fn fetcher(base: &str, cfg: &Crawler, policy: NetworkPolicy) -> Fetcher {
        Fetcher::new(cfg, Scope::new(&url(base)), policy).unwrap()
    }

    /// A small docs site: robots with a Sitemap line → sitemap index → urlset, plus links.
    fn site(path: &str, b: &str) -> Resp {
        let page = |links: &[&str]| {
            let a: String = links
                .iter()
                .map(|l| format!("<a href=\"{l}\">x</a>"))
                .collect();
            Resp::html(format!("<html><body>{a}</body></html>"))
        };
        match path {
            "/robots.txt" => Resp::new(
                200,
                "text/plain",
                format!("User-agent: *\nDisallow: /docs/private\nSitemap: {b}/index.xml\n"),
            ),
            "/index.xml" => Resp::new(
                200,
                "application/xml",
                format!("<sitemapindex><sitemap><loc>{b}/s1.xml</loc></sitemap></sitemapindex>"),
            ),
            "/s1.xml" => Resp::new(
                200,
                "application/xml",
                format!(
                    "<urlset><url><loc>{b}/docs/a</loc></url><url><loc>{b}/docs/b?utm_source=x</loc></url>\
                     <url><loc>{b}/other</loc></url></urlset>"
                ),
            ),
            "/docs/" => page(&[
                "/docs/a#top",
                "/docs/b",
                "/docs/c",
                "/docs/private/x",
                "/docs/missing",
                "/docs/logo.png",
                "/docs/old",
                "/docs/sneaky",
                "http://example.invalid/ext",
                "/docs-other",
                "/docs/b/", // redirects to /docs/b: fetched once, indexed once
            ]),
            "/docs/a" => page(&["/docs/a/deep1"]),
            "/docs/a/deep1" => page(&["/docs/a/deep1/deep2"]),
            "/docs/b" | "/docs/c" | "/docs/a/deep1/deep2" => page(&[]),
            "/docs/old" => Resp::redirect(&format!("{b}/docs/c")),
            "/docs/b/" => Resp::redirect(&format!("{b}/docs/b")),
            "/docs/sneaky" => Resp::redirect(&format!("{b}/docs/private/y")),
            "/docs/logo.png" => Resp::new(200, "image/png", "PNG"),
            _ => Resp::status(404),
        }
    }

    #[tokio::test]
    async fn local_site_is_discovered_within_limits() {
        let srv = serve(site).await;
        let mut pages = Vec::new();
        let mut errors = Vec::new();
        let stats = crawl(&cfg(), &url(&format!("{}/docs/", srv.base)), LOCAL, |e| {
            match e {
                CrawlEvent::Page(p) => pages.push(p.url.path().to_string()),
                CrawlEvent::Error { url, message, .. } => errors.push((url, message)),
            }
            Ok(())
        })
        .await
        .unwrap();

        pages.sort();
        // deep2 sits at depth 3 (sitemap /docs/a is depth 1): beyond max_depth 2.
        assert_eq!(
            pages,
            ["/docs/", "/docs/a", "/docs/a/deep1", "/docs/b", "/docs/c"]
        );
        errors.sort();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].0.ends_with("/docs/missing") && errors[0].1 == "HTTP 404");
        assert!(errors[1].0.ends_with("/docs/sneaky") && errors[1].1.contains("robots.txt"));
        assert_eq!((stats.processed, stats.failed), (5, 2));
        assert_eq!(stats.status(), refdesk_core::CrawlStatus::Partial);

        let hits = srv.hits();
        for never in [
            "/other",
            "/docs/private/x",
            "/docs/private/y",
            "/docs-other",
            "/docs/a/deep1/deep2",
        ] {
            assert!(
                !hits.iter().any(|h| h == never),
                "{never} fetched: {hits:?}"
            );
        }
        // Each URL is requested once; /docs/c and /docs/b twice only because /docs/old and
        // /docs/b/ redirect there (the page itself is still indexed once, see `pages`).
        for h in &hits {
            let n = hits.iter().filter(|x| *x == h).count();
            let want = if h == "/docs/c" || h == "/docs/b" {
                2
            } else {
                1
            };
            assert_eq!(n, want, "{h}: {hits:?}");
        }
        assert_eq!(hits[0], "/robots.txt", "robots.txt comes first");
    }

    async fn crawl_html(content_type: &'static str, body: &'static [u8]) -> String {
        let srv = serve(move |path, _| match path {
            "/" => Resp::new(200, content_type, body),
            _ => Resp::status(404),
        })
        .await;
        let mut html = None;
        let stats = crawl(&cfg(), &url(&srv.base), LOCAL, |event| {
            match event {
                CrawlEvent::Page(page) => html = Some(page.html),
                CrawlEvent::Error { message, .. } => panic!("{message}"),
            }
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!((stats.processed, stats.failed), (1, 0));
        html.unwrap()
    }

    #[tokio::test]
    async fn header_charset_takes_precedence_over_meta() {
        let html = crawl_html(
            r#"text/html; version=1; Charset="Windows-1252""#,
            b"<meta charset=utf-8><p>caf\xe9 \x80</p>",
        )
        .await;
        assert_eq!(html, "<meta charset=utf-8><p>café €</p>");
    }

    #[tokio::test]
    async fn meta_charset_without_header_charset() {
        let html = crawl_html(
            "text/html",
            b"<META CHARSET='windows-1252'><p>\x93Hi\x94</p>",
        )
        .await;
        assert_eq!(html, "<META CHARSET='windows-1252'><p>“Hi”</p>");
    }

    #[tokio::test]
    async fn missing_charset_uses_utf8() {
        let html = crawl_html(
            "text/html",
            "<!-- <meta charset=windows-1252> --><p>café</p>".as_bytes(),
        )
        .await;
        assert!(html.ends_with("<p>café</p>"));
    }

    #[tokio::test]
    async fn unknown_charset_keeps_lossy_utf8() {
        let html = crawl_html("text/html; charset=unknown", b"<p>caf\xc3\xa9 \xff</p>").await;
        assert_eq!(html, "<p>café �</p>");
    }

    #[test]
    fn docs_rs_skips_sitemaps() {
        let u = |s| Url::parse(s).unwrap();
        assert!(!uses_sitemaps(&u(
            "https://docs.rs/tokio/1.40.0/tokio/index.html"
        )));
        assert!(uses_sitemaps(&u("https://doc.rust-lang.org/book/")));
    }

    #[tokio::test]
    async fn all_html_is_only_skipped_from_rustdoc_pages() {
        let srv = serve(|path, _| match path {
            "/robots.txt" => Resp::status(404),
            // A plain site whose root is an `all.html` and links to another one.
            "/guide/all.html" => Resp::html(r#"<a href="more/all.html">more</a>"#),
            "/guide/more/all.html" => Resp::html("<p>more</p>"),
            _ => Resp::status(404),
        })
        .await;
        let base = url(&format!("{}/guide/all.html", srv.base));
        let stats = crawl(&cfg(), &base, LOCAL, |_| Ok(())).await.unwrap();
        assert_eq!(stats.processed, 2, "non-rustdoc all.html pages are crawled");
    }

    #[tokio::test]
    async fn max_pages_caps_the_crawl() {
        let srv = serve(site).await;
        let cfg = Crawler {
            max_pages: 2,
            ..cfg()
        };
        let mut n = 0;
        let stats = crawl(&cfg, &url(&format!("{}/docs/", srv.base)), LOCAL, |_| {
            n += 1;
            Ok(())
        })
        .await
        .unwrap();
        assert_eq!((stats.discovered, stats.processed, n), (2, 2, 2));
    }

    #[tokio::test]
    async fn robots_5xx_fetches_nothing() {
        let srv = serve(|_, _| Resp::status(503)).await;
        let stats = crawl(&cfg(), &url(&srv.base), LOCAL, |_| Ok(()))
            .await
            .unwrap();
        assert_eq!(srv.hits(), ["/robots.txt"]);
        assert_eq!((stats.processed, stats.failed), (0, 1));
        assert_eq!(stats.status(), refdesk_core::CrawlStatus::Failed);
    }

    #[tokio::test]
    async fn redirects_are_validated_on_every_hop() {
        let srv = serve(|path, b| match path {
            "/meta" => Resp::redirect("http://169.254.169.254/latest/meta-data/"),
            "/away" => Resp::redirect("http://example.invalid/"),
            "/hop" => Resp::redirect(&format!("{b}/ok")),
            "/ok" => Resp::html("ok"),
            p if p.starts_with("/loop/") => {
                let n: u32 = p[6..].parse().unwrap();
                Resp::redirect(&format!("{b}/loop/{}", n + 1))
            }
            _ => Resp::status(404),
        })
        .await;
        let f = fetcher(&srv.base, &cfg(), LOCAL);
        for (p, needle) in [
            ("/meta", "blocked address 169.254.169.254"),
            ("/away", "leaves the source scope"),
            ("/loop/0", "more than 5 redirects"),
        ] {
            match f.get(&url(&format!("{}{p}", srv.base)), Kind::Html).await {
                Err(FetchError::Blocked(m)) => assert!(m.contains(needle), "{p}: {m}"),
                other => panic!("{p}: expected Blocked, got {other:?}"),
            }
        }
        let ok = f
            .get(&url(&format!("{}/hop", srv.base)), Kind::Html)
            .await
            .unwrap();
        assert_eq!((ok.status, ok.url.path()), (200, "/ok"));
        let hits = srv.hits();
        assert!(hits.iter().any(|h| h == "/loop/5"));
        assert!(!hits.iter().any(|h| h == "/loop/6"), "hop limit exceeded");
    }

    #[tokio::test]
    async fn loopback_hostname_is_blocked_by_the_resolver() {
        let srv = serve(|_, _| Resp::html("secret")).await;
        let port = url(&srv.base).port().unwrap();
        let local = format!("http://localhost:{port}/");
        let f = fetcher(&local, &cfg(), NetworkPolicy::default());
        let err = f.get(&url(&local), Kind::Html).await.unwrap_err();
        assert!(
            matches!(&err, FetchError::Blocked(m) if m.contains("blocked")),
            "{err:?}"
        );
        // And the literal form is refused before any connection.
        let lit = f.get(&url(&srv.base), Kind::Html).await.unwrap_err();
        assert!(matches!(lit, FetchError::Blocked(_)), "{lit:?}");
        assert!(srv.hits().is_empty(), "the server must never be contacted");
    }

    #[tokio::test]
    async fn oversized_bodies_are_aborted() {
        let srv = serve(|path, _| {
            let mut r = Resp::html(vec![b'x'; 10_001]);
            r.length = path == "/with-length";
            r
        })
        .await;
        let f = fetcher(&srv.base, &cfg(), LOCAL);
        for p in ["/no-length", "/with-length"] {
            let err = f
                .get(&url(&format!("{}{p}", srv.base)), Kind::Html)
                .await
                .unwrap_err();
            assert!(
                matches!(&err, FetchError::Other(m) if m.contains("max_response_bytes")),
                "{p}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn only_transient_failures_are_retried() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let srv = serve(move |path, _| match path {
            "/flaky" if c.fetch_add(1, Ordering::SeqCst) == 0 => {
                let mut r = Resp::status(503);
                r.headers.push(("Retry-After", "0".into()));
                r
            }
            "/flaky" => Resp::html("ok"),
            _ => Resp::status(404),
        })
        .await;
        let cfg = Crawler {
            max_retries: 3,
            ..cfg()
        };
        let f = fetcher(&srv.base, &cfg, LOCAL);
        let ok = f
            .get(&url(&format!("{}/flaky", srv.base)), Kind::Html)
            .await
            .unwrap();
        assert_eq!(ok.status, 200);
        let nf = f
            .get(&url(&format!("{}/gone", srv.base)), Kind::Html)
            .await
            .unwrap();
        assert_eq!(nf.status, 404);
        assert_eq!(
            srv.hits(),
            ["/flaky", "/flaky", "/gone"],
            "404 is not retried"
        );
    }
}
