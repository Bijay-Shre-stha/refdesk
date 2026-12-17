//! Offline packs end to end (phase 9): what an agent reads after `pack import` on another
//! machine matches the original, and an import while a reader is open is never torn.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use refdesk_core::Config;
use refdesk_crawler::NetworkPolicy;
use refdesk_crawler::test_server::{Resp, serve};
use refdesk_indexer::{Mode, Store, pack};
use refdesk_search::SearchService;

const QUERIES: &[&str] = &["zebra", "runtime", "start here", "stripes giraffe"];

fn config(dir: &tempfile::TempDir) -> Config {
    let mut cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::default()
    };
    cfg.crawler.delay_between_requests_ms = 0;
    cfg.crawler.max_retries = 0;
    cfg
}

/// Every query's results, plus every hit's full document, as JSON for comparison.
fn answers(search: &SearchService) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    for q in QUERIES {
        let r = search.search(q, None, None).unwrap();
        for hit in &r.results {
            let doc = search.get_document(&hit.document_id, 0, None).unwrap();
            out.push(serde_json::to_value(&doc).unwrap());
        }
        out.push(serde_json::to_value(&r).unwrap());
    }
    out
}

#[test]
fn imported_pack_answers_like_the_original_and_never_tears() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(serve(|path, _| match path {
        "/" => Resp::html(
            r#"<main><h1>Home</h1><p>Start here.</p><a href="/animals">a</a> <a href="/guide">g</a></main>"#
                ,
        ),
        "/animals" => Resp::html("<main><h1>Animals</h1><p>The zebra has stripes.</p></main>"),
        "/guide" => Resp::html(
            format!("<main><h1>Guide</h1>{}</main>", "<p>Configure the runtime.</p>".repeat(30)),
        ),
        _ => Resp::status(404),
    }));

    // Machine A: crawl, index, export.
    let a = tempfile::tempdir().unwrap();
    let cfg_a = config(&a);
    let src = {
        let store = Store::open(&cfg_a).unwrap();
        let src = store
            .db
            .add_source("local", &format!("{}/", server.base))
            .unwrap()
            .id;
        let local = NetworkPolicy {
            allow_loopback: true,
        };
        store.sync(&cfg_a, &src, Mode::Index, local).unwrap();
        src
    };
    let file = a.path().join("local.rdpack");
    pack::export(&cfg_a, &src, &file).unwrap();
    drop(rt); // machine B has no network: the site is gone before the import

    // Machine B: a reader is already open (as `serve` would be) when the import lands.
    let b = tempfile::tempdir().unwrap();
    let cfg_b = config(&b);
    let store_b = Store::open(&cfg_b).unwrap();
    let search_b = SearchService::open(&cfg_b).unwrap();
    assert_eq!(
        search_b.search("zebra", None, None).unwrap().total_results,
        0
    );

    // A second reader polls throughout: every hit it sees must already be retrievable.
    let done = Arc::new(AtomicBool::new(false));
    let poller = {
        let (cfg, done) = (cfg_b.clone(), done.clone());
        std::thread::spawn(move || {
            let search = SearchService::open(&cfg).unwrap();
            let mut reads = 0;
            while !done.load(Ordering::SeqCst) {
                for hit in search.search("runtime", None, None).unwrap().results {
                    search
                        .get_chunk(&hit.chunk_id)
                        .expect("search hit without its chunk");
                    search
                        .get_document(&hit.document_id, 0, None)
                        .expect("search hit without its document");
                }
                reads += 1;
            }
            reads
        })
    };
    let p = pack::read(&file, &cfg_b.storage).unwrap();
    store_b.import(p, None, false).unwrap();
    done.store(true, Ordering::SeqCst);
    assert!(poller.join().unwrap() > 0);

    // The reader that was open before the import sees it, and answers like machine A.
    let search_a = SearchService::open(&cfg_a).unwrap();
    assert_eq!(answers(&search_b), answers(&search_a));
    assert!(search_b.search("zebra", None, None).unwrap().total_results > 0);
}
