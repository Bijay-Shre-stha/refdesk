//! End to end (spec §20.2): register a source, crawl a local site, index it, then read it
//! back through `SearchService` (what the CLI and MCP use) across refresh and remove.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use refdesk_core::{Config, RefDeskError};
use refdesk_crawler::NetworkPolicy;
use refdesk_crawler::test_server::{Resp, serve};
use refdesk_indexer::{Mode, Store};
use refdesk_search::SearchService;

const LOCAL: NetworkPolicy = NetworkPolicy {
    allow_loopback: true,
};

fn page(title: &str, body: &str) -> String {
    format!("<html><body><main><h1>{title}</h1>{body}</main></body></html>")
}

#[test]
fn crawl_index_search_refresh_remove() {
    // A local site: home links to two pages; the guide is long enough to page through.
    let pages: Arc<Mutex<HashMap<String, String>>> = Arc::default();
    let guide: String = (0..40)
        .map(|i| format!("<p>Step {i}: configure the café runtime 🦀 carefully.</p>"))
        .collect();
    {
        let mut p = pages.lock().unwrap();
        let links =
            r#"<p>Start here.</p><a href="/animals">animals</a> <a href="/guide">guide</a>"#;
        p.insert("/".into(), page("Home", links));
        p.insert(
            "/animals".into(),
            page("Animals", "<p>The zebra has stripes.</p>"),
        );
        p.insert("/guide".into(), page("Guide", &guide));
    }
    let rt = tokio::runtime::Runtime::new().unwrap();
    let shared = pages.clone();
    let server = rt.block_on(serve(move |path, _| {
        match shared.lock().unwrap().get(path) {
            Some(html) => Resp::html(html.clone()),
            None => Resp::status(404),
        }
    }));

    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::default()
    };
    cfg.crawler.delay_between_requests_ms = 0;
    cfg.crawler.max_retries = 0;

    // Register and index.
    let store = Store::open(&cfg).unwrap();
    let src = store
        .db
        .add_source("local", &format!("{}/", server.base))
        .unwrap()
        .id;
    store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();

    // Search, then fetch the hit as a chunk and as a document.
    let search = SearchService::open(&cfg).unwrap();
    let hit = search
        .search("zebra", None, None)
        .unwrap()
        .results
        .remove(0);
    assert_eq!(hit.title, "Animals");
    assert!(
        search
            .get_chunk(&hit.chunk_id)
            .unwrap()
            .content
            .contains("zebra has stripes")
    );

    // Page through the long document: pages rejoin to the whole text.
    let g = search
        .search("café runtime", None, None)
        .unwrap()
        .results
        .remove(0);
    let whole = search
        .get_document(&g.document_id, 0, Some(1_000_000))
        .unwrap();
    let (mut joined, mut offset) = (String::new(), 0);
    loop {
        let p = search
            .get_document(&g.document_id, offset, Some(100))
            .unwrap();
        joined += &p.content;
        match p.next_offset {
            Some(n) => offset = n,
            None => break,
        }
    }
    assert_eq!(joined, whole.content);
    assert!(whole.content.contains("🦀"));

    // Refresh picks up changed content; the open service sees it without reopening.
    pages.lock().unwrap().insert(
        "/animals".into(),
        page("Animals", "<p>The giraffe is tall.</p>"),
    );
    store.sync(&cfg, &src, Mode::Refresh, LOCAL).unwrap();
    assert_eq!(
        search.search("giraffe", None, None).unwrap().total_results,
        1
    );
    assert_eq!(search.search("zebra", None, None).unwrap().total_results, 0);

    // Remove: nothing from the source is searchable or retrievable any more.
    store.remove(&src).unwrap();
    assert_eq!(
        search.search("giraffe", None, None).unwrap().total_results,
        0
    );
    assert!(matches!(
        search.get_document(&g.document_id, 0, None),
        Err(RefDeskError::DocumentNotFound(_))
    ));
}
