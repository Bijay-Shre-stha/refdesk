//! MCP contract tests (spec §20.4): a real rmcp client talks to the server over an in-memory
//! pipe, so these check what an AI client actually sees on the wire.

use refdesk_core::{Document, DocumentChunk, SourceStatus, content_hash, stable_id};
use refdesk_indexer::{WriterLock, entry, open_or_create, open_writer};
use refdesk_storage::{OpStatus, SourceCommit};
use rmcp::model::{CallToolRequestParams, ClientConfig};
use rmcp::service::RunningService;
use rmcp::{ClientHandler, RoleClient};
use serde_json::{Value, json};

use super::*;

/// A page: title plus (heading, content) chunks.
type Page<'a> = (&'a str, &'a [(&'a str, &'a str)]);

struct Fixture {
    _dir: tempfile::TempDir,
    cfg: Config,
    src: String,
}

impl Fixture {
    /// A data dir with one registered source and nothing indexed yet.
    fn empty() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        let src = Db::open(&cfg.data_dir.join("metadata.db"), 5000)
            .unwrap()
            .add_source("Test Docs", "https://docs.test/")
            .unwrap()
            .id;
        Self {
            _dir: dir,
            cfg,
            src,
        }
    }

    fn new(pages: &[Page]) -> Self {
        let fx = Self::empty();
        fx.add(pages);
        fx
    }

    /// Write pages the way the indexer does: Tantivy commit, then SQLite (which bumps generation).
    fn add(&self, pages: &[Page]) {
        let db = Db::open(&self.cfg.data_dir.join("metadata.db"), 5000).unwrap();
        let index = open_or_create(&self.cfg.data_dir.join("index")).unwrap();
        let lock = WriterLock::acquire(&self.cfg.data_dir).unwrap();
        let mut writer = open_writer(&index, &lock).unwrap();
        let schema = index.schema();
        let op = db.start_operation("index", Some(&self.src)).unwrap();
        let mut upserts = Vec::new();
        for (title, chunks) in pages {
            let url = format!("https://docs.test/{}", title.replace(' ', "-"));
            let doc_id = stable_id("doc", &[&self.src, &url]);
            let chunks: Vec<DocumentChunk> = chunks
                .iter()
                .enumerate()
                .map(|(i, (h, c))| DocumentChunk {
                    id: stable_id("chk", &[&doc_id, &i.to_string()]),
                    document_id: doc_id.clone(),
                    source_id: self.src.clone(),
                    chunk_index: i as u32,
                    heading: (!h.is_empty()).then(|| h.to_string()),
                    content: c.to_string(),
                    word_count: c.split_whitespace().count() as u32,
                })
                .collect();
            for c in &chunks {
                writer.add_document(entry(&schema, &url, title, c)).unwrap();
            }
            let content = chunks
                .iter()
                .map(|c| c.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            let doc = Document {
                id: doc_id,
                source_id: self.src.clone(),
                url,
                title: title.to_string(),
                content_hash: content_hash(&content),
                content,
                indexed_at: None,
                updated_at: String::new(),
            };
            upserts.push((doc, chunks));
        }
        writer.commit().unwrap();
        db.commit_source(
            &op,
            &SourceCommit {
                source_id: &self.src,
                upserts: &upserts,
                deletes: &[],
                status: SourceStatus::Indexed,
            },
        )
        .unwrap();
        db.set_operation_status(&op, OpStatus::Completed, None)
            .unwrap();
    }
}

struct Client;

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::default()
    }
}

async fn connect(cfg: &Config) -> RunningService<RoleClient, Client> {
    let server = RefDeskServer::open(cfg.clone()).unwrap();
    let (s, c) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        if let Ok(running) = server.serve(s).await {
            let _ = running.waiting().await;
        }
    });
    Client.serve(c).await.unwrap()
}

/// Calls a tool: `Ok(json)` on success, `Err(message)` for a tool error.
async fn call(
    client: &RunningService<RoleClient, Client>,
    name: &'static str,
    args: Value,
) -> Result<Value, String> {
    let r = client
        .call_tool(
            CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone()),
        )
        .await
        .expect("a failure must be a tool error, not a protocol error");
    let text = || {
        r.content
            .first()
            .and_then(|c| c.as_text())
            .map(|t| t.text.clone())
            .unwrap_or_default()
    };
    if r.is_error == Some(true) {
        Err(text())
    } else {
        Ok(r.structured_content.clone().unwrap())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn exposes_exactly_the_five_read_only_tools() {
    let fx = Fixture::new(&[("Intro", &[("", "hello")])]);
    let client = connect(&fx.cfg).await;
    let info = client.peer_info().unwrap();
    assert_eq!(info.server_info.as_ref().unwrap().name, "refdesk");
    let tools = client.list_all_tools().await.unwrap();
    // Tools decode their own arguments, but clients still get the typed schema.
    let search = tools.iter().find(|t| t.name == "search_docs").unwrap();
    assert_eq!(search.input_schema["required"], json!(["query"]));
    assert!(search.input_schema["properties"]["limit"].is_object());
    for t in &tools {
        let hints = serde_json::to_value(&t.annotations).unwrap();
        assert_eq!(
            hints,
            json!({
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }),
            "{}",
            t.name
        );
    }
    let mut names: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    names.sort();
    assert_eq!(
        names,
        [
            "get_chunk",
            "get_document",
            "get_source_status",
            "list_sources",
            "search_docs"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn search_limits_are_enforced_server_side() {
    let long = "tokio ".repeat(1000);
    let big: Vec<(&str, &str)> = (0..6).map(|_| ("Runtime", long.as_str())).collect();
    let titles: Vec<String> = (0..30).map(|i| format!("Page {i}")).collect();
    let mut pages: Vec<Page> = titles
        .iter()
        .map(|t| (t.as_str(), &[("", "tokio runtime notes")][..]))
        .collect();
    pages.push(("Big", &big));
    let fx = Fixture::new(&pages);
    let client = connect(&fx.cfg).await;

    let r = call(&client, "search_docs", json!({"query": "tokio"}))
        .await
        .unwrap();
    assert_eq!(r["results"].as_array().unwrap().len(), 5, "default is 5");

    let r = call(
        &client,
        "search_docs",
        json!({"query": "tokio", "limit": 50}),
    )
    .await
    .unwrap();
    let results = r["results"].as_array().unwrap();
    assert_eq!(results.len(), 20, "limit is clamped to 20");
    assert_eq!(r["total_results"], 20);
    let mut per_doc = std::collections::HashMap::<&str, usize>::new();
    for h in results {
        *per_doc
            .entry(h["document_id"].as_str().unwrap())
            .or_default() += 1;
        assert!(!h["chunk_id"].as_str().unwrap().is_empty());
        let snippet = h["snippet"].as_str().unwrap();
        assert!(snippet.chars().count() <= 1200, "snippet over 1,200 chars");
        assert!(snippet.len() < long.len(), "never the full chunk");
    }
    assert!(per_doc.values().all(|&n| n <= 2), "at most 2 per document");
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_arguments_are_readable_tool_errors() {
    let fx = Fixture::new(&[("Intro", &[("", "hello world")])]);
    let client = connect(&fx.cfg).await;
    let doc = call(&client, "search_docs", json!({"query": "hello"}))
        .await
        .unwrap()["results"][0]["document_id"]
        .clone();

    let cases = [
        (
            "search_docs",
            json!({"query": "   "}),
            "query must not be empty",
        ),
        (
            "search_docs",
            json!({"query": "x", "limit": 0}),
            "limit must be at least 1",
        ),
        (
            "search_docs",
            json!({"query": "x", "limit": -3}),
            "limit must not be negative",
        ),
        (
            "get_document",
            json!({"document_id": doc, "offset": -1}),
            "offset must not be negative",
        ),
        (
            "get_document",
            json!({"document_id": doc, "max_chars": 0}),
            "max_chars must be at least 1",
        ),
        (
            "get_chunk",
            json!({"chunk_id": "chk_nope"}),
            "Chunk not found: chk_nope",
        ),
        (
            "get_document",
            json!({"document_id": "doc_nope"}),
            "Document not found: doc_nope",
        ),
        (
            "get_source_status",
            json!({"source_id": "src_nope"}),
            "Source not found: src_nope",
        ),
        // Wrong types and missing fields must also reach the model, not become protocol errors.
        ("search_docs", json!({"query": 5}), "invalid arguments"),
        ("search_docs", json!({}), "missing field `query`"),
        (
            "search_docs",
            json!({"query": "x", "limit": "3"}),
            "invalid arguments",
        ),
        (
            "search_docs",
            json!({"query": "x", "limit": 1.5}),
            "invalid arguments",
        ),
        ("get_chunk", json!({}), "missing field `chunk_id`"),
    ];
    for (tool, args, expected) in cases {
        let err = call(&client, tool, args).await.unwrap_err();
        assert!(err.contains(expected), "{tool}: {err:?} lacks {expected:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn get_chunk_returns_the_whole_stored_chunk() {
    let body = "tokio ".repeat(400); // well over the snippet cap
    let fx = Fixture::new(&[("Runtime", &[("Setup", body.as_str())])]);
    let client = connect(&fx.cfg).await;
    let hit = call(&client, "search_docs", json!({"query": "tokio"}))
        .await
        .unwrap()["results"][0]
        .clone();
    let chunk = call(&client, "get_chunk", json!({"chunk_id": hit["chunk_id"]}))
        .await
        .unwrap();
    assert_eq!(chunk["content"], body);
    assert_eq!(chunk["heading"], "Setup");
    assert_eq!(chunk["document_id"], hit["document_id"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn document_pages_rejoin_exactly_over_multibyte_text() {
    let text = "héllo 🦀 世界 ".repeat(50);
    let fx = Fixture::new(&[("Unicode", &[("", text.as_str())])]);
    let client = connect(&fx.cfg).await;
    let doc = call(&client, "search_docs", json!({"query": "héllo"}))
        .await
        .unwrap()["results"][0]["document_id"]
        .clone();

    let (mut joined, mut offset) = (String::new(), 0);
    loop {
        let p = call(
            &client,
            "get_document",
            json!({"document_id": doc, "offset": offset, "max_chars": 7}),
        )
        .await
        .unwrap();
        assert_eq!(p["offset"], offset);
        joined += p["content"].as_str().unwrap();
        match p["next_offset"].as_u64() {
            Some(next) => {
                assert_eq!(p["truncated"], true);
                assert_eq!(next, offset + p["returned_chars"].as_u64().unwrap());
                offset = next;
            }
            None => {
                assert_eq!(p["truncated"], false);
                break;
            }
        }
    }
    assert_eq!(joined, text);
}

#[tokio::test(flavor = "multi_thread")]
async fn document_page_defaults_to_8000_chars() {
    let text = "wombat ".repeat(2000); // 14,000 chars
    let fx = Fixture::new(&[("Long", &[("", text.as_str())])]);
    let client = connect(&fx.cfg).await;
    let doc = call(&client, "search_docs", json!({"query": "wombat"}))
        .await
        .unwrap()["results"][0]["document_id"]
        .clone();
    let p = call(&client, "get_document", json!({"document_id": doc}))
        .await
        .unwrap();
    assert_eq!(p["returned_chars"], 8000);
    assert_eq!(p["truncated"], true);
    assert_eq!(p["next_offset"], 8000);
}

#[tokio::test(flavor = "multi_thread")]
async fn sources_and_status() {
    let fx = Fixture::new(&[("A", &[("", "one"), ("", "two")]), ("B", &[("", "three")])]);
    let client = connect(&fx.cfg).await;

    let list = call(&client, "list_sources", json!({})).await.unwrap();
    assert_eq!(list["total"], 1);
    assert_eq!(list["sources"][0]["id"], fx.src);
    assert_eq!(list["sources"][0]["name"], "Test Docs");
    assert_eq!(list["sources"][0]["status"], "indexed");
    assert_eq!(list["sources"][0]["imported_at"], Value::Null); // present, and null for a crawl

    let st = call(&client, "get_source_status", json!({"source_id": fx.src}))
        .await
        .unwrap();
    assert_eq!(st["document_count"], 2);
    assert_eq!(st["chunk_count"], 3);
    assert_eq!(st["last_crawl"], Value::Null);
    assert!(st.as_object().unwrap().contains_key("imported_at"));
    assert_eq!(st["imported_at"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn starts_before_indexing_and_sees_later_generations() {
    let fx = Fixture::empty();
    let client = connect(&fx.cfg).await;

    // Nothing indexed: sources still list, search explains what to do.
    let list = call(&client, "list_sources", json!({})).await.unwrap();
    assert_eq!(list["sources"][0]["status"], "pending");
    let err = call(&client, "search_docs", json!({"query": "zebra"}))
        .await
        .unwrap_err();
    assert!(err.contains("refdesk index"), "{err}");

    // The CLI indexes while the server runs; no restart needed.
    fx.add(&[("First", &[("", "original text")])]);
    let r = call(&client, "search_docs", json!({"query": "zebra"}))
        .await
        .unwrap();
    assert_eq!(r["total_results"], 0);

    fx.add(&[("Second", &[("", "a zebra appears")])]);
    let r = call(&client, "search_docs", json!({"query": "zebra"}))
        .await
        .unwrap();
    assert_eq!(r["total_results"], 1);
}
