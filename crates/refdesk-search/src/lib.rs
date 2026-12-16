//! Read-only search and retrieval (spec §10, §11.3–11.5). The CLI `search`/`get` commands and
//! the MCP server both go through [`SearchService`], so every limit is enforced in one place.
//! This crate has no writer: it opens SQLite read-only and Tantivy through an `IndexReader`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use refdesk_core::{Config, RefDeskError, Result};
use refdesk_storage::Db;
use serde::Serialize;
use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, TermQuery};
use tantivy::schema::{Field, IndexRecordOption, Value};
use tantivy::snippet::SnippetGenerator;
use tantivy::{Index, IndexReader, ReloadPolicy, TantivyDocument, Term};

/// Field boosts: a title or heading match outranks a passing mention in the body.
/// Checked by the `relevance_sanity` test.
const TITLE_BOOST: f32 = 3.0;
const HEADING_BOOST: f32 = 2.0;

/// Hits fetched per requested result, so the per-document cap can still fill `limit` slots.
// ponytail: fixed over-fetch; a doc owning more than OVERFETCH*limit top hits can leave slots empty.
const OVERFETCH: usize = 10;

/// `get_document` page size when the caller gives none (§11.5).
const DEFAULT_DOCUMENT_CHARS: usize = 8000;

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub document_id: String,
    pub chunk_id: String,
    pub source_id: String,
    pub title: String,
    pub url: String,
    pub heading: Option<String>,
    pub snippet: String,
    /// BM25 rank value, not a confidence.
    pub score: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub total_results: usize,
    pub results: Vec<SearchResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChunkResponse {
    pub chunk_id: String,
    pub document_id: String,
    pub source_id: String,
    pub title: String,
    pub url: String,
    pub heading: Option<String>,
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentPage {
    pub document_id: String,
    pub title: String,
    pub url: String,
    pub content: String,
    pub offset: usize,
    pub returned_chars: usize,
    pub truncated: bool,
    pub next_offset: Option<usize>,
}

struct Fields {
    chunk_id: Field,
    document_id: Field,
    source_id: Field,
    title: Field,
    url: Field,
    heading: Field,
    content: Field,
}

pub struct SearchService {
    // rusqlite connections are not Sync; one mutex keeps the service shareable across threads.
    db: Mutex<Db>,
    index: Index,
    reader: IndexReader,
    loaded_generation: AtomicU64,
    f: Fields,
    default_limit: usize,
    max_limit: usize,
    per_document: usize,
    snippet_chars: usize,
    document_chars: usize,
}

fn search_failed(e: impl std::fmt::Display) -> RefDeskError {
    RefDeskError::SearchFailed(e.to_string())
}

fn unavailable(e: impl std::fmt::Display) -> RefDeskError {
    RefDeskError::IndexUnavailable(e.to_string())
}

impl SearchService {
    /// Open the data dir read-only. Never creates, migrates or writes anything.
    pub fn open(cfg: &Config) -> Result<Self> {
        let db = Db::open_read_only(
            &cfg.data_dir.join("metadata.db"),
            cfg.storage.sqlite_busy_timeout_ms,
        )?;
        // Generation first: the reader opened next is at least that new.
        let generation = db.generation()?;
        let index_dir = cfg.data_dir.join("index");
        // ponytail: a reader can't attach before the first commit; phase 7 may want to wait instead.
        if !index_dir.join("meta.json").exists() {
            return Err(unavailable(
                "nothing indexed yet; run `refdesk index <source-id>` first",
            ));
        }
        let index = Index::open_in_dir(index_dir).map_err(unavailable)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(unavailable)?;
        let schema = index.schema();
        let field = |n: &str| schema.get_field(n).map_err(unavailable);
        let f = Fields {
            chunk_id: field("chunk_id")?,
            document_id: field("document_id")?,
            source_id: field("source_id")?,
            title: field("title")?,
            url: field("url")?,
            heading: field("heading")?,
            content: field("content")?,
        };
        Ok(Self {
            db: Mutex::new(db),
            index,
            reader,
            loaded_generation: AtomicU64::new(generation),
            f,
            default_limit: cfg.search.default_limit,
            max_limit: cfg.search.max_limit,
            per_document: cfg.search.max_results_per_document,
            snippet_chars: cfg.search.snippet_max_chars,
            document_chars: cfg.mcp.document_max_chars,
        })
    }

    fn db(&self) -> MutexGuard<'_, Db> {
        // A read-only connection holds no partial state worth refusing after a panic.
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Reload the reader when a writer has committed a newer generation (§6.4). If the reload
    /// fails, keep serving the previous reader and retry on the next search.
    fn refresh_reader(&self) -> Result<()> {
        let current = self.db().generation()?;
        if current > self.loaded_generation.load(Ordering::Acquire) {
            match self.reader.reload() {
                Ok(()) => self.loaded_generation.store(current, Ordering::Release),
                Err(e) => tracing::warn!(
                    error = %e,
                    generation = current,
                    "index reader reload failed; serving the previous generation"
                ),
            }
        }
        Ok(())
    }

    pub fn search(
        &self,
        query: &str,
        source_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<SearchResponse> {
        let text = query.trim();
        if text.is_empty() {
            return Err(RefDeskError::InvalidInput("query must not be empty".into()));
        }
        let limit = match limit {
            None => self.default_limit,
            Some(0) => {
                return Err(RefDeskError::InvalidInput(
                    "limit must be at least 1".into(),
                ));
            }
            Some(n) => n.min(self.max_limit),
        };
        self.refresh_reader()?;

        let f = &self.f;
        let mut parser = QueryParser::for_index(&self.index, vec![f.title, f.heading, f.content]);
        parser.set_field_boost(f.title, TITLE_BOOST);
        parser.set_field_boost(f.heading, HEADING_BOOST);
        // Lenient: natural-language text such as "what is foo: bar?" must not fail on syntax.
        let (parsed, _) = parser.parse_query_lenient(text);
        let query: Box<dyn Query> = match source_id {
            Some(src) => Box::new(BooleanQuery::new(vec![
                (Occur::Must, parsed),
                (
                    Occur::Must,
                    Box::new(TermQuery::new(
                        Term::from_field_text(f.source_id, src),
                        IndexRecordOption::Basic,
                    )),
                ),
            ])),
            None => parsed,
        };

        let searcher = self.reader.searcher();
        let hits = searcher
            .search(
                &query,
                &TopDocs::with_limit(limit * OVERFETCH).order_by_score(),
            )
            .map_err(search_failed)?;
        let mut snippets =
            SnippetGenerator::create(&searcher, &*query, f.content).map_err(search_failed)?;
        snippets.set_max_num_chars(self.snippet_chars);

        let mut per_doc: HashMap<String, usize> = HashMap::new();
        let mut results = Vec::with_capacity(limit);
        for (score, addr) in hits {
            if results.len() == limit {
                break;
            }
            let d: TantivyDocument = searcher.doc(addr).map_err(search_failed)?;
            let get = |field| {
                d.get_first(field)
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let (document_id, chunk_id) = (get(f.document_id), get(f.chunk_id));
            if document_id.is_empty() || chunk_id.is_empty() {
                // Every result must carry both IDs; a gap means the index and schema drifted.
                return Err(unavailable(
                    "index entry without chunk_id/document_id; run `refdesk doctor --repair`",
                ));
            }
            let seen = per_doc.entry(document_id.clone()).or_default();
            if *seen >= self.per_document {
                continue;
            }
            *seen += 1;
            let heading = get(f.heading);
            results.push(SearchResult {
                document_id,
                chunk_id,
                source_id: get(f.source_id),
                title: get(f.title),
                url: get(f.url),
                heading: (!heading.is_empty()).then_some(heading),
                snippet: snippet(&snippets, &get(f.content), self.snippet_chars),
                score,
            });
        }
        Ok(SearchResponse {
            query: text.to_string(),
            total_results: results.len(),
            results,
        })
    }

    /// One complete chunk, straight from SQLite (the canonical store). No snippet truncation.
    pub fn get_chunk(&self, chunk_id: &str) -> Result<ChunkResponse> {
        let r = self.db().get_chunk(chunk_id)?;
        Ok(ChunkResponse {
            chunk_id: r.chunk.id,
            document_id: r.chunk.document_id,
            source_id: r.chunk.source_id,
            title: r.title,
            url: r.url,
            heading: r.chunk.heading,
            content: r.chunk.content,
        })
    }

    /// One page of a document. `offset` and `max_chars` count Unicode scalar values.
    /// An offset at or past the end returns empty content with `truncated: false`.
    pub fn get_document(
        &self,
        document_id: &str,
        offset: usize,
        max_chars: Option<usize>,
    ) -> Result<DocumentPage> {
        let max = match max_chars {
            None => DEFAULT_DOCUMENT_CHARS.min(self.document_chars),
            Some(0) => {
                return Err(RefDeskError::InvalidInput(
                    "max_chars must be at least 1".into(),
                ));
            }
            Some(n) => n.min(self.document_chars),
        };
        let d = self.db().get_document(document_id)?;
        let (content, returned_chars) = char_slice(&d.content, offset, max);
        let truncated = offset + returned_chars < d.content.chars().count();
        Ok(DocumentPage {
            document_id: d.id,
            title: d.title,
            url: d.url,
            content: content.to_string(),
            offset,
            returned_chars,
            truncated,
            next_offset: truncated.then_some(offset + returned_chars),
        })
    }
}

/// A match-centered fragment, or the chunk's opening when the match was only in title/heading.
/// Always at most `max` chars, cut on char boundaries.
fn snippet(generator: &SnippetGenerator, content: &str, max: usize) -> String {
    let s = generator.snippet(content);
    let text = if s.fragment().trim().is_empty() {
        content
    } else {
        s.fragment()
    };
    char_slice(text, 0, max).0.to_string()
}

/// Up to `max` chars of `s` starting at char `start`, plus how many chars were returned.
/// Char offsets become byte positions via `char_indices`, so a multi-byte char is never split.
pub fn char_slice(s: &str, start: usize, max: usize) -> (&str, usize) {
    let mut bounds = s
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(s.len()));
    let Some(b0) = bounds.by_ref().nth(start) else {
        return ("", 0);
    };
    let mut end = b0;
    let mut n = 0;
    for b in bounds.take(max) {
        end = b;
        n += 1;
    }
    (&s[b0..end], n)
}

#[cfg(test)]
mod tests;
