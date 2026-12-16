use std::time::Instant;

use refdesk_core::{Document, DocumentChunk, SourceStatus, content_hash, stable_id};
use refdesk_indexer::{WriterLock, entry, open_or_create, open_writer};
use refdesk_storage::{OpStatus, SourceCommit};

use super::*;

/// A page: title plus (heading, content) chunks.
type Page<'a> = (&'a str, &'a [(&'a str, &'a str)]);

struct Fixture {
    _dir: tempfile::TempDir,
    cfg: Config,
    src: String,
}

impl Fixture {
    fn new(pages: &[Page]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        let db = Db::open(&cfg.data_dir.join("metadata.db"), 5000).unwrap();
        let src = db.add_source("t", "https://docs.test/").unwrap().id;
        let fx = Self {
            _dir: dir,
            cfg,
            src,
        };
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
            let content: String = chunks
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

    fn service(&self) -> SearchService {
        SearchService::open(&self.cfg).unwrap()
    }
}

#[test]
fn relevance_sanity() {
    let fx = Fixture::new(&[
        (
            "Authentication",
            &[(
                "Tokens",
                "Send a bearer token with every request to authenticate.",
            )],
        ),
        (
            "Async runtime",
            &[(
                "Spawning tasks",
                "The runtime schedules futures on a thread pool.",
            )],
        ),
        (
            "Configuration",
            &[(
                "Files",
                "Settings live in a TOML file. Authentication is covered elsewhere.",
            )],
        ),
        (
            "Errors",
            &[(
                "Handling failures",
                "Return typed errors and propagate them with ?.",
            )],
        ),
    ]);
    let s = fx.service();
    let top = |q| s.search(q, None, None).unwrap().results[0].title.clone();
    // The title match beats a passing body mention in "Configuration".
    assert_eq!(top("authentication"), "Authentication");
    assert_eq!(top("thread pool futures"), "Async runtime");
    assert_eq!(top("spawning"), "Async runtime");
    assert_eq!(top("typed errors"), "Errors");
    assert_eq!(top("TOML settings"), "Configuration");
    // Natural-language text with query-syntax characters must not fail.
    assert!(
        s.search("how do I: authenticate (tokens)?", None, None)
            .is_ok()
    );
}

#[test]
fn limits_default_max_and_per_document() {
    // 15 pages of 3 chunks each, every chunk matching "widget".
    let titles: Vec<String> = (0..15).map(|i| format!("Page {i}")).collect();
    let chunks = [
        ("A", "widget one"),
        ("B", "widget two"),
        ("C", "widget three"),
    ];
    let pages: Vec<Page> = titles.iter().map(|t| (t.as_str(), &chunks[..])).collect();
    let fx = Fixture::new(&pages);
    let s = fx.service();

    assert_eq!(s.search("widget", None, None).unwrap().total_results, 5);
    let big = s.search("widget", None, Some(50)).unwrap();
    assert_eq!(big.results.len(), 20);
    let mut per_doc: HashMap<&str, usize> = HashMap::new();
    for r in &big.results {
        *per_doc.entry(&r.document_id).or_default() += 1;
        assert!(!r.chunk_id.is_empty() && !r.document_id.is_empty());
    }
    assert!(per_doc.values().all(|&n| n <= 2), "{per_doc:?}");

    assert!(matches!(
        s.search("widget", None, Some(0)),
        Err(RefDeskError::InvalidInput(_))
    ));
    assert!(matches!(
        s.search("   ", None, None),
        Err(RefDeskError::InvalidInput(_))
    ));
}

#[test]
fn snippets_are_capped_and_chunks_are_whole() {
    let long = format!("{} needle {}", "é word ".repeat(400), "日本 ".repeat(400));
    let fx = Fixture::new(&[("Long", &[("", long.as_str())])]);
    let s = fx.service();
    let r = s.search("needle", None, None).unwrap();
    let hit = &r.results[0];
    assert!(hit.snippet.chars().count() <= 1200);
    assert!(
        hit.snippet.contains("needle"),
        "snippet should center on the match"
    );
    assert_eq!(s.get_chunk(&hit.chunk_id).unwrap().content, long);
    assert!(matches!(
        s.get_chunk("chk_missing"),
        Err(RefDeskError::ChunkNotFound(_))
    ));
}

#[test]
fn source_filter() {
    let fx = Fixture::new(&[("Alpha", &[("", "shared term")])]);
    let s = fx.service();
    assert_eq!(
        s.search("shared", Some(&fx.src), None)
            .unwrap()
            .total_results,
        1
    );
    assert_eq!(
        s.search("shared", Some("src_other"), None)
            .unwrap()
            .total_results,
        0
    );
}

#[test]
fn document_paging_over_multibyte_text() {
    // Emoji and CJK straddle the page boundaries.
    let body = "ab😀日本語🎉c".repeat(50);
    let fx = Fixture::new(&[("Unicode", &[("", body.as_str())])]);
    let s = fx.service();
    let id = s.search("Unicode", None, None).unwrap().results[0]
        .document_id
        .clone();

    let mut joined = String::new();
    let mut offset = 0;
    loop {
        let p = s.get_document(&id, offset, Some(7)).unwrap();
        assert_eq!(p.offset, offset);
        assert_eq!(p.content.chars().count(), p.returned_chars);
        joined.push_str(&p.content);
        match p.next_offset {
            Some(n) => {
                assert!(p.truncated);
                assert_eq!(n, offset + p.returned_chars);
                offset = n;
            }
            None => {
                assert!(!p.truncated);
                break;
            }
        }
    }
    assert_eq!(joined, body);

    let total = body.chars().count();
    let past = s.get_document(&id, total + 5, None).unwrap();
    assert_eq!(
        (past.content.as_str(), past.truncated, past.next_offset),
        ("", false, None)
    );
    let whole = s.get_document(&id, 0, None).unwrap();
    assert_eq!((whole.returned_chars, whole.truncated), (total, false));

    assert!(matches!(
        s.get_document(&id, 0, Some(0)),
        Err(RefDeskError::InvalidInput(_))
    ));
    assert!(matches!(
        s.get_document("doc_missing", 0, None),
        Err(RefDeskError::DocumentNotFound(_))
    ));
}

#[test]
fn sees_new_content_after_a_generation_bump() {
    let fx = Fixture::new(&[("First", &[("", "original text")])]);
    let s = fx.service();
    assert_eq!(s.search("zebra", None, None).unwrap().total_results, 0);
    // Another writer commits; the open service must pick it up without reopening.
    fx.add(&[("Second", &[("", "a zebra appears")])]);
    assert_eq!(s.search("zebra", None, None).unwrap().total_results, 1);
}

#[test]
fn search_is_fast_on_a_modest_index() {
    let titles: Vec<String> = (0..200).map(|i| format!("Doc {i}")).collect();
    let bodies: Vec<String> = (0..200)
        .map(|i| format!("topic{i} lorem ipsum dolor sit amet runtime tokio async {i}"))
        .collect();
    let chunks: Vec<[(&str, &str); 1]> = bodies.iter().map(|b| [("", b.as_str())]).collect();
    let pages: Vec<Page> = titles
        .iter()
        .zip(&chunks)
        .map(|(t, c)| (t.as_str(), &c[..]))
        .collect();
    let fx = Fixture::new(&pages);
    let s = fx.service();
    s.search("warmup", None, None).unwrap();
    let t = Instant::now();
    s.search("tokio async runtime", None, Some(20)).unwrap();
    let ms = t.elapsed().as_millis();
    assert!(ms < 100, "search took {ms} ms");
}

#[test]
fn char_slice_never_splits_chars() {
    assert_eq!(char_slice("a😀b", 1, 1), ("😀", 1));
    assert_eq!(char_slice("a😀b", 1, 10), ("😀b", 2));
    assert_eq!(char_slice("abc", 3, 2), ("", 0));
    assert_eq!(char_slice("abc", 9, 2), ("", 0));
}

#[test]
fn a_dead_writers_journal_entry_requires_recovery() {
    let fx = Fixture::new(&[("Alpha", &[("", "shared term")])]);
    let db = Db::open(&fx.cfg.data_dir.join("metadata.db"), 5000).unwrap();
    db.start_operation("refresh", Some(&fx.src)).unwrap(); // never finished, no lock holder
    let s = fx.service();
    assert!(matches!(
        s.search("shared", None, None),
        Err(RefDeskError::RecoveryRequired)
    ));
    // The same entry while a writer holds the lock is just an index run in progress.
    let _lock = WriterLock::acquire(&fx.cfg.data_dir).unwrap();
    assert_eq!(s.search("shared", None, None).unwrap().total_results, 1);
}

#[test]
fn chunks_committed_to_tantivy_but_not_sqlite_are_not_served() {
    let fx = Fixture::new(&[("Alpha", &[("", "shared term")])]);
    // A writer mid-operation: Tantivy committed, SQLite not yet.
    let lock = WriterLock::acquire(&fx.cfg.data_dir).unwrap();
    let db = Db::open(&fx.cfg.data_dir.join("metadata.db"), 5000).unwrap();
    db.start_operation("refresh", Some(&fx.src)).unwrap();
    let index = open_or_create(&fx.cfg.data_dir.join("index")).unwrap();
    let mut writer = open_writer(&index, &lock).unwrap();
    let ghost = DocumentChunk {
        id: "chk_ghost".into(),
        document_id: "doc_ghost".into(),
        source_id: fx.src.clone(),
        chunk_index: 0,
        heading: None,
        content: "ghost shared".into(),
        word_count: 2,
    };
    writer
        .add_document(entry(
            &index.schema(),
            "https://docs.test/g",
            "Ghost",
            &ghost,
        ))
        .unwrap();
    writer.commit().unwrap();

    let s = fx.service(); // opens the newest Tantivy commit, ghost included
    assert_eq!(s.search("ghost", None, None).unwrap().total_results, 0);
    let r = s.search("shared", None, None).unwrap();
    assert_eq!(r.total_results, 1);
    assert_eq!(r.results[0].title, "Alpha");
}
