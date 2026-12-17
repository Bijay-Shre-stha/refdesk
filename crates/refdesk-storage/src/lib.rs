//! SQLite metadata store (spec §6.3, §9). SQLite holds the canonical content; Tantivy is derived.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use refdesk_core::{
    CrawlStats, CrawlStatus, Document, DocumentChunk, DocumentationSource, RefDeskError, Result,
    SourceStatus, stable_id,
};
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Row, params};

/// Schema migrations, applied in order; `PRAGMA user_version` records how many have run.
/// Never edit a shipped entry: append a new one.
const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE sources (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    base_url TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_indexed_at TEXT
);
CREATE TABLE documents (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    indexed_at TEXT,
    updated_at TEXT NOT NULL,
    UNIQUE(source_id, url)
);
CREATE TABLE chunks (
    id TEXT PRIMARY KEY,
    document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    chunk_index INTEGER NOT NULL,
    heading TEXT,
    content TEXT NOT NULL,
    word_count INTEGER NOT NULL,
    UNIQUE(document_id, chunk_index)
);
CREATE TABLE crawl_runs (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
    started_at TEXT NOT NULL,
    completed_at TEXT,
    pages_discovered INTEGER DEFAULT 0,
    pages_processed INTEGER DEFAULT 0,
    pages_failed INTEGER DEFAULT 0,
    status TEXT NOT NULL
);
CREATE TABLE crawl_errors (
    id TEXT PRIMARY KEY,
    crawl_run_id TEXT NOT NULL REFERENCES crawl_runs(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    error_message TEXT NOT NULL,
    occurred_at TEXT NOT NULL
);
CREATE TABLE index_metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE index_operations (
    id TEXT PRIMARY KEY,
    operation_type TEXT NOT NULL,
    source_id TEXT,
    status TEXT NOT NULL,
    started_at TEXT NOT NULL,
    completed_at TEXT,
    error_message TEXT
);
CREATE INDEX idx_documents_source ON documents(source_id);
CREATE INDEX idx_chunks_document ON chunks(document_id);
CREATE INDEX idx_chunks_source ON chunks(source_id);
CREATE INDEX idx_crawl_runs_source ON crawl_runs(source_id, started_at);
CREATE INDEX idx_crawl_errors_run ON crawl_errors(crawl_run_id);
CREATE INDEX idx_index_operations_status ON index_operations(status);
INSERT INTO index_metadata(key, value) VALUES ('generation', '0'), ('schema_version', '1');
"#,
    r#"
ALTER TABLE sources ADD COLUMN imported_at TEXT;
"#,
];

/// A document with all of its chunks, the unit every commit writes.
pub type DocumentWithChunks = (Document, Vec<DocumentChunk>);

/// The metadata schema version: how many migrations a current database has run.
pub const SCHEMA_VERSION: usize = MIGRATIONS.len();

/// UTC RFC 3339, produced by SQLite itself so every timestamp has one format.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%SZ', 'now')";

/// Journal states for an index mutation (spec §6.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpStatus {
    Pending,
    IndexCommitted,
    MetadataCommitted,
    Completed,
    Failed,
}

impl OpStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::IndexCommitted => "index_committed",
            Self::MetadataCommitted => "metadata_committed",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexOperation {
    pub id: String,
    pub operation_type: String,
    pub source_id: Option<String>,
    pub status: String,
    pub started_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrawlSummary {
    pub status: String,
    pub pages_discovered: u64,
    pub pages_processed: u64,
    pub pages_failed: u64,
}

pub struct Db {
    conn: Connection,
}

fn db(e: rusqlite::Error) -> RefDeskError {
    RefDeskError::DatabaseError(e.to_string())
}

impl Db {
    /// Open read-write: WAL, busy timeout, foreign keys, then apply pending migrations.
    pub fn open(path: &Path, busy_timeout_ms: u64) -> Result<Self> {
        let mut conn = Connection::open(path).map_err(db)?;
        conn.busy_timeout(Duration::from_millis(busy_timeout_ms))
            .map_err(db)?;
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get::<_, String>(0))
            .map_err(db)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(db)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Open read-only (for `serve`, `search`, `get`). Never creates or migrates.
    pub fn open_read_only(path: &Path, busy_timeout_ms: u64) -> Result<Self> {
        if !path.exists() {
            return Err(RefDeskError::DatabaseError(format!(
                "no metadata database at {}; register a source with `refdesk add`",
                path.display()
            )));
        }
        let conn =
            Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(db)?;
        conn.busy_timeout(Duration::from_millis(busy_timeout_ms))
            .map_err(db)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(db)?;
        let this = Self { conn };
        if this.user_version()? != MIGRATIONS.len() {
            return Err(RefDeskError::DatabaseError(
                "metadata database needs a migration; run `refdesk doctor`".into(),
            ));
        }
        Ok(this)
    }

    pub fn user_version(&self) -> Result<usize> {
        user_version(&self.conn)
    }

    // ---- sources ----

    /// Register a source. The ID derives from the URL, so re-adding the same URL is detected.
    pub fn add_source(&self, name: &str, base_url: &str) -> Result<DocumentationSource> {
        let id = stable_id("src", &[base_url]);
        let sql = format!(
            "INSERT INTO sources (id, name, base_url, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'pending', {NOW}, {NOW})"
        );
        match self.conn.execute(&sql, params![id, name, base_url]) {
            Ok(_) => self.get_source(&id),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::ConstraintViolation =>
            {
                Err(RefDeskError::SourceAlreadyExists(format!(
                    "{base_url} ({id})"
                )))
            }
            Err(e) => Err(db(e)),
        }
    }

    pub fn list_sources(&self) -> Result<Vec<DocumentationSource>> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("{SOURCE_COLUMNS} ORDER BY created_at, id"))
            .map_err(db)?;
        let rows = stmt.query_map([], row_to_source).map_err(db)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db)
    }

    pub fn get_source(&self, id: &str) -> Result<DocumentationSource> {
        self.conn
            .prepare_cached(&format!("{SOURCE_COLUMNS} WHERE id = ?1"))
            .map_err(db)?
            .query_row([id], row_to_source)
            .optional()
            .map_err(db)?
            .ok_or_else(|| RefDeskError::SourceNotFound(id.to_string()))
    }

    /// (document_count, chunk_count) for a source.
    pub fn source_counts(&self, id: &str) -> Result<(u64, u64)> {
        self.conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM documents WHERE source_id = ?1),
                        (SELECT COUNT(*) FROM chunks WHERE source_id = ?1)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db)
    }

    pub fn last_crawl(&self, source_id: &str) -> Result<Option<CrawlSummary>> {
        self.conn
            .query_row(
                "SELECT status, pages_discovered, pages_processed, pages_failed FROM crawl_runs
                 WHERE source_id = ?1 ORDER BY started_at DESC, id DESC LIMIT 1",
                [source_id],
                |r| {
                    Ok(CrawlSummary {
                        status: r.get(0)?,
                        pages_discovered: r.get(1)?,
                        pages_processed: r.get(2)?,
                        pages_failed: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(db)
    }

    // ---- index metadata ----

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM index_metadata WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()
            .map_err(db)
    }

    /// The current time in the one timestamp format every row uses (UTC, RFC 3339).
    pub fn now(&self) -> Result<String> {
        self.conn
            .query_row(&format!("SELECT {NOW}"), [], |r| r.get(0))
            .map_err(db)
    }

    pub fn generation(&self) -> Result<u64> {
        let v = self.meta("generation")?.unwrap_or_default();
        v.parse()
            .map_err(|_| RefDeskError::DatabaseError(format!("corrupt generation value: {v:?}")))
    }

    // ---- index operation journal (spec §6.5) ----

    /// Record a new mutation as `pending` and return its ID.
    pub fn start_operation(&self, operation_type: &str, source_id: Option<&str>) -> Result<String> {
        let id = fresh_id("op", &[operation_type, source_id.unwrap_or("")]);
        let sql = format!(
            "INSERT INTO index_operations (id, operation_type, source_id, status, started_at)
             VALUES (?1, ?2, ?3, 'pending', {NOW})"
        );
        self.conn
            .execute(&sql, params![id, operation_type, source_id])
            .map_err(db)?;
        Ok(id)
    }

    pub fn set_operation_status(
        &self,
        id: &str,
        status: OpStatus,
        error: Option<&str>,
    ) -> Result<()> {
        let done = matches!(status, OpStatus::Completed | OpStatus::Failed);
        let sql = format!(
            "UPDATE index_operations SET status = ?2, error_message = ?3,
             completed_at = CASE WHEN ?4 THEN {NOW} ELSE completed_at END WHERE id = ?1"
        );
        let n = self
            .conn
            .execute(&sql, params![id, status.as_str(), error, done])
            .map_err(db)?;
        if n == 0 {
            return Err(RefDeskError::DatabaseError(format!(
                "unknown index operation: {id}"
            )));
        }
        Ok(())
    }

    /// Operations that never reached `completed` or `failed`: recovery must run before new writes.
    pub fn incomplete_operations(&self) -> Result<Vec<IndexOperation>> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT id, operation_type, source_id, status, started_at FROM index_operations
                 WHERE status NOT IN ('completed', 'failed') ORDER BY started_at, id",
            )
            .map_err(db)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(IndexOperation {
                    id: r.get(0)?,
                    operation_type: r.get(1)?,
                    source_id: r.get(2)?,
                    status: r.get(3)?,
                    started_at: r.get(4)?,
                })
            })
            .map_err(db)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db)
    }
}

impl Db {
    // ---- crawl runs (spec §9.4–9.5) ----

    /// Open a `running` crawl run for a source and return its ID.
    pub fn start_crawl_run(&self, source_id: &str) -> Result<String> {
        let id = fresh_id("run", &[source_id]);
        let sql = format!(
            "INSERT INTO crawl_runs (id, source_id, started_at, status) VALUES (?1, ?2, {NOW}, ?3)"
        );
        self.conn
            .execute(&sql, params![id, source_id, CrawlStatus::Running.as_str()])
            .map_err(db)?;
        Ok(id)
    }

    /// One row per failed URL, written as the crawl goes so a crash keeps what was learned.
    pub fn record_crawl_error(&self, run_id: &str, url: &str, message: &str) -> Result<()> {
        let sql = format!(
            "INSERT INTO crawl_errors (id, crawl_run_id, url, error_message, occurred_at)
             VALUES (?1, ?2, ?3, ?4, {NOW})"
        );
        self.conn
            .execute(
                &sql,
                params![fresh_id("err", &[run_id, url]), run_id, url, message],
            )
            .map_err(db)?;
        Ok(())
    }

    /// Close a run with its final counters; the status follows from them (partial on any failure).
    pub fn finish_crawl_run(&self, run_id: &str, stats: &CrawlStats) -> Result<()> {
        let sql = format!(
            "UPDATE crawl_runs SET completed_at = {NOW}, pages_discovered = ?2,
             pages_processed = ?3, pages_failed = ?4, status = ?5 WHERE id = ?1"
        );
        let n = self
            .conn
            .execute(
                &sql,
                params![
                    run_id,
                    stats.discovered,
                    stats.processed,
                    stats.failed,
                    stats.status().as_str()
                ],
            )
            .map_err(db)?;
        if n == 0 {
            return Err(RefDeskError::DatabaseError(format!(
                "unknown crawl run: {run_id}"
            )));
        }
        Ok(())
    }
}

/// A chunk plus its document's URL and title: everything one Tantivy entry needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRow {
    pub url: String,
    pub title: String,
    pub chunk: DocumentChunk,
}

/// Everything one `index`/`refresh` writes to SQLite.
pub struct SourceCommit<'a> {
    pub source_id: &'a str,
    /// Changed or new documents; each one's chunks are replaced wholesale.
    pub upserts: &'a [DocumentWithChunks],
    /// Stale document IDs to delete (their chunks cascade).
    pub deletes: &'a [String],
    pub status: SourceStatus,
}

impl Db {
    // ---- documents, chunks and metadata commits (spec §6.5 step 6) ----

    /// `document_id → content_hash` for every stored document of a source.
    pub fn document_hashes(&self, source_id: &str) -> Result<HashMap<String, String>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id, content_hash FROM documents WHERE source_id = ?1")
            .map_err(db)?;
        let rows = stmt
            .query_map([source_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(db)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db)
    }

    /// Chunks with their document URL/title, for one source or (`None`) all of them, in a
    /// stable order. Recovery rebuilds Tantivy from this.
    // ponytail: loads the whole scope into memory; stream it if sources reach millions of chunks.
    pub fn index_rows(&self, source_id: Option<&str>) -> Result<Vec<IndexRow>> {
        // Two statements, not `?1 IS NULL OR ...`, so the scoped one can use idx_chunks_source.
        let filter = if source_id.is_some() {
            "WHERE c.source_id = ?1"
        } else {
            ""
        };
        let mut stmt = self
            .conn
            .prepare_cached(&format!(
                "{INDEX_ROW_COLUMNS} {filter} ORDER BY c.document_id, c.chunk_index"
            ))
            .map_err(db)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(source_id), row_to_index_row)
            .map_err(db)?;
        rows.collect::<rusqlite::Result<_>>().map_err(db)
    }

    /// One chunk with its document's URL and title (`get_chunk`, §11.4).
    pub fn get_chunk(&self, chunk_id: &str) -> Result<IndexRow> {
        self.conn
            .prepare_cached(&format!("{INDEX_ROW_COLUMNS} WHERE c.id = ?1"))
            .map_err(db)?
            .query_row([chunk_id], row_to_index_row)
            .optional()
            .map_err(db)?
            .ok_or_else(|| RefDeskError::ChunkNotFound(chunk_id.to_string()))
    }

    /// One stored document with its full normalized content (`get_document`, §11.5).
    pub fn get_document(&self, document_id: &str) -> Result<Document> {
        self.conn
            .prepare_cached(
                "SELECT id, source_id, url, title, content, content_hash, indexed_at, updated_at
                 FROM documents WHERE id = ?1",
            )
            .map_err(db)?
            .query_row([document_id], row_to_document)
            .optional()
            .map_err(db)?
            .ok_or_else(|| RefDeskError::DocumentNotFound(document_id.to_string()))
    }

    /// One source with every document and its chunks, read in a single transaction so an
    /// export never mixes two generations. Read-only: works on a read-only connection.
    // ponytail: loads the whole source into memory; stream it if packs reach gigabytes.
    pub fn snapshot(
        &self,
        source_id: &str,
    ) -> Result<(DocumentationSource, Vec<DocumentWithChunks>)> {
        let tx = self.conn.unchecked_transaction().map_err(db)?;
        let source = self.get_source(source_id)?;
        let mut docs: Vec<DocumentWithChunks> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, source_id, url, title, content, content_hash, indexed_at, updated_at
                     FROM documents WHERE source_id = ?1 ORDER BY id",
                )
                .map_err(db)?;
            let rows = stmt
                .query_map([source_id], |r| Ok((row_to_document(r)?, Vec::new())))
                .map_err(db)?;
            rows.collect::<rusqlite::Result<_>>().map_err(db)?
        };
        // index_rows orders by (document_id, chunk_index), the same order as `docs`.
        let mut rows = self.index_rows(Some(source_id))?.into_iter().peekable();
        for (d, chunks) in &mut docs {
            while let Some(r) = rows.next_if(|r| r.chunk.document_id == d.id) {
                chunks.push(r.chunk);
            }
        }
        tx.commit().map_err(db)?;
        Ok((source, docs))
    }

    /// Apply one index/refresh and return the new generation. One transaction.
    pub fn commit_source(&self, op_id: &str, c: &SourceCommit) -> Result<u64> {
        self.commit_metadata(op_id, OpStatus::MetadataCommitted, None, || {
            self.write_documents(c.upserts)?;
            for id in c.deletes {
                self.conn
                    .execute(
                        "DELETE FROM documents WHERE id = ?1 AND source_id = ?2",
                        [id, c.source_id],
                    )
                    .map_err(db)?;
            }
            // A failed crawl keeps the previous `last_indexed_at` (and an imported source's mark).
            let sql = format!(
                "UPDATE sources SET status = ?2, updated_at = {NOW},
                 last_indexed_at = CASE WHEN ?2 = 'failed' THEN last_indexed_at ELSE {NOW} END,
                 imported_at = CASE WHEN ?2 = 'failed' THEN imported_at ELSE NULL END
                 WHERE id = ?1"
            );
            self.conn
                .execute(&sql, [c.source_id, c.status.as_str()])
                .map_err(db)?;
            Ok(())
        })
    }

    /// Upsert documents and replace each one's chunks wholesale. Runs inside the caller's
    /// transaction. A document's own `indexed_at`/`updated_at` are kept (import); a crawl
    /// leaves them unset, so SQLite stamps the current time.
    fn write_documents(&self, upserts: &[DocumentWithChunks]) -> Result<()> {
        let upsert = format!(
            "INSERT INTO documents (id, source_id, url, title, content, content_hash,
                                    indexed_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, COALESCE(?7, {NOW}), COALESCE(NULLIF(?8, ''), {NOW}))
             ON CONFLICT(id) DO UPDATE SET url = excluded.url, title = excluded.title,
                content = excluded.content, content_hash = excluded.content_hash,
                indexed_at = excluded.indexed_at, updated_at = excluded.updated_at"
        );
        for (d, chunks) in upserts {
            self.conn
                .execute(
                    &upsert,
                    params![
                        d.id,
                        d.source_id,
                        d.url,
                        d.title,
                        d.content,
                        d.content_hash,
                        d.indexed_at,
                        d.updated_at
                    ],
                )
                .map_err(db)?;
            self.conn
                .execute("DELETE FROM chunks WHERE document_id = ?1", [&d.id])
                .map_err(db)?;
            for k in chunks {
                self.conn
                    .execute(
                        "INSERT INTO chunks (id, document_id, source_id, chunk_index, heading,
                                             content, word_count)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            k.id,
                            k.document_id,
                            k.source_id,
                            k.chunk_index,
                            k.heading,
                            k.content,
                            k.word_count
                        ],
                    )
                    .map_err(db)?;
            }
        }
        Ok(())
    }

    /// Insert an imported source with its documents and chunks, in one transaction with the
    /// generation bump. A source with the same ID goes first (its rows cascade), so `--replace`
    /// swaps old for new in this one transaction; the caller has already refused a plain conflict.
    pub fn commit_import(
        &self,
        op_id: &str,
        source: &DocumentationSource,
        upserts: &[DocumentWithChunks],
    ) -> Result<u64> {
        self.commit_metadata(op_id, OpStatus::MetadataCommitted, None, || {
            self.conn
                .execute("DELETE FROM sources WHERE id = ?1", [&source.id])
                .map_err(db)?;
            let sql = format!(
                "INSERT INTO sources (id, name, base_url, status, created_at, updated_at,
                                      last_indexed_at, imported_at)
                 VALUES (?1, ?2, ?3, ?4, {NOW}, {NOW}, ?5, {NOW})"
            );
            self.conn
                .execute(
                    &sql,
                    params![
                        source.id,
                        source.name,
                        source.base_url,
                        source.status.as_str(),
                        source.last_indexed_at
                    ],
                )
                .map_err(db)?;
            self.write_documents(upserts)
        })
    }

    /// Delete a source (documents, chunks and crawl history cascade); returns the new generation.
    pub fn commit_remove(&self, op_id: &str, source_id: &str) -> Result<u64> {
        self.commit_metadata(op_id, OpStatus::MetadataCommitted, None, || {
            self.conn
                .execute("DELETE FROM sources WHERE id = ?1", [source_id])
                .map_err(db)?;
            Ok(())
        })
    }

    /// Close an op after Tantivy was rebuilt from SQLite; returns the new generation.
    pub fn commit_rebuild(
        &self,
        op_id: &str,
        status: OpStatus,
        message: Option<&str>,
    ) -> Result<u64> {
        self.commit_metadata(op_id, status, message, || Ok(()))
    }

    /// Runs `write`, bumps `generation` and `last_commit_at`, and sets the op's status, all
    /// in one transaction, so readers never see a generation ahead of the metadata (§6.4).
    fn commit_metadata(
        &self,
        op_id: &str,
        status: OpStatus,
        error: Option<&str>,
        write: impl FnOnce() -> Result<()>,
    ) -> Result<u64> {
        // `unchecked_transaction` takes `&self`; every statement below runs on this connection.
        let tx = self.conn.unchecked_transaction().map_err(db)?;
        write()?;
        tx.execute(
            "UPDATE index_metadata SET value = CAST(value AS INTEGER) + 1 WHERE key = 'generation'",
            [],
        )
        .map_err(db)?;
        tx.execute(
            &format!(
                "INSERT INTO index_metadata (key, value) VALUES ('last_commit_at', {NOW})
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value"
            ),
            [],
        )
        .map_err(db)?;
        self.set_operation_status(op_id, status, error)?;
        let generation = self.generation()?;
        tx.commit().map_err(db)?;
        Ok(generation)
    }
}

/// A new unique ID: the parts plus time, pid and a process-wide counter, so two IDs
/// minted in the same clock tick still differ.
fn fresh_id(prefix: &str, parts: &[&str]) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .to_string();
    let pid = std::process::id().to_string();
    let n = COUNTER.fetch_add(1, Ordering::Relaxed).to_string();
    let mut all = parts.to_vec();
    all.extend([nanos.as_str(), pid.as_str(), n.as_str()]);
    stable_id(prefix, &all)
}

/// `id, source_id, url, title, content, content_hash, indexed_at, updated_at`, in that order.
fn row_to_document(r: &Row) -> rusqlite::Result<Document> {
    Ok(Document {
        id: r.get(0)?,
        source_id: r.get(1)?,
        url: r.get(2)?,
        title: r.get(3)?,
        content: r.get(4)?,
        content_hash: r.get(5)?,
        indexed_at: r.get(6)?,
        updated_at: r.get(7)?,
    })
}

const INDEX_ROW_COLUMNS: &str =
    "SELECT d.url, d.title, c.id, c.document_id, c.source_id, c.chunk_index,
            c.heading, c.content, c.word_count
     FROM chunks c JOIN documents d ON d.id = c.document_id";

fn row_to_index_row(r: &Row) -> rusqlite::Result<IndexRow> {
    Ok(IndexRow {
        url: r.get(0)?,
        title: r.get(1)?,
        chunk: DocumentChunk {
            id: r.get(2)?,
            document_id: r.get(3)?,
            source_id: r.get(4)?,
            chunk_index: r.get(5)?,
            heading: r.get(6)?,
            content: r.get(7)?,
            word_count: r.get(8)?,
        },
    })
}

const SOURCE_COLUMNS: &str = "SELECT id, name, base_url, status, created_at, updated_at,
    last_indexed_at, imported_at FROM sources";

fn row_to_source(r: &Row) -> rusqlite::Result<DocumentationSource> {
    let status: String = r.get(3)?;
    Ok(DocumentationSource {
        id: r.get(0)?,
        name: r.get(1)?,
        base_url: r.get(2)?,
        status: status.parse::<SourceStatus>().map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, e.into())
        })?,
        created_at: r.get(4)?,
        updated_at: r.get(5)?,
        last_indexed_at: r.get(6)?,
        imported_at: r.get(7)?,
    })
}

fn user_version(conn: &Connection) -> Result<usize> {
    conn.pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(db)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    // Up to date: no write lock needed, so opening never waits on another writer.
    if user_version(conn)? == MIGRATIONS.len() {
        return Ok(());
    }
    loop {
        // IMMEDIATE takes the write lock before the version is re-read, so two processes that
        // start together can't both run the same migration.
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db)?;
        let current = user_version(&tx)?;
        if current > MIGRATIONS.len() {
            return Err(RefDeskError::DatabaseError(format!(
                "metadata database schema v{current} is newer than this refdesk supports (v{}); upgrade refdesk",
                MIGRATIONS.len()
            )));
        }
        let Some(sql) = MIGRATIONS.get(current) else {
            return tx.commit().map_err(db);
        };
        tx.execute_batch(sql).map_err(db)?;
        tx.pragma_update(None, "user_version", current + 1)
            .map_err(db)?;
        tx.commit().map_err(db)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("metadata.db"), 5000).unwrap();
        (dir, db)
    }

    #[test]
    fn migrations_apply_and_are_idempotent() {
        let (dir, db) = fresh();
        assert_eq!(db.user_version().unwrap(), MIGRATIONS.len());
        assert_eq!(db.generation().unwrap(), 0);
        assert_eq!(db.meta("schema_version").unwrap().as_deref(), Some("1"));
        drop(db);
        let db = Db::open(&dir.path().join("metadata.db"), 5000).unwrap();
        assert_eq!(db.user_version().unwrap(), MIGRATIONS.len());
        assert_eq!(
            db.generation().unwrap(),
            0,
            "seed rows must not be re-inserted"
        );
    }

    /// §20.3 item 7: a writer blocked by another connection waits out a short lock, and gets
    /// a clear error (not a panic or a hang) once the busy timeout runs out.
    #[test]
    fn busy_database_waits_then_fails_cleanly() {
        let (dir, holder) = fresh();
        let path = dir.path().join("metadata.db");
        holder.conn.execute_batch("BEGIN IMMEDIATE").unwrap();

        let impatient = Db::open(&path, 100).unwrap();
        match impatient.add_source("a", "https://a.test/") {
            Err(RefDeskError::DatabaseError(m)) => assert!(m.contains("locked"), "{m}"),
            other => panic!("expected a busy error, got {other:?}"),
        }

        // Released within the timeout: the waiting writer simply succeeds.
        let patient = Db::open(&path, 5000).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            holder.conn.execute_batch("COMMIT").unwrap();
        });
        patient.add_source("b", "https://b.test/").unwrap();
        release.join().unwrap();
    }

    #[test]
    fn pragmas_are_set() {
        let (_dir, db) = fresh();
        let mode: String = db
            .conn
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .unwrap();
        let fk: i64 = db
            .conn
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))
            .unwrap();
        let busy: i64 = db
            .conn
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .unwrap();
        assert_eq!((mode.as_str(), fk, busy), ("wal", 1, 5000));
    }

    #[test]
    fn newer_schema_is_refused() {
        let (dir, db) = fresh();
        db.conn.pragma_update(None, "user_version", 99).unwrap();
        drop(db);
        let err = Db::open(&dir.path().join("metadata.db"), 5000)
            .err()
            .unwrap();
        assert!(err.to_string().contains("newer"), "{err}");
    }

    #[test]
    fn sources_add_list_get() {
        let (_dir, db) = fresh();
        let s = db.add_source("Tokio", "https://docs.rs/tokio").unwrap();
        assert_eq!(s.status, SourceStatus::Pending);
        assert!(s.id.starts_with("src_"));
        assert!(s.created_at.ends_with('Z') && s.created_at.contains('T'));
        assert_eq!(db.list_sources().unwrap(), vec![s.clone()]);
        assert_eq!(db.get_source(&s.id).unwrap(), s);
        assert_eq!(db.source_counts(&s.id).unwrap(), (0, 0));
        assert_eq!(db.last_crawl(&s.id).unwrap(), None);
    }

    #[test]
    fn duplicate_and_missing_sources_have_clear_errors() {
        let (_dir, db) = fresh();
        db.add_source("A", "https://a.test/").unwrap();
        assert!(matches!(
            db.add_source("B", "https://a.test/"),
            Err(RefDeskError::SourceAlreadyExists(_))
        ));
        assert!(matches!(
            db.get_source("src_nope"),
            Err(RefDeskError::SourceNotFound(_))
        ));
    }

    #[test]
    fn journal_tracks_incomplete_operations() {
        let (_dir, db) = fresh();
        let s = db.add_source("A", "https://a.test/").unwrap();
        let op = db.start_operation("index", Some(&s.id)).unwrap();
        let open = db.incomplete_operations().unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(
            (open[0].id.as_str(), open[0].status.as_str()),
            (op.as_str(), "pending")
        );
        db.set_operation_status(&op, OpStatus::IndexCommitted, None)
            .unwrap();
        assert_eq!(
            db.incomplete_operations().unwrap()[0].status,
            "index_committed"
        );
        db.set_operation_status(&op, OpStatus::Completed, None)
            .unwrap();
        assert!(db.incomplete_operations().unwrap().is_empty());
        assert!(
            db.set_operation_status("op_missing", OpStatus::Failed, None)
                .is_err()
        );
    }

    #[test]
    fn crawl_runs_record_errors_and_finish_partial() {
        let (_dir, db) = fresh();
        let s = db.add_source("A", "https://a.test/").unwrap();
        let run = db.start_crawl_run(&s.id).unwrap();
        assert_eq!(db.last_crawl(&s.id).unwrap().unwrap().status, "running");
        db.record_crawl_error(&run, "https://a.test/x", "HTTP 500")
            .unwrap();
        db.record_crawl_error(&run, "https://a.test/x", "HTTP 500")
            .unwrap(); // same URL twice still gets distinct IDs
        let stats = CrawlStats {
            discovered: 3,
            processed: 2,
            failed: 1,
        };
        db.finish_crawl_run(&run, &stats).unwrap();
        let last = db.last_crawl(&s.id).unwrap().unwrap();
        assert_eq!(
            (
                last.status.as_str(),
                last.pages_discovered,
                last.pages_processed,
                last.pages_failed
            ),
            ("partial", 3, 2, 1)
        );
        let errors: u64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM crawl_errors WHERE crawl_run_id = ?1",
                [&run],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(errors, 2);
        assert!(db.finish_crawl_run("run_missing", &stats).is_err());
    }

    #[test]
    fn read_only_reads_but_cannot_write() {
        let (dir, db) = fresh();
        db.add_source("A", "https://a.test/").unwrap();
        // With the writer still open (shared WAL files exist)...
        let ro = Db::open_read_only(&dir.path().join("metadata.db"), 5000).unwrap();
        assert_eq!(ro.list_sources().unwrap().len(), 1);
        assert!(ro.add_source("B", "https://b.test/").is_err());
        drop((ro, db));
        // ...and after every connection closed and SQLite cleaned up -wal/-shm (the usual `serve` case).
        let ro = Db::open_read_only(&dir.path().join("metadata.db"), 5000).unwrap();
        assert_eq!(ro.list_sources().unwrap().len(), 1);
        assert!(Db::open_read_only(&dir.path().join("missing.db"), 5000).is_err());
    }
}
