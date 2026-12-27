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
    Config, CrawlStats, CrawlStatus, Document, DocumentChunk, DocumentationSource, RefDeskError,
    Result, SourceStatus, stable_id,
};
use refdesk_crawler::{CrawlEvent, FetchedPage, NetworkPolicy, crawl};
use refdesk_storage::{Db, IndexRow, OpStatus, SourceCommit};
use tantivy::schema::Schema;
use tantivy::{Index, TantivyDocument, Term};
use url::Url;

use crate::pack::Pack;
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

        let duplicates = drop_duplicates(&mut pages);
        let existing = self.db.document_hashes(source_id)?;
        // Hitting `max_pages` means some pages were never seen: not a clean crawl (§12.4).
        let clean = stats.status() == CrawlStatus::Completed
            && stats.discovered < u64::from(cfg.crawler.max_pages);
        let seen: HashSet<&str> = pages.iter().map(|(d, _)| d.id.as_str()).collect();
        let mut deletes: Vec<String> = existing
            .keys()
            .filter(|id| {
                // A duplicate's text stays, under its twin's URL, so it may go after any crawl.
                !seen.contains(id.as_str())
                    && (clean || gone.contains(*id) || duplicates.contains(*id))
            })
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

    /// `pack import`: load a validated pack as a new source, named `name` if given.
    /// An existing source with the same base URL is refused unless `replace` is set. Either
    /// way it is one journaled op: Tantivy drops the old documents and adds the new ones in
    /// one commit, then one SQLite transaction swaps the source, rows and generation. A crash
    /// anywhere recovers to the old content or the new, never to nothing.
    pub fn import(&self, pack: Pack, name: Option<&str>, replace: bool) -> Result<u64> {
        let (plan, source) = self.prepare_import(pack, name, replace)?;
        let generation = self
            .apply_index(&plan)
            .and_then(|()| self.db.commit_import(&plan.op, &source, &plan.upserts))
            .and_then(|g| {
                self.db
                    .set_operation_status(&plan.op, OpStatus::Completed, None)?;
                Ok(g)
            })
            .inspect_err(|_| self.recover_after_error())?;
        tracing::info!(source = %source.id, generation, "Pack imported");
        Ok(generation)
    }

    /// Resolve the name conflict and journal the op. Nothing reaches either store yet.
    fn prepare_import(
        &self,
        pack: Pack,
        name: Option<&str>,
        replace: bool,
    ) -> Result<(Plan, DocumentationSource)> {
        let Pack {
            mut source,
            documents,
            ..
        } = pack;
        if let Some(n) = name {
            source.name = crate::pack::check_name(n)?.to_string();
        }
        // The old source's documents leave Tantivy in the same commit the new ones arrive in.
        let deletes = match self.db.get_source(&source.id) {
            Ok(_) if replace => self.db.document_hashes(&source.id)?.into_keys().collect(),
            Ok(existing) => {
                return Err(RefDeskError::SourceAlreadyExists(format!(
                    "{} ({}); pass --replace to overwrite it",
                    existing.base_url, existing.id
                )));
            }
            Err(RefDeskError::SourceNotFound(_)) => Vec::new(),
            Err(e) => return Err(e),
        };
        let plan = Plan {
            op: self.db.start_operation("import", Some(&source.id))?,
            source_id: source.id.clone(),
            upserts: documents,
            deletes,
            unchanged: 0,
            status: source.status,
            stats: CrawlStats::default(),
        };
        Ok((plan, source))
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

/// Sites serve one page at several URLs (`/a`, `/a.html`, `/a?id=heading`), and the copies crowd
/// everything else out of the results. Keep identical text once, under its shortest URL, and
/// return the IDs of the rest.
fn drop_duplicates(pages: &mut Vec<(Document, Vec<DocumentChunk>)>) -> HashSet<String> {
    // Sorted, so the choice doesn't depend on the order pages arrived in.
    // https wins over a shorter http URL.
    pages.sort_by_cached_key(|(d, _)| (d.url.starts_with("http://"), d.url.len(), d.url.clone()));
    let (mut kept, mut dropped) = (HashSet::new(), HashSet::new());
    pages.retain(|(d, _)| {
        let first = kept.insert(d.content_hash.clone());
        if !first {
            dropped.insert(d.id.clone());
        }
        first
    });
    dropped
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
    fn export_leaves_out_pages_that_are_no_longer_in_scope() {
        let (dir, cfg, _site, _) = setup();
        let store = Store::open(&cfg).unwrap();
        let id = store
            .db
            .add_source("v6", "https://a.test/en/6.0")
            .unwrap()
            .id;
        let docs = ["6.0", "5.2"].map(|v| {
            let page = FetchedPage {
                url: Url::parse(&format!("https://a.test/en/{v}/x")).unwrap(),
                html: page("a", v, ""),
                depth: 0,
            };
            build_document(&id, &page, &cfg.chunking)
        });
        let op = store.db.start_operation("index", Some(&id)).unwrap();
        let commit = SourceCommit {
            source_id: &id,
            upserts: &docs,
            deletes: &[],
            status: SourceStatus::Indexed,
        };
        store.db.commit_source(&op, &commit).unwrap();

        let file = dir.path().join("v6.rdpack");
        assert_eq!(crate::pack::export(&cfg, &id, &file).unwrap().documents, 1);
        let pack = crate::pack::read(&file, &cfg.storage).unwrap();
        assert_eq!(pack.documents[0].0.url, "https://a.test/en/6.0/x");
    }

    #[test]
    fn the_https_copy_of_a_page_wins() {
        let doc = |url: &str| {
            let page = FetchedPage {
                url: Url::parse(url).unwrap(),
                html: page("a", "alpha", ""),
                depth: 0,
            };
            build_document("src", &page, &Config::default().chunking)
        };
        let mut pages = vec![doc("http://a.test/x"), doc("https://a.test/x")];
        assert_eq!(drop_duplicates(&mut pages).len(), 1);
        assert_eq!(pages[0].0.url, "https://a.test/x");
    }

    #[test]
    fn identical_pages_are_indexed_once_under_the_shortest_url() {
        let (_dir, cfg, site, id) = setup();
        let urls = |store: &Store| -> BTreeSet<String> {
            let rows = store.db.index_rows(None).unwrap();
            rows.into_iter()
                .map(|r| r.url.replace(&site.base, "/"))
                .collect()
        };
        let store = Store::open(&cfg).unwrap();
        // While `/a` is down, its copy is the only one there is.
        let links = r#"<a href="/a.html">1</a> <a href="/a?id=x">2</a> <a href="/a">3</a>"#;
        site.set("/", 200, page("Home", "welcome", links));
        site.set("/a.html", 200, page("a", "alphaa", ""));
        site.set("/a?id=x", 200, page("a", "alphaa", ""));
        site.set("/a", 500, String::new());
        store.sync(&cfg, &id, Mode::Index, LOCAL).unwrap();
        assert_eq!(urls(&store), ["/", "/a.html"].map(String::from).into());

        // `/a` is back. The copy goes even though this crawl is partial.
        site.set("/a", 200, page("a", "alphaa", ""));
        let more = format!(r#"{links} <a href="/down">4</a>"#);
        site.set("/", 200, page("Home", "welcome", &more));
        site.set("/down", 500, String::new());
        let r = store.sync(&cfg, &id, Mode::Refresh, LOCAL).unwrap();
        assert_eq!(r.status, SourceStatus::PartiallyIndexed);
        assert_eq!(urls(&store), ["/", "/a"].map(String::from).into());
        assert_consistent(&store);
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

    // ---- offline packs (phase 9) ----

    fn fresh() -> (tempfile::TempDir, Config) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        (dir, cfg)
    }

    /// Index the test site, export it, and return the pack path.
    fn indexed_pack(cfg: &Config, src: &str) -> std::path::PathBuf {
        Store::open(cfg)
            .unwrap()
            .sync(cfg, src, Mode::Index, LOCAL)
            .unwrap();
        let path = cfg.data_dir.join("out.rdpack");
        crate::pack::export(cfg, src, &path).unwrap();
        path
    }

    fn read_pack(path: &std::path::Path, cfg: &Config) -> Pack {
        crate::pack::read(path, &cfg.storage).unwrap()
    }

    #[test]
    fn pack_round_trip_replace_and_refresh() {
        let (_dir, cfg, _site, src) = setup();
        let path = indexed_pack(&cfg, &src);
        let (_d2, cfg2) = fresh();
        let store2 = Store::open(&cfg2).unwrap();
        store2.import(read_pack(&path, &cfg2), None, false).unwrap();

        let store1 = Store::open(&cfg).unwrap();
        let (s1, d1) = store1.db.snapshot(&src).unwrap();
        let (s2, d2) = store2.db.snapshot(&src).unwrap();
        assert_eq!(d1, d2, "documents, chunks and timestamps survive the trip");
        assert_eq!((s2.name.as_str(), s2.status), (s1.name.as_str(), s1.status));
        assert_eq!(s2.last_indexed_at, s1.last_indexed_at);
        assert!(s1.imported_at.is_none() && s2.imported_at.is_some());
        assert_eq!(assert_consistent(&store2), assert_consistent(&store1));

        // Same base URL again: refused by default, replaced (and renamed) on request.
        assert!(matches!(
            store2.import(read_pack(&path, &cfg2), None, false),
            Err(RefDeskError::SourceAlreadyExists(_))
        ));
        store2
            .import(read_pack(&path, &cfg2), Some("renamed"), true)
            .unwrap();
        assert_eq!(store2.db.get_source(&src).unwrap().name, "renamed");
        assert_eq!(assert_consistent(&store2), assert_consistent(&store1));

        // Refresh treats an imported source like any other, and the import mark goes away.
        drop(store1);
        store2.sync(&cfg2, &src, Mode::Refresh, LOCAL).unwrap();
        assert!(store2.db.get_source(&src).unwrap().imported_at.is_none());
        assert_consistent(&store2);
    }

    #[test]
    fn export_refuses_a_source_that_was_never_indexed() {
        let (_dir, cfg, _site, src) = setup(); // registered, not indexed
        let out = cfg.data_dir.join("pending.rdpack");
        assert!(matches!(
            crate::pack::export(&cfg, &src, &out),
            Err(RefDeskError::InvalidInput(_))
        ));
        assert!(!out.exists(), "no pack written");
    }

    /// Re-seal a pack after editing it, so only the deeper checks can catch the edit.
    fn resealed(
        good: &str,
        edit: impl FnOnce(&mut serde_json::Value, &mut Vec<serde_json::Value>),
    ) -> String {
        let mut lines = good.lines().map(|l| serde_json::from_str(l).unwrap());
        let mut manifest: serde_json::Value = lines.next().unwrap();
        let mut body: Vec<serde_json::Value> = lines.collect();
        edit(&mut manifest, &mut body);
        let body: String = body.iter().map(|v| format!("{v}\n")).collect();
        manifest["body_sha256"] = crate::pack::sha256_hex(body.as_bytes()).into();
        format!("{manifest}\n{body}")
    }

    fn first<'a>(lines: &'a mut [serde_json::Value], kind: &str) -> &'a mut serde_json::Value {
        lines.iter_mut().find(|l| l["type"] == kind).unwrap()
    }

    #[test]
    fn tampered_packs_are_rejected_before_any_write() {
        let (_dir, cfg, _site, src) = setup();
        let path = indexed_pack(&cfg, &src);
        let good = std::fs::read_to_string(&path).unwrap();
        let (_d2, cfg2) = fresh();
        let mut flipped = good.clone().into_bytes();
        let n = flipped.len() - 10;
        flipped[n] ^= 1;

        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("flipped byte", flipped),
            ("truncated", good.as_bytes()[..good.len() / 2].to_vec()),
            ("no manifest", b"not a pack".to_vec()),
            (
                "count mismatch",
                resealed(&good, |m, _| {
                    m["chunks"] = (m["chunks"].as_u64().unwrap() + 1).into()
                })
                .into_bytes(),
            ),
            (
                "newer schema",
                resealed(&good, |m, _| {
                    m["schema_version"] = (refdesk_storage::SCHEMA_VERSION + 1).into()
                })
                .into_bytes(),
            ),
            (
                "unknown format version",
                resealed(&good, |m, _| m["format_version"] = 99.into()).into_bytes(),
            ),
            (
                "chunk pointing at a missing document",
                resealed(&good, |m, l| {
                    first(l, "chunk")["document_url"] =
                        format!("{}missing", m["root_url"].as_str().unwrap()).into()
                })
                .into_bytes(),
            ),
            (
                "out-of-scope URL",
                resealed(&good, |_, l| {
                    first(l, "document")["url"] = "https://elsewhere.example/page".into()
                })
                .into_bytes(),
            ),
            (
                "non-canonical URL",
                resealed(&good, |_, l| {
                    let u = format!("{}#frag", first(l, "document")["url"].as_str().unwrap());
                    first(l, "document")["url"] = u.into()
                })
                .into_bytes(),
            ),
            ("malformed line", {
                let s = resealed(&good, |_, _| {});
                let (head, body) = s.split_once('\n').unwrap();
                let body = format!("{body}{{\"type\": chunk\n");
                let mut m: serde_json::Value = serde_json::from_str(head).unwrap();
                m["body_sha256"] = crate::pack::sha256_hex(body.as_bytes()).into();
                format!("{m}\n{body}").into_bytes()
            }),
            (
                "mid-crawl status",
                resealed(&good, |_, l| l[0]["status"] = "crawling".into()).into_bytes(),
            ),
            (
                "bad timestamp",
                resealed(&good, |_, l| {
                    first(l, "document")["updated_at"] = "yesterday".into()
                })
                .into_bytes(),
            ),
            (
                "control character in the name",
                resealed(&good, |m, l| {
                    m["source_name"] = "evil\u{1b}[2J".into();
                    l[0]["name"] = "evil\u{1b}[2J".into()
                })
                .into_bytes(),
            ),
            (
                "wrong word count",
                resealed(&good, |_, l| first(l, "chunk")["word_count"] = 9999.into()).into_bytes(),
            ),
            (
                "two sources",
                resealed(&good, |_, l| {
                    let s = l[0].clone();
                    l.push(s)
                })
                .into_bytes(),
            ),
        ];
        let target = cfg2.data_dir.join("t.rdpack");
        for (name, bytes) in cases {
            std::fs::write(&target, bytes).unwrap();
            let r = crate::pack::read(&target, &cfg2.storage);
            assert!(
                matches!(r, Err(RefDeskError::InvalidPack(_))),
                "{name}: {r:?}"
            );
        }

        // Size limits: the whole file, and one line.
        let mut small = cfg2.storage.clone();
        small.pack_max_bytes = 100;
        small.pack_max_line_bytes = 100;
        assert!(matches!(
            crate::pack::read(&path, &small),
            Err(RefDeskError::InvalidPack(_))
        ));
        small.pack_max_bytes = u64::MAX;
        assert!(matches!(
            crate::pack::read(&path, &small),
            Err(RefDeskError::InvalidPack(_))
        ));

        // The untouched pack still reads, and nothing reached the target data dir.
        assert!(crate::pack::read(&path, &cfg2.storage).is_ok());
        let store2 = Store::open(&cfg2).unwrap();
        assert_eq!(store2.db.generation().unwrap(), 0);
        assert!(store2.db.list_sources().unwrap().is_empty());
    }

    /// `--replace` is one op: a crash after its Tantivy commit keeps the old source intact.
    #[test]
    fn crash_during_replace_keeps_the_old_source() {
        let (_dir, cfg, site, src) = setup();
        let path = indexed_pack(&cfg, &src);
        site.set("/b", 200, page("b", "bravo", ""));
        let fresh_pack = {
            let store = Store::open(&cfg).unwrap();
            store.sync(&cfg, &src, Mode::Refresh, LOCAL).unwrap();
            let p = cfg.data_dir.join("new.rdpack");
            crate::pack::export(&cfg, &src, &p).unwrap();
            // Put the old content back, then try to replace it with the new pack.
            store.import(read_pack(&path, &cfg), None, true).unwrap();
            assert!(!rows_contain(&store, &src, "bravo"));
            p
        };
        {
            let store = Store::open(&cfg).unwrap();
            let (plan, _) = store
                .prepare_import(read_pack(&fresh_pack, &cfg), None, true)
                .unwrap();
            store.apply_index(&plan).unwrap();
        } // crash between the Tantivy and SQLite commits

        let store = Store::open(&cfg).unwrap();
        assert!(store.db.incomplete_operations().unwrap().is_empty());
        assert!(store.db.get_source(&src).is_ok(), "replace lost the source");
        assert!(rows_contain(&store, &src, "alphab"), "old content lost");
        assert!(!rows_contain(&store, &src, "bravo"));
        assert_consistent(&store);
    }

    #[test]
    fn crash_after_the_import_tantivy_commit_is_recovered() {
        let (_dir, cfg, _site, src) = setup();
        let path = indexed_pack(&cfg, &src);
        let (_d2, cfg2) = fresh();
        {
            let store = Store::open(&cfg2).unwrap();
            let (plan, _) = store
                .prepare_import(read_pack(&path, &cfg2), None, false)
                .unwrap();
            store.apply_index(&plan).unwrap();
            assert!(!tantivy_chunk_ids(&store).is_empty());
        } // crash: Tantivy has the chunks, SQLite has nothing, the op is open

        let store = Store::open(&cfg2).unwrap(); // recovers
        assert!(store.db.incomplete_operations().unwrap().is_empty());
        assert!(store.db.generation().unwrap() > 0);
        assert!(assert_consistent(&store).is_empty(), "stray entries kept");
        assert!(matches!(
            store.db.get_source(&src),
            Err(RefDeskError::SourceNotFound(_))
        ));
        // The import can simply be run again.
        store.import(read_pack(&path, &cfg2), None, false).unwrap();
        assert!(!assert_consistent(&store).is_empty());
    }
}
