//! Pure URL discovery (spec §14): normalization, crawl scope, sitemaps, links, robots.txt.
//! No I/O here; the crawler feeds bytes in and acts on what comes out.

use url::Url;

/// Query parameters that only track clicks and never change page content (§14.2).
const TRACKING_PARAMS: &[&str] = &["fbclid", "gclid", "ref"];

/// Canonical form of `raw` resolved against `base` (§14.2). Deterministic and pure:
/// `document_id` is a hash of its output, so changing it re-IDs every document.
///
/// Rules: http(s) only, no credentials, no fragment, lowercase host (done by `url`),
/// tracking params removed, other params kept in order. A trailing slash is kept:
/// `/book/` and `/book` resolve relative links differently and may be different pages.
pub fn normalize(base: Option<&Url>, raw: &str) -> Result<Url, String> {
    let mut url = Url::options()
        .base_url(base)
        .parse(raw.trim())
        .map_err(|e| format!("{raw}: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{raw}: only http and https are supported"));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(format!("{raw}: missing host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{raw}: credentials in URLs are not supported"));
    }
    url.set_fragment(None);
    if url.query().is_some() {
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| !k.starts_with("utm_") && !TRACKING_PARAMS.contains(&k.as_ref()))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
        }
    }
    Ok(url)
}

/// What a source may crawl (§14.3): the base URL's exact host and port, and its path prefix.
/// Subdomains are out of scope (see docs/phases/phase-3-crawling.md, "Scope policy").
#[derive(Debug, Clone)]
pub struct Scope {
    host: String,
    port: Option<u16>,
    prefix: String,
}

impl Scope {
    /// `base` should already be normalized. A last segment that looks like a file
    /// (`/docs/index.html`) scopes to its directory (`/docs`). A version (`/en/6.0`, `/5.x`)
    /// or anything with a trailing slash is a directory itself.
    pub fn new(base: &Url) -> Self {
        let path = base.path();
        let prefix = match path.rsplit_once('/') {
            Some((dir, last)) if is_file(last) => dir,
            _ => path.trim_end_matches('/'),
        };
        Self {
            host: base.host_str().unwrap_or_default().to_string(),
            port: base.port(),
            prefix: prefix.to_string(),
        }
    }

    /// Same host and port; any path. Used for robots.txt, sitemaps and redirect hops.
    /// http and https share scope (`port()` is `None` for both defaults).
    pub fn same_host(&self, url: &Url) -> bool {
        matches!(url.scheme(), "http" | "https")
            && url.host_str() == Some(self.host.as_str())
            && url.port() == self.port
    }

    /// Same host, and the path is the prefix itself or below it (`/tokio` never matches `/tokio-util`).
    pub fn contains(&self, url: &Url) -> bool {
        let p = url.path();
        self.same_host(url)
            && (self.prefix.is_empty()
                || p == self.prefix
                || p.strip_prefix(&self.prefix)
                    .is_some_and(|r| r.starts_with('/')))
    }
}

/// `index.html`, but not `6.0`, `v1.2.3` or `5.x`: a file extension is two or more characters
/// and starts with a letter.
fn is_file(segment: &str) -> bool {
    segment
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.len() > 1 && ext.starts_with(|c: char| c.is_ascii_alphabetic()))
}

/// Parsed sitemap: page URLs (`<urlset>`) and nested sitemaps (`<sitemapindex>`), as raw strings.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Sitemap {
    pub pages: Vec<String>,
    pub sitemaps: Vec<String>,
}

/// Parse a sitemap or sitemap index. roxmltree rejects any DTD by default (`allow_dtd: false`),
/// so a hostile sitemap can't use entities to read files (XXE) or blow up memory.
pub fn parse_sitemap(xml: &str) -> Result<Sitemap, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("invalid sitemap XML: {e}"))?;
    let root = doc.root_element();
    let into_sitemaps = match root.tag_name().name() {
        "urlset" => false,
        "sitemapindex" => true,
        other => return Err(format!("not a sitemap (root element <{other}>)")),
    };
    let locs = root
        .children()
        .filter(|n| n.is_element())
        .filter_map(|entry| entry.children().find(|c| c.tag_name().name() == "loc"))
        .filter_map(|loc| loc.text())
        .map(|t| t.trim().to_string());
    let mut out = Sitemap::default();
    if into_sitemaps {
        out.sitemaps.extend(locs);
    } else {
        out.pages.extend(locs);
    }
    Ok(out)
}

/// `href`s of `<a>` elements, resolved against `page` (the URL actually fetched, so
/// relative links resolve the way a browser would) and normalized. Invalid ones are dropped.
pub fn extract_links(html: &str, page: &Url) -> Vec<Url> {
    let doc = scraper::Html::parse_document(html);
    let sel = scraper::Selector::parse("a[href]").expect("static selector");
    doc.select(&sel)
        .filter_map(|a| a.value().attr("href"))
        .filter_map(|href| normalize(Some(page), href).ok())
        .collect()
}

/// robots.txt rules for the `refdesk` agent (falling back to `*`), per RFC 9309.
#[derive(Debug)]
pub enum Robots {
    /// 4xx, or robots checking switched off: everything is allowed.
    AllowAll,
    /// 5xx or unreachable: nothing is allowed for this crawl.
    DisallowAll,
    Rules(texting_robots::Robot),
}

impl Robots {
    /// Parse a 2xx body. Unparseable files are treated as allow-all, like a missing file.
    pub fn parse(body: &[u8]) -> Self {
        texting_robots::Robot::new("refdesk", body).map_or(Self::AllowAll, Self::Rules)
    }

    pub fn allowed(&self, url: &Url) -> bool {
        match self {
            Self::AllowAll => true,
            Self::DisallowAll => false,
            Self::Rules(r) => r.allowed(url.as_str()),
        }
    }

    pub fn sitemaps(&self) -> &[String] {
        match self {
            Self::Rules(r) => &r.sitemaps,
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(raw: &str) -> String {
        normalize(None, raw).unwrap().to_string()
    }

    #[test]
    fn normalization_table() {
        let cases = [
            ("https://Docs.RS/tokio/#intro", "https://docs.rs/tokio/"),
            // The slash is kept: it decides how relative links resolve (doc.rust-lang.org/book/).
            ("https://docs.rs/tokio/", "https://docs.rs/tokio/"),
            ("https://docs.rs/tokio", "https://docs.rs/tokio"),
            ("https://docs.rs", "https://docs.rs/"),
            ("https://docs.rs/", "https://docs.rs/"),
            ("https://a.test:443/x", "https://a.test/x"),
            (
                "https://a.test/x?utm_source=x&v=2&fbclid=1&gclid=2&ref=hn",
                "https://a.test/x?v=2",
            ),
            ("https://a.test/x?utm_medium=a", "https://a.test/x"),
            ("https://a.test/x?b=2&a=1", "https://a.test/x?b=2&a=1"),
            ("https://a.test/a/../b/./c", "https://a.test/b/c"),
        ];
        for (raw, want) in cases {
            assert_eq!(n(raw), want, "{raw}");
            assert_eq!(n(&n(raw)), want, "idempotent: {raw}");
        }
    }

    #[test]
    fn normalization_resolves_relative_and_rejects_bad() {
        let base = Url::parse("https://a.test/guide/intro/").unwrap();
        let r = |s| normalize(Some(&base), s).map(|u| u.to_string());
        assert_eq!(r("next").unwrap(), "https://a.test/guide/intro/next");
        assert_eq!(r("../api#x").unwrap(), "https://a.test/guide/api");
        assert_eq!(r("/abs").unwrap(), "https://a.test/abs");
        for bad in [
            "mailto:x@a.test",
            "javascript:alert(1)",
            "ftp://a.test/",
            "https://u:p@a.test/",
        ] {
            assert!(r(bad).is_err(), "{bad}");
        }
        assert!(normalize(None, "not a url").is_err());
    }

    #[test]
    fn scope_is_host_and_path_prefix() {
        let s = Scope::new(&normalize(None, "https://docs.rs/tokio/").unwrap());
        let inside = |u: &str| s.contains(&Url::parse(u).unwrap());
        assert!(inside("https://docs.rs/tokio"));
        assert!(inside("https://docs.rs/tokio/sync"));
        assert!(inside("http://docs.rs/tokio/x"));
        assert!(!inside("https://docs.rs/tokio-util"));
        assert!(!inside("https://docs.rs/serde"));
        assert!(!inside("https://sub.docs.rs/tokio"));
        assert!(!inside("https://docs.rs:8443/tokio"));
        assert!(s.same_host(&Url::parse("https://docs.rs/sitemap.xml").unwrap()));

        let root = Scope::new(&normalize(None, "https://a.test").unwrap());
        assert!(root.contains(&Url::parse("https://a.test/anything").unwrap()));
        let file = Scope::new(&normalize(None, "https://a.test/docs/index.html").unwrap());
        assert!(file.contains(&Url::parse("https://a.test/docs/other").unwrap()));
        for dir in ["6.0", "6.0/", "v1.2.3", "5.x", "node.js/"] {
            let base = format!("https://a.test/en/{dir}");
            let s = Scope::new(&normalize(None, &base).unwrap());
            let page = format!("{}/ref", base.trim_end_matches('/'));
            assert!(s.contains(&Url::parse(&page).unwrap()), "{dir}");
            assert!(
                !s.contains(&Url::parse("https://a.test/en/4.2/ref").unwrap()),
                "{dir}"
            );
        }
    }

    #[test]
    fn sitemaps_and_indexes() {
        let set = r#"<?xml version="1.0"?><urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
            <url><loc> https://a.test/a </loc></url><url><loc>https://a.test/b</loc><lastmod>2024</lastmod></url></urlset>"#;
        assert_eq!(
            parse_sitemap(set).unwrap().pages,
            ["https://a.test/a", "https://a.test/b"]
        );
        let idx = r#"<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
            <sitemap><loc>https://a.test/s1.xml</loc></sitemap></sitemapindex>"#;
        assert_eq!(
            parse_sitemap(idx).unwrap().sitemaps,
            ["https://a.test/s1.xml"]
        );
        assert!(parse_sitemap("<html/>").is_err());
        assert!(parse_sitemap("not xml").is_err());
        // Any DTD is refused, so XXE and entity bombs never get parsed.
        let xxe = r#"<!DOCTYPE x [<!ENTITY e SYSTEM "file:///etc/passwd">]><urlset><url><loc>&e;</loc></url></urlset>"#;
        assert!(parse_sitemap(xxe).is_err());
    }

    #[test]
    fn links_are_resolved_and_normalized() {
        let page = Url::parse("https://a.test/docs/").unwrap();
        let html = r##"<a href="intro#top">x</a><a href="/api/">y</a><a href="mailto:a@b">z</a><a>no href</a>"##;
        let got: Vec<String> = extract_links(html, &page)
            .iter()
            .map(Url::to_string)
            .collect();
        assert_eq!(got, ["https://a.test/docs/intro", "https://a.test/api/"]);
    }

    #[test]
    fn robots_rules() {
        let r = Robots::parse(
            b"User-agent: *\nDisallow: /\n\nUser-agent: refdesk\nDisallow: /private\nAllow: /private/ok\nSitemap: https://a.test/s.xml",
        );
        let ok = |u: &str| r.allowed(&Url::parse(u).unwrap());
        assert!(ok("https://a.test/docs"), "refdesk group overrides *");
        assert!(!ok("https://a.test/private/x"));
        assert!(ok("https://a.test/private/ok/y"), "longest match wins");
        assert_eq!(r.sitemaps(), ["https://a.test/s.xml"]);
        assert!(!Robots::DisallowAll.allowed(&Url::parse("https://a.test/").unwrap()));
    }
}
