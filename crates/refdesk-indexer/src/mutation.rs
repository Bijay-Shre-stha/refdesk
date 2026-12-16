//! `index`, `refresh`, `remove`, recovery and repair (spec §6.5, §12.3–12.5).
//!
//! Every mutation follows one sequence: writer lock → recover → journal → slow work with no
//! transaction open → Tantivy commit (`index_committed`) → one SQLite transaction with the
//! generation bump (`metadata_committed`) → `completed`. SQLite is canonical: recovery always
//! rebuilds Tantivy from it. Each step is its own method so tests can "crash" between them.

use std::collections::HashSet;

use refdesk_chunker::chunk;
use refdesk_core::config::Chunking;
use refdesk_core::{
    Config, CrawlStats, CrawlStatus, Document, DocumentChunk, RefDeskError, Result, SourceStatus,
    stable_id,
};
use refdesk_crawler::{CrawlEvent, FetchedPage, NetworkPolicy, crawl};
use refdesk_storage::{Db, IndexRow, OpStatus, SourceCommit};
use tantivy::schema::Schema;
use tantivy::{Index, TantivyDocument, Term};
use url::Url;

use crate::{WriterLock, open_or_create, open_writer, unavailable};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Re-index every crawled document.
    Index,
    /// Skip documents whose `content_hash` is unchanged.
    Refresh,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Index => "index",
            Self::Refresh => "refresh",
        }
    }
}

/// What one index/refresh did, for the CLI summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub stats: CrawlStats,
    pub status: SourceStatus,
    pub changed: usize,
    pub unchanged: usize,
    pub deleted: usize,
    pub chunks: usize,
    pub generation: u64,
}

/// Prepared changes for one source: built with no transaction open, applied in two commits.
#[derive(Debug)]
struct Plan {
    op: String,
    source_id: String,
    upserts: Vec<(Document, Vec<DocumentChunk>)>,
    deletes: Vec<String>,
    unchanged: usize,
    status: SourceStatus,
    stats: CrawlStats,
}

/// Both stores, opened under the writer lock. Dropping it releases the lock.
pub struct Store {
    pub db: Db,
    pub index: Index,
    lock: WriterLock,
}

impl Store {
    /// Take the writer lock, open SQLite and Tantivy, and recover interrupted operations.
    pub fn open(cfg: &Config) -> Result<Self> {
        let lock = WriterLock::acquire(&cfg.data_dir)?;
        let db = Db::open(
            &cfg.data_dir.join("metadata.db"),
            cfg.storage.sqlite_busy_timeout_ms,
        )?;
        let index = open_or_create(&cfg.data_dir.join("index"))?;
        let store = Self { db, index, lock };
        store.recover()?;
        Ok(store)
    }

    /// `index` / `refresh` end to end.
    pub fn sync(
        &self,
        cfg: &Config,
        source_id: &str,
        mode: Mode,
        policy: NetworkPolicy,
    ) -> Result<Report> {
        let plan = self.prepare(cfg, source_id, mode, policy)?;
        let generation = self
            .apply_index(&plan)
            .and_then(|()| self.apply_metadata(&plan))
            .and_then(|g| {
                self.db
                    .set_operation_status(&plan.op, OpStatus::Completed, None)?;
                Ok(g)
            })
            .inspect_err(|_| self.recover_after_error())?;
        tracing::info!(generation, "Index commit completed");
        Ok(Report {
            stats: plan.stats,
            status: plan.status,
            changed: plan.upserts.len(),
            unchanged: plan.unchanged,
            deleted: plan.deletes.len(),
            chunks: plan.upserts.iter().map(|(_, c)| c.len()).sum(),
            generation,
        })
    }

    /// Journal the op, crawl, extract and chunk, then decide what changes. Writes only the
    /// journal row and crawl-run bookkeeping; no transaction spans the network I/O.
    fn prepare(
        &self,
        cfg: &Config,
        source_id: &str,
        mode: Mode,
        policy: NetworkPolicy,
    ) -> Result<Plan> {
        let source = self.db.get_source(source_id)?;
        let base = Url::parse(&source.base_url)
            .map_err(|e| RefDeskError::InvalidUrl(format!("{}: {e}", source.base_url)))?;
        let op = self.db.start_operation(mode.as_str(), Some(source_id))?;
        // Any failure from here on closes the op: nothing has reached either store yet.
        self.plan(cfg, &base, source_id, mode, policy, op.clone())
            .inspect_err(|e| {
                let _ = self
                    .db
                    .set_operation_status(&op, OpStatus::Failed, Some(&e.to_string()));
            })
    }

    fn plan(
        &self,
        cfg: &Config,
        base: &Url,
        source_id: &str,
        mode: Mode,
        policy: NetworkPolicy,
        op: String,
    ) -> Result<Plan> {
        tracing::info!(source = source_id, "Starting crawl");
        let run = self.db.start_crawl_run(source_id)?;
        let mut pages = Vec::new();
        let mut gone = HashSet::new();
        // Multi-thread: fetches keep moving while the sink extracts pages and writes errors.
        let crawled = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(RefDeskError::from)
            .and_then(|rt| {
                rt.block_on(crawl(&cfg.crawler, base, policy, |event| match event {
                    CrawlEvent::Page(p) => {
                        pages.push(build_document(source_id, &p, &cfg.chunking));
                        Ok(())
                    }
                    CrawlEvent::Error {
                        url,
                        message,
                        gone: g,
                    } => {
                        if g {
                            gone.insert(stable_id("doc", &[source_id, &url]));
                        }
                        self.db.record_crawl_error(&run, &url, &message)
                    }
                }))
            });
        // Never leave the run `running`; the caller closes the op on error.
        let stats = crawled.inspect_err(|_| {
            let _ = self.db.finish_crawl_run(&run, &CrawlStats::default());
        })?;
        self.db.finish_crawl_run(&run, &stats)?;
        tracing::info!(count = stats.discovered, "Discovered pages");
        tracing::info!(documents = pages.len(), "Extraction completed");
        tracing::info!(
            chunks = pages.iter().map(|(_, c)| c.len()).sum::<usize>(),
            "Chunking completed"
        );

        let existing = self.db.document_hashes(source_id)?;
        // Hitting `max_pages` means some pages were never seen: not a clean crawl (§12.4).
        let clean = stats.status() == CrawlStatus::Completed
            && stats.discovered < u64::from(cfg.crawler.max_pages);
        let seen: HashSet<&str> = pages.iter().map(|(d, _)| d.id.as_str()).collect();
        let mut deletes: Vec<String> = existing
            .keys()
            .filter(|id| !seen.contains(id.as_str()) && (clean || gone.contains(*id)))
            .cloned()
            .collect();
        deletes.sort();
        let total = pages.len();
        let upserts: Vec<_> = pages
            .into_iter()
            .filter(|(d, _)| mode == Mode::Index || existing.get(&d.id) != Some(&d.content_hash))
            .collect();
        let status = if clean {
            SourceStatus::Indexed
        } else if stats.processed > 0 || !existing.is_empty() {
            SourceStatus::PartiallyIndexed
        } else {
            SourceStatus::Failed
        };
        Ok(Plan {
            op,
            source_id: source_id.to_string(),
            unchanged: total - upserts.len(),
            upserts,
            deletes,
            status,
            stats,
        })
    }

    /// Replace changed documents' entries and drop stale ones, then commit Tantivy.
    fn apply_index(&self, plan: &Plan) -> Result<()> {
        if !plan.upserts.is_empty() || !plan.deletes.is_empty() {
            let schema = self.index.schema();
            let doc_field = field(&schema, "document_id");
            let mut w = open_writer(&self.index, &self.lock)?;
            let changed = plan.upserts.iter().map(|(d, _)| &d.id);
            for id in changed.chain(&plan.deletes) {
                w.delete_term(Term::from_field_text(doc_field, id));
            }
            for (d, chunks) in &plan.upserts {
                for c in chunks {
                    w.add_document(entry(&schema, &d.url, &d.title, c))
                        .map_err(unavailable)?;
                }
            }
            w.commit().map_err(unavailable)?;
        }
        self.db
            .set_operation_status(&plan.op, OpStatus::IndexCommitted, None)
    }

    /// The single SQLite transaction: data, source status, generation bump, op status.
    fn apply_metadata(&self, plan: &Plan) -> Result<u64> {
        self.db.commit_source(
            &plan.op,
            &SourceCommit {
                source_id: &plan.source_id,
                upserts: &plan.upserts,
                deletes: &plan.deletes,
                status: plan.status,
            },
        )
    }

    /// `remove`: drop the source from Tantivy, then delete it (cascading) from SQLite.
    pub fn remove(&self, source_id: &str) -> Result<u64> {
        self.db.get_source(source_id)?;
        let op = self.db.start_operation("remove", Some(source_id))?;
        let result = (|| {
            let mut w = open_writer(&self.index, &self.lock)?;
            w.delete_term(source_term(&self.index, source_id));
            w.commit().map_err(unavailable)?;
            self.db
                .set_operation_status(&op, OpStatus::IndexCommitted, None)?;
            let generation = self.db.commit_remove(&op, source_id)?;
            self.db
                .set_operation_status(&op, OpStatus::Completed, None)?;
            Ok(generation)
        })();
        result.inspect_err(|_| self.recover_after_error())
    }

    /// Finish every op that never reached `completed`/`failed` by rebuilding its Tantivy
    /// scope from SQLite (§6.5). An op whose SQLite commit landed becomes `completed`; any
    /// other becomes `failed`, which means the old content was kept (re-run the command).
    pub fn recover(&self) -> Result<()> {
        for op in self.db.incomplete_operations()? {
            tracing::warn!(
                op = %op.id, operation = %op.operation_type, status = %op.status,
                "recovering an interrupted operation"
            );
            if let Err(e) = self.rebuild(op.source_id.as_deref()) {
                tracing::error!("index rebuild failed: {e}");
                return Err(RefDeskError::RecoveryRequired);
            }
            let (status, outcome) = if op.status == OpStatus::MetadataCommitted.as_str() {
                (OpStatus::Completed, "its changes were kept")
            } else {
                (OpStatus::Failed, "the previous content was kept; re-run it")
            };
            self.db
                .commit_rebuild(&op.id, status, Some("recovered after interruption"))?;
            tracing::warn!(
                "recovered interrupted `{}` ({}): {outcome}",
                op.operation_type,
                op.source_id.as_deref().unwrap_or("all sources")
            );
        }
        Ok(())
    }

    /// `doctor --repair`: rebuild the whole Tantivy index from SQLite, journaled.
    pub fn repair(&self) -> Result<u64> {
        let op = self.db.start_operation("repair", None)?;
        self.rebuild(None)
            .inspect_err(|_| self.recover_after_error())?;
        self.db
            .set_operation_status(&op, OpStatus::IndexCommitted, None)?;
        let generation = self
            .db
            .commit_rebuild(&op, OpStatus::MetadataCommitted, None)?;
        self.db
            .set_operation_status(&op, OpStatus::Completed, None)?;
        Ok(generation)
    }

    /// Replace a scope's Tantivy entries (one source, or everything) with SQLite's chunks.
    fn rebuild(&self, source_id: Option<&str>) -> Result<()> {
        let rows = self.db.index_rows(source_id)?;
        let schema = self.index.schema();
        let mut w = open_writer(&self.index, &self.lock)?;
        match source_id {
            Some(s) => {
                w.delete_term(source_term(&self.index, s));
            }
            None => {
                w.delete_all_documents().map_err(unavailable)?;
            }
        }
        for IndexRow { url, title, chunk } in &rows {
            w.add_document(entry(&schema, url, title, chunk))
                .map_err(unavailable)?;
        }
        w.commit().map_err(unavailable)?;
        Ok(())
    }

    /// Best effort after a failed step: reconcile now so `serve` never sees a half-applied
    /// mutation. If this fails too, the next writer (or `doctor`) retries.
    fn recover_after_error(&self) {
        if let Err(e) = self.recover() {
            tracing::error!("recovery after a failed operation also failed: {e}");
        }
    }
}

/// Extract and chunk one page into a document with stable IDs.
fn build_document(
    source_id: &str,
    page: &FetchedPage,
    cfg: &Chunking,
) -> (Document, Vec<DocumentChunk>) {
    let e = refdesk_extractor::extract(&page.html);
    let url = page.url.as_str();
    let id = stable_id("doc", &[source_id, url]);
    let chunks = chunk(&e.markdown, cfg)
        .into_iter()
        .map(|c| DocumentChunk {
            id: stable_id("chk", &[&id, &c.chunk_index.to_string()]),
            document_id: id.clone(),
            source_id: source_id.to_string(),
            chunk_index: c.chunk_index,
            heading: c.heading,
            content: c.content,
            word_count: c.word_count,
        })
        .collect();
    let title = if e.title.is_empty() {
        url.to_string()
    } else {
        e.title
    };
    let doc = Document {
        id,
        source_id: source_id.to_string(),
        url: url.to_string(),
        title,
        content: e.markdown,
        content_hash: e.content_hash,
        indexed_at: None,
        updated_at: String::new(),
    };
    (doc, chunks)
}

fn field(schema: &Schema, name: &str) -> tantivy::schema::Field {
    schema.get_field(name).expect("schema v1 field")
}

fn source_term(index: &Index, source_id: &str) -> Term {
    Term::from_field_text(field(&index.schema(), "source_id"), source_id)
}

/// One Tantivy entry per chunk (schema v1).
/// The Tantivy entry for one chunk (schema v1). Public so read-side tests build identical fixtures.
pub fn entry(schema: &Schema, url: &str, title: &str, c: &DocumentChunk) -> TantivyDocument {
    let mut d = TantivyDocument::new();
    d.add_text(field(schema, "chunk_id"), &c.id);
    d.add_text(field(schema, "document_id"), &c.document_id);
    d.add_text(field(schema, "source_id"), &c.source_id);
    d.add_text(field(schema, "url"), url);
    d.add_text(field(schema, "title"), title);
    if let Some(h) = &c.heading {
        d.add_text(field(schema, "heading"), h);
    }
    d.add_text(field(schema, "content"), &c.content);
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashMap};
    use std::sync::{Arc, Mutex};

    use refdesk_crawler::test_server::{Resp, serve};
    use tantivy::collector::DocSetCollector;
    use tantivy::query::AllQuery;
    use tantivy::schema::Value;

    type Pages = Arc<Mutex<HashMap<String, (u16, String)>>>;

    struct Site {
        _rt: tokio::runtime::Runtime,
        pages: Pages,
        base: String,
    }

    impl Site {
        /// `/` links to `/a`, `/b`, `/c`; each page has its own word.
        fn new() -> Self {
            let pages: Pages = Arc::default();
            {
                let mut p = pages.lock().unwrap();
                let links = r#"<a href="/a">a</a> <a href="/b">b</a> <a href="/c">c</a>"#;
                p.insert("/".into(), (200, page("Home", "welcome", links)));
                for name in ["a", "b", "c"] {
                    let html = page(name, &format!("alpha{name}"), "");
                    p.insert(format!("/{name}"), (200, html));
                }
            }
            let rt = tokio::runtime::Runtime::new().unwrap();
            let shared = pages.clone();
            let server = rt.block_on(serve(move |path, _| {
                match shared.lock().unwrap().get(path) {
                    Some((200, html)) => Resp::html(html.clone()),
                    Some((status, _)) => Resp::status(*status),
                    None => Resp::status(404),
                }
            }));
            Self {
                base: format!("{}/", server.base),
                _rt: rt,
                pages,
            }
        }

        fn set(&self, path: &str, status: u16, html: String) {
            self.pages
                .lock()
                .unwrap()
                .insert(path.into(), (status, html));
        }
    }

    fn page(title: &str, word: &str, extra: &str) -> String {
        format!(
            "<html><body><main><h1>{title}</h1><p>The {word} page explains {word}.</p>{extra}</main></body></html>"
        )
    }

    const LOCAL: NetworkPolicy = NetworkPolicy {
        allow_loopback: true,
    };

    fn tantivy_chunk_ids(store: &Store) -> Vec<String> {
        let searcher = crate::open_reader(&store.index).unwrap().searcher();
        let f = field(&store.index.schema(), "chunk_id");
        let mut ids: Vec<String> = searcher
            .search(&AllQuery, &DocSetCollector)
            .unwrap()
            .into_iter()
            .map(|a| {
                let d: TantivyDocument = searcher.doc(a).unwrap();
                d.get_first(f).and_then(|v| v.as_str()).unwrap().to_string()
            })
            .collect();
        ids.sort();
        ids
    }

    /// SQLite and Tantivy hold exactly the same chunk IDs (no duplicates either).
    fn assert_consistent(store: &Store) -> BTreeSet<String> {
        let sql: BTreeSet<String> = store
            .db
            .index_rows(None)
            .unwrap()
            .into_iter()
            .map(|r| r.chunk.id)
            .collect();
        let tv = tantivy_chunk_ids(store);
        assert_eq!(
            tv,
            sql.iter().cloned().collect::<Vec<_>>(),
            "stores disagree"
        );
        sql
    }

    fn setup() -> (tempfile::TempDir, Config, Site, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        cfg.crawler.delay_between_requests_ms = 0;
        cfg.crawler.max_retries = 0;
        let site = Site::new();
        let id = Store::open(&cfg)
            .unwrap()
            .db
            .add_source("test", &site.base)
            .unwrap()
            .id;
        (dir, cfg, site, id)
    }

    fn rows_contain(store: &Store, src: &str, word: &str) -> bool {
        store
            .db
            .index_rows(Some(src))
            .unwrap()
            .iter()
            .any(|r| r.chunk.content.contains(word))
    }

    #[test]
    fn index_fills_both_stores() {
        let (_dir, cfg, _site, src) = setup();
        let store = Store::open(&cfg).unwrap();
        let r = store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();
        assert_eq!((r.changed, r.deleted, r.generation), (4, 0, 1));
        assert_eq!(r.status, SourceStatus::Indexed);
        assert_eq!(assert_consistent(&store).len(), r.chunks);
        assert_eq!(
            store.db.get_source(&src).unwrap().status,
            SourceStatus::Indexed
        );
        assert!(store.db.incomplete_operations().unwrap().is_empty());
    }

    #[test]
    fn refresh_reindexes_only_changed_pages() {
        let (_dir, cfg, site, src) = setup();
        let store = Store::open(&cfg).unwrap();
        store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();
        site.set("/b", 200, page("b", "bravo", ""));
        let r = store.sync(&cfg, &src, Mode::Refresh, LOCAL).unwrap();
        assert_eq!((r.changed, r.unchanged, r.deleted), (1, 3, 0));
        assert_eq!(r.generation, 2);
        assert_consistent(&store);
        assert!(rows_contain(&store, &src, "bravo"));
        assert!(!rows_contain(&store, &src, "alphab"));
    }

    #[test]
    fn partial_refresh_keeps_unreachable_pages_but_drops_gone_ones() {
        let (_dir, cfg, site, src) = setup();
        let store = Store::open(&cfg).unwrap();
        store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();
        site.set("/b", 500, String::new()); // temporary failure: keep
        site.set("/c", 404, String::new()); // gone: delete
        let r = store.sync(&cfg, &src, Mode::Refresh, LOCAL).unwrap();
        assert_eq!(r.status, SourceStatus::PartiallyIndexed);
        assert_eq!(r.deleted, 1);
        assert!(
            rows_contain(&store, &src, "alphab"),
            "unreachable page deleted"
        );
        assert!(!rows_contain(&store, &src, "alphac"), "404 page kept");
        assert_consistent(&store);
    }

    /// Run a refresh only up to `steps` (1 = journal+crawl, 2 = +Tantivy, 3 = +SQLite), drop
    /// everything as a crash would, reopen, and check recovery reconciled both stores.
    #[test]
    fn recovery_after_a_crash_at_each_step() {
        for steps in 1..=3 {
            let (_dir, cfg, site, src) = setup();
            let before = {
                let store = Store::open(&cfg).unwrap();
                store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();
                store.db.generation().unwrap()
            };
            site.set("/b", 200, page("b", "bravo", ""));
            {
                let store = Store::open(&cfg).unwrap();
                let plan = store.prepare(&cfg, &src, Mode::Refresh, LOCAL).unwrap();
                if steps >= 2 {
                    store.apply_index(&plan).unwrap();
                }
                if steps >= 3 {
                    store.apply_metadata(&plan).unwrap();
                }
                assert_eq!(store.db.incomplete_operations().unwrap().len(), 1);
            } // crash: lock released, op left open

            let store = Store::open(&cfg).unwrap(); // recovers
            assert!(store.db.incomplete_operations().unwrap().is_empty());
            assert!(store.db.generation().unwrap() > before, "steps={steps}");
            assert_consistent(&store);
            // Only a refresh whose SQLite commit landed keeps the new content.
            assert_eq!(
                rows_contain(&store, &src, "bravo"),
                steps == 3,
                "steps={steps}"
            );
        }
    }

    #[test]
    fn db_error_after_crawl_closes_the_op() {
        let (dir, cfg, _site, src) = setup();
        let store = Store::open(&cfg).unwrap();
        rusqlite::Connection::open(dir.path().join("metadata.db"))
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER boom BEFORE UPDATE ON crawl_runs BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        assert!(store.sync(&cfg, &src, Mode::Index, LOCAL).is_err());
        assert!(store.db.incomplete_operations().unwrap().is_empty());
    }

    #[test]
    fn remove_clears_both_stores() {
        let (_dir, cfg, _site, src) = setup();
        let store = Store::open(&cfg).unwrap();
        store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();
        assert_eq!(store.remove(&src).unwrap(), 2);
        assert!(assert_consistent(&store).is_empty());
        assert!(matches!(
            store.db.get_source(&src),
            Err(RefDeskError::SourceNotFound(_))
        ));
    }

    #[test]
    fn repair_rebuilds_a_damaged_index() {
        let (_dir, cfg, _site, src) = setup();
        let store = Store::open(&cfg).unwrap();
        store.sync(&cfg, &src, Mode::Index, LOCAL).unwrap();
        let mut w = open_writer(&store.index, &store.lock).unwrap();
        w.delete_all_documents().unwrap();
        w.commit().unwrap();
        drop(w);
        assert!(tantivy_chunk_ids(&store).is_empty());
        store.repair().unwrap();
        assert!(!assert_consistent(&store).is_empty());
    }
}
