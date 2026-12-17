//! A docs.rs-style crate on a local server (never docs.rs in tests): rustdoc pages are titled by
//! item path, keep their declaration whole, rank the item page first, and the crawl stays in
//! the crate version's directory.

use refdesk_core::Config;
use refdesk_crawler::NetworkPolicy;
use refdesk_crawler::test_server::{Resp, serve};
use refdesk_indexer::{Mode, Store};
use refdesk_search::SearchService;

const LOCAL: NetworkPolicy = NetworkPolicy {
    allow_loopback: true,
};
const ROOT: &str = "/lockbox/1.2.0/lockbox";

/// A rustdoc page in the current markup: breadcrumbs + item name, sidebar, declaration, docs.
fn item(kind: &str, crumbs: &str, name: &str, decl: &str, docs: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html><head><meta name="generator" content="rustdoc">
        <title>{name} in {crumbs} - Rust</title></head><body class="rustdoc-page">
        <nav class="sidebar"><a href="all.html">All Items</a><a href="struct.Mutex.html">Mutex</a>
          <a href="struct.RwLock.html">RwLock</a></nav>
        <main><section id="main-content" class="content"><div class="main-heading">
          <div class="rustdoc-breadcrumbs"><a href="index.html">{crumbs}</a></div>
          <h1>{kind} <span>{name}</span>&nbsp;<button id="copy-path">Copy item path</button></h1>
          <span class="sub-heading"><a class="src" href="../src/lockbox/lib.rs.html">Source</a></span></div>
        <pre class="rust item-decl"><code>{decl}</code></pre>
        <div class="docblock">{docs}</div>
        <h2 id="synthetic-implementations">Auto Trait Implementations</h2>
        <div id="synthetic-implementations-list"><h3>impl Send for {name}</h3></div>
        </section></main></body></html>"#
    )
}

fn site(path: &str) -> Option<String> {
    let mutex_decl = "pub struct Mutex&lt;T: ?Sized&gt; { /* private fields */ }";
    Some(match path.strip_prefix(ROOT)? {
        "/index.html" => r#"<!DOCTYPE html><html><head><meta name="generator" content="rustdoc"></head><body>
            <main><section id="main-content"><div class="main-heading"><h1>Crate <span>lockbox</span></h1></div>
            <div class="docblock"><p>Synchronization primitives.</p></div>
            <ul><li><a href="struct.Mutex.html">Mutex</a></li><li><a href="struct.RwLock.html">RwLock</a></li>
            <li><a href="all.html">All items</a></li>
            <li><a href="/lockbox/1.1.0/lockbox/index.html">Older version</a></li>
            <li><a href="/src/lockbox/lib.rs.html">Source</a></li></ul>
            </section></main></body></html>"#
            .into(),
        "/struct.Mutex.html" => item(
            "Struct",
            "lockbox",
            "Mutex",
            mutex_decl,
            "<p>A mutual exclusion primitive for protecting shared data.</p>\
             <h2>Locking</h2><p>Call <code>lock</code> to acquire the mutex; the guard releases \
             the lock when dropped.</p><pre><code>let guard = m.lock();</code></pre>",
        ),
        "/struct.RwLock.html" => item(
            "Struct",
            "lockbox",
            "RwLock",
            "pub struct RwLock&lt;T&gt; { /* private fields */ }",
            "<p>A reader-writer lock. Unlike a Mutex, it allows many readers at once.</p>",
        ),
        "/all.html" => {
            "<html><body><main><h1>All items</h1><p>Mutex lock Mutex lock</p></main></body></html>"
                .into()
        }
        _ => return None,
    })
}

#[test]
fn rustdoc_crate_is_indexed_by_item_path() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(serve(|path, _| match path {
        "/robots.txt" => Resp::new(200, "text/plain", "User-Agent: *\nDisallow: /releases\n"),
        p => site(p).map_or_else(|| Resp::status(404), Resp::html),
    }));

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::default()
    };
    cfg.crawler.delay_between_requests_ms = 0;
    cfg.crawler.max_retries = 0;

    let store = Store::open(&cfg).unwrap();
    let base = format!("{}{ROOT}/index.html", server.base);
    let src = store.db.add_source("lockbox@1.2.0", &base).unwrap().id;
    store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();

    // Only the crate version's own pages: no all.html, other version or src/ page.
    let mut hits = server.hits();
    hits.sort();
    assert_eq!(
        hits,
        [
            format!("{ROOT}/index.html"),
            format!("{ROOT}/struct.Mutex.html"),
            format!("{ROOT}/struct.RwLock.html"),
            "/robots.txt".into(),
            "/sitemap.xml".into(), // 404 here; skipped for the real docs.rs host
        ]
    );

    let search = SearchService::open(&cfg).unwrap();
    let r = search.search("Mutex lock", None, None).unwrap();
    let top = &r.results[0];
    assert_eq!(
        top.title, "lockbox::Mutex",
        "item page first: {:?}",
        r.results
    );
    assert!(top.url.ends_with("/struct.Mutex.html"));

    // The heading path starts at the item path, and the declaration is one intact code block.
    let doc = search.get_document(&top.document_id, 0, None).unwrap();
    assert!(
        doc.content.starts_with(
            "# lockbox::Mutex\n\n```\npub struct Mutex<T: ?Sized> { /* private fields */ }\n```"
        ),
        "{}",
        doc.content
    );
    assert!(
        !doc.content.contains("impl Send"),
        "auto-trait impls are noise"
    );
    let chunk = search.get_chunk(&top.chunk_id).unwrap();
    assert_eq!(chunk.title, "lockbox::Mutex");
    assert!(
        chunk
            .heading
            .as_deref()
            .unwrap_or_default()
            .starts_with("lockbox::Mutex"),
        "heading path: {:?}",
        chunk.heading
    );
}
