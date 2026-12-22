//! Read-only MCP server (spec §11). Exactly five tools, each a thin adapter over
//! [`SearchService`] or a read-only [`Db`]. This crate does not depend on `refdesk-indexer`,
//! so it has no way to crawl, write, refresh or remove anything.

use std::sync::{Arc, Mutex, MutexGuard};

use refdesk_core::{Config, RefDeskError};
use refdesk_search::SearchService;
use refdesk_storage::Db;
use rmcp::handler::server::common::schema_for_input;
use rmcp::handler::server::{router::tool::ToolRouter, wrapper::Parameters};
use rmcp::model::JsonObject;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SearchDocsArgs {
    /// What to search for, in natural language or keywords.
    pub query: String,
    /// Only search this source (an id from `list_sources`).
    pub source_id: Option<String>,
    /// Number of results: default 5, at most 20.
    pub limit: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetChunkArgs {
    /// A `chunk_id` from `search_docs`.
    pub chunk_id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct GetDocumentArgs {
    /// A `document_id` from `search_docs` or `get_chunk`.
    pub document_id: String,
    /// Character offset (Unicode scalar values) to start from: default 0. Use `next_offset`.
    pub offset: Option<i64>,
    /// Characters to return: default 8000, capped by the server.
    pub max_chars: Option<i64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct SourceStatusArgs {
    /// A source id from `list_sources`.
    pub source_id: String,
}

#[derive(Clone)]
pub struct RefDeskServer {
    cfg: Arc<Config>,
    db: Arc<Mutex<Db>>,
    // Opened on first use: the server can start before anything is indexed, and
    // `list_sources` still works then.
    search: Arc<Mutex<Option<Arc<SearchService>>>>,
    tool_router: ToolRouter<Self>,
}

/// A tool result: the JSON value on success, a readable tool error otherwise, so the client
/// sees the message and can adjust (§11.1). Not a protocol error.
fn respond<T: Serialize>(r: refdesk_core::Result<T>) -> CallToolResult {
    match r.and_then(|v| {
        serde_json::to_value(v).map_err(|e| RefDeskError::SearchFailed(e.to_string()))
    }) {
        Ok(v) => CallToolResult::structured(v),
        Err(e) => CallToolResult::error(vec![ContentBlock::text(e.to_string())]),
    }
}

/// Decode tool arguments ourselves: rmcp's own decoding turns a wrong type or a missing field
/// into a protocol error the model never sees. The typed schema is still advertised (`schema`).
fn args<T: DeserializeOwned>(raw: JsonObject) -> refdesk_core::Result<T> {
    serde_json::from_value(Value::Object(raw))
        .map_err(|e| RefDeskError::InvalidInput(format!("invalid arguments: {e}")))
}

/// The JSON schema of `T`, for `#[tool(input_schema = ...)]`.
fn schema<T: schemars::JsonSchema + 'static>() -> Arc<JsonObject> {
    schema_for_input::<T>().unwrap_or_else(|e| panic!("invalid input schema: {e}"))
}

/// Client integers arrive as i64 so a negative value gets a clear message, not a decode error.
fn non_negative(name: &str, v: Option<i64>) -> refdesk_core::Result<Option<usize>> {
    v.map(|n| {
        usize::try_from(n)
            .map_err(|_| RefDeskError::InvalidInput(format!("{name} must not be negative")))
    })
    .transpose()
}

impl RefDeskServer {
    /// Opens the metadata database read-only; fails if nothing has been set up yet.
    pub fn open(cfg: Config) -> refdesk_core::Result<Self> {
        let db = Db::open_read_only(
            &cfg.data_dir.join("metadata.db"),
            cfg.storage.sqlite_busy_timeout_ms,
        )?;
        Ok(Self {
            cfg: Arc::new(cfg),
            db: Arc::new(Mutex::new(db)),
            search: Arc::default(),
            tool_router: Self::tool_router(),
        })
    }

    fn db(&self) -> MutexGuard<'_, Db> {
        // A read-only connection holds no partial state worth refusing after a panic.
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn search_service(&self) -> refdesk_core::Result<Arc<SearchService>> {
        let mut slot = self.search.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(s) = &*slot {
            return Ok(s.clone());
        }
        let s = Arc::new(SearchService::open(&self.cfg)?);
        *slot = Some(s.clone());
        Ok(s)
    }

    /// §11.7 shape.
    fn source_status(&self, source_id: &str) -> refdesk_core::Result<Value> {
        let db = self.db();
        let s = db.get_source(source_id)?;
        let (document_count, chunk_count) = db.source_counts(&s.id)?;
        let last_crawl = db.last_crawl(&s.id)?.map(|c| {
            json!({
                "status": c.status,
                "pages_discovered": c.pages_discovered,
                "pages_processed": c.pages_processed,
                "pages_failed": c.pages_failed,
            })
        });
        Ok(json!({
            "source_id": s.id,
            "name": s.name,
            "status": s.status.as_str(),
            "last_indexed_at": s.last_indexed_at,
            "imported_at": s.imported_at,
            "document_count": document_count,
            "chunk_count": chunk_count,
            "last_crawl": last_crawl,
        }))
    }

    fn page(&self, a: GetDocumentArgs) -> refdesk_core::Result<refdesk_search::DocumentPage> {
        let offset = non_negative("offset", a.offset)?.unwrap_or(0);
        let max_chars = non_negative("max_chars", a.max_chars)?;
        self.search_service()?
            .get_document(&a.document_id, offset, max_chars)
    }
}

// ponytail: tools run SQLite/Tantivy reads inline on the runtime; each takes milliseconds on a
// local index. Move them to spawn_blocking if a slow disk ever stalls concurrent requests.
#[tool_router]
impl RefDeskServer {
    #[tool(
        description = "Search the indexed documentation. Returns at most 20 results (default 5), at most 2 per document, each with a snippet of up to 1,200 characters plus document_id and chunk_id. Use get_chunk or get_document for full text.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false),
        input_schema = schema::<SearchDocsArgs>()
    )]
    fn search_docs(&self, Parameters(raw): Parameters<JsonObject>) -> CallToolResult {
        respond(args::<SearchDocsArgs>(raw).and_then(|a| {
            let limit = non_negative("limit", a.limit)?;
            self.search_service()?
                .search(&a.query, a.source_id.as_deref(), limit)
        }))
    }

    #[tool(
        description = "Get one complete chunk by chunk_id, with its document and source.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false),
        input_schema = schema::<GetChunkArgs>()
    )]
    fn get_chunk(&self, Parameters(raw): Parameters<JsonObject>) -> CallToolResult {
        respond(
            args::<GetChunkArgs>(raw).and_then(|a| self.search_service()?.get_chunk(&a.chunk_id)),
        )
    }

    #[tool(
        description = "Get a page of a document's text. offset and max_chars count Unicode characters; max_chars defaults to 8000. When truncated is true, call again with offset = next_offset.",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false),
        input_schema = schema::<GetDocumentArgs>()
    )]
    fn get_document(&self, Parameters(raw): Parameters<JsonObject>) -> CallToolResult {
        respond(args(raw).and_then(|a| self.page(a)))
    }

    #[tool(
        description = "List the documentation sources: id, name, base URL, status, when each was last indexed, and imported_at (set when the source came from an offline pack rather than a crawl; null otherwise).",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    fn list_sources(&self) -> CallToolResult {
        // §11.6 shape.
        respond(self.db().list_sources().map(|all| {
            let total = all.len();
            let sources: Vec<_> = all
                .into_iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "name": s.name,
                        "base_url": s.base_url,
                        "status": s.status.as_str(),
                        "last_indexed_at": s.last_indexed_at,
                        "imported_at": s.imported_at,
                    })
                })
                .collect();
            json!({ "sources": sources, "total": total })
        }))
    }

    #[tool(
        description = "Indexing status of one source: document and chunk counts, the last crawl's results, and imported_at (set when the source came from an offline pack; its content is as old as last_indexed_at).",
        annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true, open_world_hint = false),
        input_schema = schema::<SourceStatusArgs>()
    )]
    fn get_source_status(&self, Parameters(raw): Parameters<JsonObject>) -> CallToolResult {
        respond(args::<SourceStatusArgs>(raw).and_then(|a| self.source_status(&a.source_id)))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for RefDeskServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("refdesk", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Read-only search over locally indexed documentation. Use it before answering \
             questions about a library, framework or API. Start with search_docs, then \
             get_chunk or get_document for full text. Indexing happens outside this server, \
             through the refdesk CLI.",
            )
    }
}

/// Serve MCP over stdio until the client disconnects. stdout carries only the protocol;
/// the caller must send logs to stderr.
pub fn serve(cfg: Config) -> std::io::Result<()> {
    let server = RefDeskServer::open(cfg).map_err(std::io::Error::other)?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let running = server
                .serve(rmcp::transport::stdio())
                .await
                .map_err(std::io::Error::other)?;
            running.waiting().await.map_err(std::io::Error::other)?;
            Ok(())
        })
}

#[cfg(test)]
mod tests;
