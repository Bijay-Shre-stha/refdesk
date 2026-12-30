//! The one guarded HTTP client (spec §16.1–16.3). Every fetch (pages, sitemaps, robots.txt)
//! goes through [`Fetcher`], so no code path can skip the SSRF, scope or size checks.

use std::error::Error as StdError;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use refdesk_core::{RefDeskError, config::Crawler};
use refdesk_discovery::{Robots, Scope, normalize};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect;
use url::{Host, Url};

/// Redirect hops allowed per request. The spec sets no config key for it (§14.4).
pub const MAX_REDIRECTS: usize = 5;
const USER_AGENT: &str = concat!("refdesk/", env!("CARGO_PKG_VERSION"));
const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);

/// Which addresses may be contacted. Only tests set `allow_loopback`, to reach a local
/// server; it is deliberately not reachable from config or CLI flags.
#[derive(Debug, Clone, Copy, Default)]
pub struct NetworkPolicy {
    pub allow_loopback: bool,
}

/// Public unicast only: no loopback, private, link-local (incl. cloud metadata
/// 169.254.169.254), CGNAT, multicast, broadcast, documentation or reserved ranges.
pub fn ip_allowed(ip: IpAddr, policy: NetworkPolicy) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_allowed(v4, policy),
        IpAddr::V6(v6) => v6_allowed(v6, policy),
    }
}

fn v4_allowed(ip: Ipv4Addr, policy: NetworkPolicy) -> bool {
    if ip.is_loopback() {
        return policy.allow_loopback;
    }
    let [a, b, c, _] = ip.octets();
    !(a == 0 // 0.0.0.0/8 "this network"
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || (a == 100 && (b & 0xc0) == 64) // 100.64.0.0/10 CGNAT
        || (a == 198 && (b & 0xfe) == 18) // 198.18.0.0/15 benchmarking
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF assignments
        || a >= 240) // 240.0.0.0/4 reserved
}

fn v6_allowed(ip: Ipv6Addr, policy: NetworkPolicy) -> bool {
    if ip.is_loopback() {
        return policy.allow_loopback;
    }
    // ::ffff:a.b.c.d (mapped) and ::a.b.c.d (deprecated compatible) reach the IPv4 host.
    if let Some(v4) = ip.to_ipv4() {
        return v4_allowed(v4, policy);
    }
    let s = ip.segments();
    // 64:ff9b::/96 (NAT64) and ::ffff:0:0/96 (SIIT) also reach the embedded IPv4 host.
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] || s[..6] == [0, 0, 0, 0, 0xffff, 0] {
        let [a, b] = s[6].to_be_bytes();
        let [c, d] = s[7].to_be_bytes();
        return v4_allowed(Ipv4Addr::new(a, b, c, d), policy);
    }
    !(ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || (s[0] & 0xffc0) == 0xfec0 // deprecated site-local
        || (s[0] == 0x2001 && s[1] == 0x0db8)) // documentation
}

/// Static URL check: http(s) only, and an IP-literal host must be allowed. IP literals
/// never reach the DNS resolver, so this is the only place they get checked. `url`
/// already parses tricks like `2130706433` and `0x7f.1` into `127.0.0.1`.
pub fn check_url(url: &Url, policy: NetworkPolicy) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("{url}: only http and https are supported"));
    }
    let ip = match url.host() {
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip),
        Some(Host::Domain(_)) => return Ok(()),
        None => return Err(format!("{url}: missing host")),
    };
    if ip_allowed(ip, policy) {
        Ok(())
    } else {
        Err(format!("{url}: blocked address {ip}"))
    }
}

/// Validate and normalize a URL for `refdesk add`: same normalization as crawled URLs
/// (so `/x` and `/x/` are one source) and the same literal-IP rules. No DNS lookup here
/// (`add` works offline); `localhost` names are always loopback (RFC 6761), so they're
/// refused up front. Every other hostname is checked by the resolver on each connection.
pub fn validate_source_url(raw: &str) -> Result<Url, RefDeskError> {
    let url = normalize(None, raw).map_err(RefDeskError::InvalidUrl)?;
    check_url(&url, NetworkPolicy::default()).map_err(RefDeskError::InvalidUrl)?;
    if let Some(Host::Domain(d)) = url.host()
        && let d = d.trim_end_matches('.') // "localhost." is the same name
        && (d == "localhost" || d.ends_with(".localhost"))
    {
        return Err(RefDeskError::InvalidUrl(format!(
            "{url}: loopback hosts cannot be indexed"
        )));
    }
    Ok(url)
}

/// Marker error so a blocked resolution is reported as such and never retried.
#[derive(Debug)]
struct Blocked(String);

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for Blocked {}

/// Resolves, then drops every disallowed address. reqwest connects only to what this
/// returns, so the checked IP is the connected IP (no DNS-rebinding gap), redirects included.
struct GuardedResolver(NetworkPolicy);

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = self.0;
        Box::pin(async move {
            let host = name.as_str();
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, 0))
                .await?
                .filter(|a| ip_allowed(a.ip(), policy))
                .collect();
            if addrs.is_empty() {
                return Err(Box::new(Blocked(format!(
                    "{host} resolves only to blocked addresses"
                ))) as _);
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

/// What a fetch expects back; anything else is skipped before the body is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Html,
    Xml,
    /// robots.txt: any content type.
    Any,
}

#[derive(Debug)]
pub struct Fetched {
    /// Final URL after redirects, as served (not normalized: relative links resolve against it).
    pub url: Url,
    pub status: u16,
    pub content_type: String,
    /// Read only for 2xx responses.
    pub body: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FetchError {
    /// SSRF guard, scope or redirect-limit rejection. Never retried.
    Blocked(String),
    /// Timeout or connection failure. Retried.
    Transient(String),
    /// Content type we don't index. Not a crawl failure.
    Unsupported(String),
    /// Anything else (oversized body, protocol errors). Not retried.
    Other(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blocked(m) | Self::Transient(m) | Self::Unsupported(m) | Self::Other(m) => {
                f.write_str(m)
            }
        }
    }
}

static ALLOW_ALL: Robots = Robots::AllowAll;

#[derive(Clone)]
pub struct Fetcher {
    client: reqwest::Client,
    policy: NetworkPolicy,
    max_bytes: u64,
    max_retries: u32,
    /// Shared with the redirect policy, so a hop into a disallowed path is never requested.
    robots: Arc<OnceLock<Robots>>,
}

impl Fetcher {
    /// Build the guarded client for one source's crawl. Redirects may not leave `scope`'s host
    /// and, once [`Fetcher::set_robots`] has run, may not enter a robots-disallowed path.
    pub fn new(cfg: &Crawler, scope: Scope, policy: NetworkPolicy) -> Result<Self, RefDeskError> {
        let timeout = Duration::from_secs(cfg.request_timeout_secs);
        let robots = Arc::new(OnceLock::<Robots>::new());
        let rules = robots.clone();
        let redirects = redirect::Policy::custom(move |attempt| {
            // `previous()` includes the original URL, so it holds hops + 1 entries.
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error(Blocked(format!("more than {MAX_REDIRECTS} redirects")));
            }
            let next = attempt.url();
            let verdict = check_url(next, policy).and_then(|()| {
                if !scope.same_host(next) {
                    Err(format!("redirect leaves the source scope: {next}"))
                } else if !rules.get().unwrap_or(&ALLOW_ALL).allowed(next) {
                    Err(format!("redirect target disallowed by robots.txt: {next}"))
                } else {
                    Ok(())
                }
            });
            match verdict {
                Ok(()) => attempt.follow(),
                Err(e) => attempt.error(Blocked(e)),
            }
        });
        let client = reqwest::Client::builder()
            .no_proxy() // a proxy would resolve DNS itself and bypass GuardedResolver
            .dns_resolver(Arc::new(GuardedResolver(policy)))
            .redirect(redirects)
            .timeout(timeout) // whole request: connect, headers and body
            .user_agent(USER_AGENT)
            .build()
            .map_err(|e| RefDeskError::CrawlFailed(format!("cannot build HTTP client: {e}")))?;
        Ok(Self {
            client,
            policy,
            max_bytes: cfg.max_response_bytes,
            max_retries: cfg.max_retries,
            robots,
        })
    }

    /// Install this crawl's robots.txt rules (once; later calls are ignored).
    pub fn set_robots(&self, rules: Robots) {
        let _ = self.robots.set(rules);
    }

    /// The installed rules; allow-all until [`Fetcher::set_robots`] runs.
    pub fn robots(&self) -> &Robots {
        self.robots.get().unwrap_or(&ALLOW_ALL)
    }

    /// GET with retries for transient failures (timeouts, connection errors, 429, 5xx),
    /// honoring `Retry-After` in seconds. Other 4xx come back as-is, unretried.
    pub async fn get(&self, url: &Url, kind: Kind) -> Result<Fetched, FetchError> {
        check_url(url, self.policy).map_err(FetchError::Blocked)?;
        let mut attempt = 0;
        loop {
            let (outcome, retry_after) = self.get_once(url, kind).await;
            let transient = match &outcome {
                Err(FetchError::Transient(_)) => true,
                Ok(f) => f.status == 429 || f.status >= 500,
                Err(_) => false,
            };
            if !transient || attempt >= self.max_retries {
                return outcome;
            }
            let backoff = Duration::from_millis(500 << attempt.min(6));
            tokio::time::sleep(retry_after.unwrap_or(backoff).min(MAX_RETRY_WAIT)).await;
            attempt += 1;
        }
    }

    async fn get_once(
        &self,
        url: &Url,
        kind: Kind,
    ) -> (Result<Fetched, FetchError>, Option<Duration>) {
        let mut resp = match self.client.get(url.clone()).send().await {
            Ok(r) => r,
            Err(e) => return (Err(classify(&e)), None),
        };
        let status = resp.status().as_u16();
        let final_url = resp.url().clone();
        if !resp.status().is_success() {
            let retry_after = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()?.trim().parse().ok())
                .map(Duration::from_secs);
            let f = Fetched {
                url: final_url,
                status,
                content_type: String::new(),
                body: Vec::new(),
            };
            return (Ok(f), retry_after);
        }
        let ctype = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let ok_type = match kind {
            Kind::Html => {
                ctype.starts_with("text/html") || ctype.starts_with("application/xhtml+xml")
            }
            Kind::Xml => ctype.contains("xml"),
            Kind::Any => true,
        };
        if !ok_type {
            let msg = format!("{final_url}: unsupported content type {ctype:?}");
            return (Err(FetchError::Unsupported(msg)), None);
        }
        if resp.content_length().is_some_and(|n| n > self.max_bytes) {
            return (Err(self.too_large(&final_url)), None);
        }
        // Count while streaming: Content-Length can be missing or wrong.
        let mut body = Vec::new();
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    if (body.len() + chunk.len()) as u64 > self.max_bytes {
                        return (Err(self.too_large(&final_url)), None);
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(e) => return (Err(classify(&e)), None),
            }
        }
        let f = Fetched {
            url: final_url,
            status,
            content_type: ctype,
            body,
        };
        (Ok(f), None)
    }

    fn too_large(&self, url: &Url) -> FetchError {
        FetchError::Other(format!(
            "{url}: response exceeds max_response_bytes ({})",
            self.max_bytes
        ))
    }
}

fn classify(e: &reqwest::Error) -> FetchError {
    // reqwest's own Display hides the cause, so walk the chain for the full message.
    let mut msg = e.to_string();
    let mut blocked = false;
    let mut src = e.source();
    while let Some(s) = src {
        blocked |= s.is::<Blocked>();
        msg = format!("{msg}: {s}");
        src = s.source();
    }
    if blocked {
        FetchError::Blocked(msg)
    } else if e.is_timeout() || e.is_connect() || e.is_body() || e.is_request() {
        // Includes a connection reset mid-body: worth another try.
        FetchError::Transient(msg)
    } else {
        FetchError::Other(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(u: &str) -> bool {
        check_url(&Url::parse(u).unwrap(), NetworkPolicy::default()).is_err()
    }

    #[test]
    fn blocked_literal_urls() {
        for u in [
            "http://127.0.0.1/",
            "http://127.1.2.3/",
            "http://2130706433/",
            "http://0x7f.1/",
            "http://0.0.0.0/",
            "http://10.0.0.1/",
            "http://172.16.5.4/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data/",
            "http://100.64.0.1/",
            "http://224.0.0.1/",
            "http://255.255.255.255/",
            "http://198.18.0.1/",
            "http://240.0.0.1/",
            "http://[::1]/",
            "http://[::]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:169.254.169.254]/",
            "http://[::ffff:10.0.0.1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[::ffff:0:7f00:1]/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[ff02::1]/",
            "http://[2001:db8::1]/",
            "ftp://example.com/",
        ] {
            assert!(blocked(u), "{u} must be blocked");
        }
        for u in [
            "https://93.184.216.34/",
            "https://[2606:4700::1111]/",
            "https://docs.rs/",
        ] {
            assert!(!blocked(u), "{u} must be allowed");
        }
    }

    #[test]
    fn allow_loopback_only_frees_loopback() {
        let p = NetworkPolicy {
            allow_loopback: true,
        };
        assert!(ip_allowed("127.0.0.1".parse().unwrap(), p));
        assert!(ip_allowed("::1".parse().unwrap(), p));
        assert!(!ip_allowed("10.0.0.1".parse().unwrap(), p));
        assert!(!ip_allowed("169.254.169.254".parse().unwrap(), p));
    }

    #[test]
    fn add_validation_normalizes_and_blocks() {
        // Normalized, but the trailing slash is kept (it decides how relative links resolve).
        assert_eq!(
            validate_source_url("https://A.test/x/#top")
                .unwrap()
                .as_str(),
            "https://a.test/x/"
        );
        for bad in [
            "http://127.0.0.1/",
            "http://[::ffff:127.0.0.1]/",
            "http://169.254.169.254/",
            "http://localhost/",
            "http://LOCALHOST:8080/",
            "http://api.localhost/",
            "http://localhost./",
            "file:///etc/passwd",
            "https://user:pw@a.test/",
            "not a url",
        ] {
            assert!(
                matches!(validate_source_url(bad), Err(RefDeskError::InvalidUrl(_))),
                "{bad}"
            );
        }
    }
}
