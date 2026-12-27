# RefDesk — Technical Specification

**Version:** 3.0.0
**Status:** Architecture specification
**Project name:** RefDesk (working name; availability not verified)
**Language:** Rust
**License:** MIT or Apache-2.0
**Deployment:** Local-first native executable
**Primary interfaces:** CLI and Model Context Protocol (MCP)

> A local reference desk for your documentation. Search and retrieve technical docs through MCP.

---

# 1. Project Overview

## 1.1 What is RefDesk?

RefDesk is a local-first documentation indexing and retrieval system written in Rust.

It transforms documentation websites and other supported documentation sources into a searchable local knowledge base, then exposes that knowledge through the Model Context Protocol (MCP).

Developers can connect RefDesk to compatible AI coding assistants and let them retrieve relevant documentation when needed.

RefDesk aims to provide:

- Local documentation indexing.
- Full-text search.
- Structured document retrieval.
- MCP integration.
- Low-resource operation.
- Cross-platform support.
- No mandatory hosted service.

## 1.2 The Problem

AI coding assistants often depend on incomplete or outdated knowledge of libraries and frameworks.

Developers encounter several problems:

- Documentation websites contain too much information to provide manually.
- AI assistants may generate answers using outdated APIs.
- Repeated web searches introduce latency.
- Documentation is distributed across multiple websites.
- Hosted documentation services may require accounts or external infrastructure.
- Large documentation pages are expensive to pass into AI context.

## 1.3 The Solution

RefDesk creates a local searchable documentation index.

The workflow:

1. Register a documentation source.
2. Discover accessible documentation pages.
3. Crawl and download HTML content.
4. Extract meaningful content.
5. Normalize content into Markdown.
6. Split documents into searchable chunks.
7. Store canonical content and metadata in SQLite.
8. Build a Tantivy search index.
9. Expose search and retrieval through MCP.
10. Allow AI clients to retrieve relevant documentation.

## 1.4 Core Differentiator

RefDesk combines:

- A native Rust executable.
- Local-first storage.
- Full-text search.
- Bounded MCP responses.
- Read-only MCP access.
- CLI-controlled indexing.
- No required Docker, Python, or hosted backend.

---

# 2. Product Scope

## 2.1 V1 Goals

The first release should:

- Index public HTML documentation websites.
- Discover pages through sitemaps and internal links.
- Extract useful documentation content.
- Preserve headings, paragraphs, lists, links, and code blocks.
- Chunk content for efficient retrieval.
- Store metadata and content in SQLite.
- Search through Tantivy.
- Expose five MCP tools.
- Support multiple documentation sources.
- Provide CLI-based source management.
- Run on Windows, Linux, and macOS.

## 2.2 Non-Goals

The initial release will not include:

- Hosted cloud indexing.
- User accounts or authentication systems.
- Distributed crawling.
- Browser automation.
- JavaScript rendering.
- Private documentation authentication.
- AI-generated summaries.
- Mandatory vector embeddings.
- Graphical user interface.
- MCP-triggered indexing.
- Automatic background crawling.

These features may be considered after the initial release.

---

# 3. Target Users and Use Cases

## 3.1 Target Users

- Software developers.
- AI coding assistant users.
- Open-source maintainers.
- Engineering teams.
- Developers working with multiple frameworks.
- Users who want offline access to previously indexed documentation.

## 3.2 Use Cases

### Framework Documentation

Index documentation for frameworks and libraries such as Rust, Tokio, React, Django, Laravel, and Next.js.

### Project Documentation

Index a project's documentation website and make it available to an AI coding assistant.

### Local Documentation Search

Search previously indexed content without requesting the original website again.

### Multiple Sources

Maintain separate documentation sources in one local installation.

### AI Context Retrieval

Allow an AI assistant to search for a relevant section, retrieve its complete chunk, and request additional document content when needed.

---

# 4. Technology Stack

| Component | Technology | Responsibility |
|---|---|---|
| Programming language | Rust | Core implementation |
| Async runtime | Tokio | Asynchronous tasks |
| HTTP client | Reqwest | Fetching pages |
| HTML parser | Scraper | HTML extraction |
| Content normalization | Custom Rust module | Markdown normalization |
| Search engine | Tantivy | Full-text indexing and ranking |
| Metadata database | SQLite | Documents, chunks, sources, crawl history |
| SQLite integration | rusqlite | Database access |
| Serialization | Serde | Configuration and data structures |
| CLI | Clap | Command-line interface |
| MCP | rmcp | MCP server |
| Logging | tracing | Structured logging |
| Error handling | thiserror, anyhow | Error management |
| Testing | Rust test framework, tempfile | Automated tests |

Dependencies should use maintained stable versions. Pin versions in the lockfile and validate API compatibility during implementation.

---

# 5. System Architecture

## 5.1 High-Level Architecture

```mermaid
flowchart TD
    A[Documentation Sources] --> B[URL Discovery]
    B --> C[HTTP Crawler]
    C --> D[HTML Extractor]
    D --> E[Markdown Normalizer]
    E --> F[Chunker]

    F --> G[(SQLite)]
    F --> H[Tantivy Index]

    I[CLI] --> B
    I --> F
    I --> G
    I --> H

    J[MCP Client] --> K[Read-only MCP Server]
    K --> L[Search Service]
    K --> M[Retrieval Service]

    L --> H
    L --> G
    M --> G
```

## 5.2 Architecture Layers

### CLI Layer

Responsibilities:

- Parse command-line arguments.
- Register and remove sources.
- Start indexing and refreshing.
- Acquire the exclusive writer lock.
- Display progress.
- Report operation results.

### Discovery Layer

Responsibilities:

- Discover sitemap locations.
- Parse sitemap files.
- Discover internal links.
- Normalize and validate URLs.
- Deduplicate URLs.

### Crawler Layer

Responsibilities:

- Fetch permitted pages.
- Apply timeouts.
- Limit concurrency.
- Retry transient failures.
- Enforce response-size limits.
- Respect robots.txt.

### Extraction Layer

Responsibilities:

- Parse HTML.
- Identify main documentation content.
- Remove irrelevant page elements.
- Preserve useful document structure.
- Normalize content into Markdown.

### Chunking Layer

Responsibilities:

- Split content into searchable sections.
- Preserve heading context.
- Apply chunk size limits.
- Maintain overlap.
- Handle code blocks.

### Storage Layer

Responsibilities:

- Store sources.
- Store documents.
- Store chunks.
- Store crawl runs and errors.
- Manage schema migrations.
- Track index generations.

### Indexing Layer

Responsibilities:

- Define Tantivy schema.
- Add and delete indexed chunks.
- Commit index mutations.
- Coordinate index writer ownership.
- Maintain recoverable index state.

### Search Layer

Responsibilities:

- Parse search queries.
- Execute Tantivy searches.
- Apply source filters.
- Rank results.
- Enforce result limits.
- Generate bounded snippets.

### MCP Layer

Responsibilities:

- Expose five read-only tools.
- Validate arguments.
- Return structured results.
- Keep payloads within defined limits.
- Never trigger index mutations.

---

# 6. Process and Index Ownership

This is a mandatory architectural rule.

Tantivy supports one active writer per index. RefDesk must coordinate index mutations across CLI processes.

## 6.1 Ownership Model

The CLI owns all Tantivy index mutations.

The MCP server only reads the index.

| Process | Reads index | Writes index | Exclusive lock |
|---|---:|---:|---:|
| `serve` | Yes | No | No |
| `search` | Yes | No | No |
| `get` | Yes | No | No |
| `index` | Yes | Yes | Required |
| `refresh` | Yes | Yes | Required |
| `remove` | Yes | Yes | Required |
| `add` | No | No | No |

`add` only registers source metadata in SQLite. It does not create Tantivy entries.

## 6.2 Writer Lock

Use an operating-system-backed exclusive file lock.

Default location:

```text
~/.refdesk/
├── config.toml
├── metadata.db
├── index/
├── locks/
│   └── writer.lock
└── logs/
```

Do not use file existence as the locking mechanism. The lock must be released automatically when its owning process exits.

All index-writing commands must:

1. Request the exclusive lock.
2. Fail clearly if another writer owns it.
3. Perform the complete index mutation.
4. Commit the index update.
5. Update generation metadata.
6. Release the lock.

Expected error:

```text
Error: Another process is currently modifying the RefDesk index.

Wait for the indexing operation to finish, then retry.
```

## 6.3 SQLite Concurrency

Configure:

```sql
PRAGMA journal_mode = WAL;
PRAGMA busy_timeout = 5000;
PRAGMA foreign_keys = ON;
```

Requirements:

- Use short database transactions.
- Handle busy and locked errors.
- Avoid holding write transactions during network crawling.
- Keep metadata updates consistent with index updates.

WAL improves reader/writer coexistence but does not guarantee that every database operation is lock-free.

## 6.4 Index Generation

Store a generation marker in SQLite.

Example:

```text
generation = 12
schema_version = 1
last_commit_at = 2026-12-14T10:00:00Z
```

After a successful index commit, the CLI increments the generation marker.

The MCP server periodically checks the marker or checks it before searching.

When a newer generation is detected:

1. Reopen or reload the Tantivy reader.
2. Confirm that the new reader is usable.
3. Update the server's loaded-generation value.
4. Continue serving searches.

The exact reader-reload mechanism must be verified against the chosen Tantivy version.

## 6.5 Index Consistency and Recovery

SQLite and Tantivy do not share a single atomic transaction.

RefDesk must therefore avoid assuming that a successful SQLite transaction automatically means a successful Tantivy commit, or vice versa.

Use an indexing-operation journal or equivalent recovery metadata.

Suggested operation states:

```text
pending
index_committed
metadata_committed
completed
failed
```

A mutation should:

1. Record an operation as pending.
2. Prepare updated document and chunk data.
3. Apply the Tantivy mutation.
4. Commit the Tantivy writer.
5. Commit the corresponding SQLite metadata transaction.
6. Update the generation marker.
7. Mark the operation completed.

On startup, detect incomplete operations and run a recovery procedure.

The recovery procedure should reconcile the SQLite records and Tantivy index using stable document and chunk IDs. If consistency cannot be established safely, provide a repair command rather than silently serving incorrect results.

For large refreshes, implement a staged or rebuild-and-swap strategy where practical. Do not promise atomic replacement until the implementation has been tested.

## 6.6 MCP Refresh

MCP-triggered refresh is excluded from the initial release.

A future version may introduce:

```bash
refdesk serve --allow-refresh
```

This must remain disabled by default and use the same writer coordination rules.

---

# 7. Data Model

## 7.1 DocumentationSource

```rust
struct DocumentationSource {
    id: String,
    name: String,
    base_url: String,
    created_at: String,
    updated_at: String,
    last_indexed_at: Option<String>,
    status: SourceStatus,
}
```

## 7.2 Document

```rust
struct Document {
    id: String,
    source_id: String,
    url: String,
    title: String,
    content: String,
    content_hash: String,
    indexed_at: Option<String>,
    updated_at: String,
}
```

## 7.3 DocumentChunk

```rust
struct DocumentChunk {
    id: String,
    document_id: String,
    source_id: String,
    chunk_index: u32,
    heading: Option<String>,
    content: String,
    word_count: u32,
}
```

## 7.4 SourceStatus

```rust
enum SourceStatus {
    Pending,
    Crawling,
    Indexed,
    Failed,
    PartiallyIndexed,
}
```

## 7.5 SearchResult

```rust
struct SearchResult {
    document_id: String,
    chunk_id: String,
    source_id: String,
    title: String,
    url: String,
    heading: Option<String>,
    snippet: String,
    score: f32,
}
```

The search score is a ranking value, not a probability or confidence percentage.

---

# 8. Chunking Strategy

Chunking is important for search relevance and MCP context efficiency.

## 8.1 Default Limits

| Setting | Default |
|---|---:|
| Target chunk size | 300 words |
| Minimum chunk size | 50 words |
| Maximum chunk size | 500 words |
| Overlap | 50 words |

## 8.2 Chunking Rules

1. Split primarily by document headings.
2. Preserve heading context.
3. Prefer paragraph boundaries.
4. Keep code blocks whole whenever possible.
5. Split oversized code blocks at safe line boundaries.
6. Apply overlap between adjacent chunks.
7. Merge very small trailing chunks where practical.
8. Store the chunk's position within its document.
9. Preserve source and document identifiers.

## 8.3 Chunk Example

```text
Document: Getting Started

Chunk 1
Heading: Installation
Content: Approximately 300 words

Chunk 2
Heading: Installation
Content: Approximately 300 words
Overlap: Approximately 50 words

Chunk 3
Heading: Configuration
Content: Approximately 250 words
```

The chunking algorithm must be deterministic so the same normalized document and configuration produce predictable chunks.

---

# 9. Database Design

SQLite stores canonical content and metadata. Tantivy stores searchable fields.

## 9.1 Sources

```sql
CREATE TABLE sources (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    base_url TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    last_indexed_at TEXT
);
```

## 9.2 Documents

```sql
CREATE TABLE documents (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    indexed_at TEXT,
    updated_at TEXT NOT NULL,

    UNIQUE(source_id, url),

    FOREIGN KEY(source_id)
        REFERENCES sources(id)
        ON DELETE CASCADE
);
```

## 9.3 Chunks

```sql
CREATE TABLE chunks (
    id TEXT PRIMARY KEY,
    document_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    chunk_index INTEGER NOT NULL,
    heading TEXT,
    content TEXT NOT NULL,
    word_count INTEGER NOT NULL,

    UNIQUE(document_id, chunk_index),

    FOREIGN KEY(document_id)
        REFERENCES documents(id)
        ON DELETE CASCADE,

    FOREIGN KEY(source_id)
        REFERENCES sources(id)
        ON DELETE CASCADE
);
```

## 9.4 Crawl Runs

```sql
CREATE TABLE crawl_runs (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    started_at TEXT NOT NULL,
    completed_at TEXT,
    pages_discovered INTEGER DEFAULT 0,
    pages_processed INTEGER DEFAULT 0,
    pages_failed INTEGER DEFAULT 0,
    status TEXT NOT NULL,

    FOREIGN KEY(source_id)
        REFERENCES sources(id)
        ON DELETE CASCADE
);
```

## 9.5 Crawl Errors

```sql
CREATE TABLE crawl_errors (
    id TEXT PRIMARY KEY,
    crawl_run_id TEXT NOT NULL,
    url TEXT NOT NULL,
    error_message TEXT NOT NULL,
    occurred_at TEXT NOT NULL,

    FOREIGN KEY(crawl_run_id)
        REFERENCES crawl_runs(id)
        ON DELETE CASCADE
);
```

## 9.6 Index Metadata

```sql
CREATE TABLE index_metadata (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
```

## 9.7 Index Operations

```sql
CREATE TABLE index_operations (
    id TEXT PRIMARY KEY,
    operation_type TEXT NOT NULL,
    source_id TEXT,
    status TEXT NOT NULL,
    started_at TEXT NOT NULL,
    completed_at TEXT,
    error_message TEXT
);
```

This table supports detection and recovery of incomplete indexing operations.

## 9.8 Database Requirements

- Enable foreign keys.
- Use schema migrations.
- Add indexes to frequently queried columns.
- Use prepared statements.
- Keep write transactions short.
- Store timestamps consistently in UTC.
- Avoid storing duplicate copies of unnecessary content.

---

# 10. Tantivy Search Index

## 10.1 Schema

| Field | Type | Purpose |
|---|---|---|
| `chunk_id` | STRING | Unique chunk identifier |
| `document_id` | STRING | Parent document |
| `source_id` | STRING | Documentation source |
| `title` | TEXT | Document title |
| `url` | STRING | Canonical page URL |
| `heading` | TEXT | Section heading |
| `content` | TEXT | Searchable chunk content |

## 10.2 Search Strategy

Use Tantivy's BM25 relevance ranking.

Search should consider:

- Document title.
- Section heading.
- Chunk content.

Apply source filtering where requested.

Use field boosts where they improve relevance, and validate the weighting with test queries.

## 10.3 Search Limits

| Setting | Default | Maximum |
|---|---:|---:|
| Results | 5 | 20 |
| Snippet size | 1,200 characters | 1,200 characters |
| Results per document | 2 | 2 |

The server enforces these limits regardless of client input.

## 10.4 Result Formatting

Each result contains:

- `document_id`
- `chunk_id`
- `source_id`
- `title`
- `url`
- `heading`
- `snippet`
- `score`

A search result contains a snippet, not the complete chunk.

---

# 11. MCP Server

## 11.1 Server Rules

The initial MCP server is strictly read-only.

It must:

- Open the existing Tantivy index for reading.
- Read metadata from SQLite.
- Never crawl documentation.
- Never update the index.
- Never remove a source.
- Never trigger refresh operations.
- Validate all tool arguments.
- Enforce response limits.

## 11.2 Exposed Tools

Exactly five tools are available in the initial release.

| Tool | Purpose |
|---|---|
| `search_docs` | Search documentation |
| `get_chunk` | Retrieve one complete chunk |
| `get_document` | Retrieve paginated document content |
| `list_sources` | List documentation sources |
| `get_source_status` | Retrieve source indexing status |

## 11.3 Tool: search_docs

### Input

```json
{
  "query": "How does authentication work?",
  "source_id": null,
  "limit": 5
}
```

### Parameters

| Parameter | Type | Required | Default |
|---|---|---|---|
| `query` | string | Yes | — |
| `source_id` | string or null | No | null |
| `limit` | integer | No | 5 |

Maximum `limit`: 20.

### Output

```json
{
  "query": "How does authentication work?",
  "total_results": 3,
  "results": [
    {
      "document_id": "doc_123",
      "chunk_id": "chunk_456",
      "source_id": "source_001",
      "title": "Authentication",
      "url": "https://example.com/docs/auth",
      "heading": "Token Authentication",
      "snippet": "The authentication middleware validates incoming tokens...",
      "score": 9.15
    }
  ]
}
```

Rules:

- Maximum 20 results.
- Maximum two results per document.
- Maximum 1,200 characters per snippet.
- Always include document and chunk IDs.
- Never return complete chunk content.

## 11.4 Tool: get_chunk

Retrieves a complete indexed chunk.

### Input

```json
{
  "chunk_id": "chunk_456"
}
```

### Output

```json
{
  "chunk_id": "chunk_456",
  "document_id": "doc_123",
  "source_id": "source_001",
  "title": "Authentication",
  "url": "https://example.com/docs/auth",
  "heading": "Token Authentication",
  "content": "Complete normalized chunk content..."
}
```

Rules:

- Return exactly one chunk.
- Return complete stored content.
- Do not apply search snippet truncation.
- Return a clear not-found error for unknown IDs.

## 11.5 Tool: get_document

Retrieves a document with pagination.

### Input

```json
{
  "document_id": "doc_123",
  "offset": 0,
  "max_chars": 8000
}
```

### Parameters

| Parameter | Type | Default | Description |
|---|---|---:|---|
| `document_id` | string | Required | Document ID |
| `offset` | integer | 0 | Character offset |
| `max_chars` | integer | 8000 | Maximum content characters |

### Output

```json
{
  "document_id": "doc_123",
  "title": "Authentication",
  "url": "https://example.com/docs/auth",
  "content": "Document content...",
  "offset": 0,
  "returned_chars": 8000,
  "truncated": true,
  "next_offset": 8000
}
```

When the document is complete:

```json
{
  "truncated": false,
  "next_offset": null
}
```

Rules:

- Default page size: 8,000 characters.
- Enforce a server-side maximum page size.
- Define offsets using Unicode scalar-value positions.
- Convert offsets safely to UTF-8 byte positions internally.
- Return `next_offset` only when more content exists.
- Reject negative offsets.
- Reject invalid limits.
- Return a clear not-found error for unknown documents.

## 11.6 Tool: list_sources

### Input

```json
{}
```

### Output

```json
{
  "sources": [
    {
      "id": "source_001",
      "name": "Rust Documentation",
      "base_url": "https://doc.rust-lang.org",
      "status": "indexed",
      "last_indexed_at": "2026-12-14T10:00:00Z",
      "imported_at": null
    }
  ],
  "total": 1
}
```

`imported_at` is null for a crawled source. For a source loaded with `refdesk pack import` (phase 9), it holds the import time, and the content is as old as `last_indexed_at`. The next successful refresh clears it.

## 11.7 Tool: get_source_status

### Input

```json
{
  "source_id": "source_001"
}
```

### Output

```json
{
  "source_id": "source_001",
  "name": "Rust Documentation",
  "status": "indexed",
  "last_indexed_at": "2026-12-14T10:00:00Z",
  "imported_at": null,
  "document_count": 120,
  "chunk_count": 850,
  "last_crawl": {
    "status": "completed",
    "pages_discovered": 125,
    "pages_processed": 120,
    "pages_failed": 5
  }
}
```

---

# 12. CLI Design

The CLI is the only interface for index management in the initial release.

Executable name:

```bash
refdesk
```

## 12.1 Commands

| Command | Description |
|---|---|
| `add` | Register a source |
| `remove` | Remove a source and its indexed content |
| `sources` | List sources |
| `index` | Perform initial indexing |
| `refresh` | Re-crawl and update a source |
| `search` | Search indexed content |
| `get` | Retrieve a document or chunk |
| `status` | Display source status |
| `serve` | Start read-only MCP server |
| `doctor` | Diagnose installation and storage |
| `version` | Display version |

## 12.2 Register a Source

```bash
refdesk add https://docs.rs/tokio
```

With a custom name:

```bash
refdesk add https://docs.rs/tokio --name "Tokio Documentation"
```

This registers metadata only.

## 12.3 Initial Indexing

```bash
refdesk index <source-id>
```

Process:

1. Acquire writer lock.
2. Validate source.
3. Start crawl run.
4. Discover URLs.
5. Crawl permitted pages.
6. Extract content.
7. Normalize Markdown.
8. Generate chunks.
9. Prepare metadata changes.
10. Update Tantivy.
11. Commit the index.
12. Commit metadata.
13. Update generation marker.
14. Mark the operation completed.
15. Release writer lock.

## 12.4 Refresh

```bash
refdesk refresh <source-id>
```

Refresh should:

- Discover current pages.
- Compare content hashes.
- Avoid unnecessary updates to unchanged documents.
- Update changed documents and chunks.
- Remove stale documents according to the crawl policy.
- Update indexing metadata.
- Commit the new index generation.

A partial crawl must be reported as partial. Do not remove previously indexed documents simply because a temporary network failure prevented their rediscovery.

Pages with identical text in one crawl are stored once, under the shortest URL. This applies to initial indexing too.

## 12.5 Remove a Source

```bash
refdesk remove <source-id>
```

This operation requires the exclusive writer lock.

It removes:

- Source metadata.
- Related documents.
- Related chunks.
- Tantivy entries.
- Relevant crawl history according to the retention policy.

The operation must use the recovery mechanism defined in Section 6.

## 12.6 Search

```bash
refdesk search "async runtime"
```

Filter by source:

```bash
refdesk search "async runtime" --source <source-id>
```

Limit results:

```bash
refdesk search "async runtime" --limit 10
```

## 12.7 Retrieve Content

Retrieve a document:

```bash
refdesk get document <document-id>
```

Retrieve a chunk:

```bash
refdesk get chunk <chunk-id>
```

## 12.8 Start the MCP Server

```bash
refdesk serve
```

The server opens the index read-only and exposes the five MCP tools.

## 12.9 Sync a Project

```bash
refdesk sync [--lock <path>] [--all | --only <crates>] [--dry-run]
```

Indexes the docs for the packages in `Cargo.lock`, `package-lock.json` and `uv.lock` that aren't indexed yet, direct dependencies by default. Crates use docs.rs; npm and Python packages use the built-in catalog (§12.11), and unknown ones are listed. It holds the writer lock for the whole run. Each site is a normal `index` operation (§12.3), or a pack import when the catalog has a pack; a pack that fails its checks is not imported, and the site is crawled. It never removes a source, and leaves partially indexed ones to `refresh`.

## 12.10 Connect AI Clients

```bash
refdesk setup [--client <clients>] [--yes]
```

Registers `refdesk serve` with the AI clients it finds and adds a rule telling the agent when to use it. Without `--yes` it only lists the changes. It never replaces an existing entry, and refuses configuration files it can't parse.

## 12.11 Ready-Made Packs

```bash
refdesk pack search <text>
refdesk pack get <name>[@version] [--replace]
```

The catalog is compiled into the binary. An entry names its packages, docs version, URL and license, and may point to a pack in the `refdesk-packs` repository with its size and SHA-256. `pack get` refuses a pack over `storage.pack_max_bytes`, checks the size and hash, runs every `pack import` check and confirms the pack holds the catalog's URL. Only then does it take the writer lock and import. Docs without a clear license have no pack.

---

# 13. Configuration

Default configuration path:

```text
~/.refdesk/config.toml
```

Example:

```toml
[general]
data_dir = "~/.refdesk"
log_level = "info"

[crawler]
max_pages = 5000
max_depth = 10
concurrency = 5
request_timeout_secs = 20
max_retries = 3
delay_between_requests_ms = 250
max_response_bytes = 5242880
respect_robots_txt = true

[chunking]
target_words = 300
min_words = 50
max_words = 500
overlap_words = 50

[search]
default_limit = 5
max_limit = 20
max_results_per_document = 2
snippet_max_chars = 1200

[mcp]
document_max_chars = 8000
reader_reload_interval_secs = 2

[storage]
sqlite_busy_timeout_ms = 5000
```

All settings must be validated at startup.

Invalid values must produce actionable errors.

---

# 14. Crawler Design

## 14.1 URL Discovery

Use this discovery order:

1. Sitemap declared in robots.txt.
2. Common sitemap locations such as `/sitemap.xml`.
3. Internal links found on permitted pages.

Support sitemap index files where practical.

## 14.2 URL Normalization

- Remove URL fragments.
- Normalize hostname casing.
- Resolve relative URLs.
- Remove known tracking parameters.
- Apply a consistent trailing-slash policy.
- Reject unsupported schemes.
- Deduplicate canonical URLs.
- Preserve meaningful query parameters.

## 14.3 Crawl Scope

By default, the crawler should remain within the registered source's permitted host scope.

Define an explicit policy for subdomains rather than assuming every subdomain is safe to crawl.

## 14.4 Resource Controls

- Maximum page count.
- Maximum crawl depth.
- Maximum response size.
- Bounded concurrency.
- Request timeout.
- Bounded retries.
- Redirect limit.
- Delay between requests.
- Supported content-type restrictions.

## 14.5 robots.txt

Respect robots.txt by default.

Do not attempt to bypass access restrictions.

## 14.6 Initial Release Limitations

- HTML pages only.
- No JavaScript execution.
- No browser rendering.
- No login sessions.
- No private documentation authentication.
- No arbitrary external-link crawling.

---

# 15. Content Extraction and Normalization

## 15.1 Extraction Goals

Remove irrelevant page content:

- Navigation.
- Headers and footers.
- Cookie banners.
- Repeated menus.
- Unrelated advertisements.
- Unnecessary page controls.

Preserve:

- Page title.
- Headings.
- Paragraphs.
- Lists.
- Links.
- Tables where practical.
- Code blocks.
- Inline code.
- Useful image alt text.

## 15.2 Normalized Content

Example:

```markdown
# Authentication

## Token Authentication

The application uses token-based authentication.

### Example

```rust
let token = create_token();
```
```

The normalized Markdown is the canonical content used by document retrieval and chunking.

---

# 16. Security and Privacy

## 16.1 SSRF Protection

Because users supply URLs, the crawler must defend against server-side request forgery.

Reject requests to:

- Loopback addresses.
- Private network ranges.
- Link-local addresses.
- Cloud metadata endpoints.
- Unsupported protocols.

Validate resolved IP addresses, including after redirects.

## 16.2 Redirect Validation

- Limit redirect count.
- Validate every redirect destination.
- Enforce source scope.
- Reject prohibited network destinations.
- Do not trust the initial hostname alone.

## 16.3 Resource Limits

Enforce all configured limits for:

- Response bytes.
- Page count.
- Crawl depth.
- Concurrency.
- Timeouts.
- Redirects.
- Retries.
- MCP response sizes.

## 16.4 Local Data Protection

- Keep indexed data local.
- Do not transmit documentation to hosted services.
- Do not collect analytics by default.
- Do not log complete document contents.
- Avoid logging sensitive headers.
- Make storage locations discoverable.
- Make source removal predictable.

## 16.5 MCP Restrictions

The MCP server is read-only.

It cannot:

- Register a source.
- Crawl a source.
- Refresh a source.
- Remove a source.
- Modify indexed content.

---

# 17. Error Handling

Use typed errors for expected application failures.

Example:

```rust
enum RefDeskError {
    SourceNotFound,
    InvalidUrl,
    CrawlFailed,
    ExtractionFailed,
    IndexUnavailable,
    WriterLockUnavailable,
    DatabaseError,
    SearchFailed,
    DocumentNotFound,
    ChunkNotFound,
    InvalidConfiguration,
    RecoveryRequired,
}
```

Provide useful context without exposing sensitive local information.

Examples:

```text
Error: Another process is currently modifying the RefDesk index.
```

```text
Error: Source not found: source_001
```

```text
Error: Unable to open the search index.
Run `refdesk doctor` to diagnose the storage directory.
```

```text
Error: An incomplete indexing operation was detected.
Run `refdesk doctor` to inspect the index state.
```

---

# 18. Logging and Observability

Use tracing for structured logging.

| Level | Purpose |
|---|---|
| ERROR | Operation failure |
| WARN | Recoverable issue |
| INFO | Crawl and indexing progress |
| DEBUG | Component diagnostics |
| TRACE | Detailed development information |

Example:

```text
INFO  Starting crawl source=source_001
INFO  Discovered pages count=120
INFO  Extraction completed documents=115
INFO  Chunking completed chunks=820
INFO  Index commit completed generation=12
```

Never log full document content or sensitive request headers.

---

# 19. Rust Workspace Structure

```text
refdesk/
├── Cargo.toml
├── Cargo.lock
├── README.md
├── LICENSE
├── CONTRIBUTING.md
├── SECURITY.md
├── CHANGELOG.md
├── .gitignore
│
├── crates/
│   ├── refdesk-core/
│   │   └── src/
│   │
│   ├── refdesk-discovery/
│   │   └── src/
│   │
│   ├── refdesk-crawler/
│   │   └── src/
│   │
│   ├── refdesk-extractor/
│   │   └── src/
│   │
│   ├── refdesk-chunker/
│   │   └── src/
│   │
│   ├── refdesk-storage/
│   │   └── src/
│   │
│   ├── refdesk-indexer/
│   │   └── src/
│   │
│   ├── refdesk-search/
│   │   └── src/
│   │
│   ├── refdesk-mcp/
│   │   └── src/
│   │
│   └── refdesk-cli/
│       └── src/
│           └── main.rs
│
├── tests/
│   ├── discovery_tests.rs
│   ├── crawler_tests.rs
│   ├── extraction_tests.rs
│   ├── chunking_tests.rs
│   ├── storage_tests.rs
│   ├── indexing_tests.rs
│   ├── search_tests.rs
│   ├── mcp_tests.rs
│   ├── recovery_tests.rs
│   └── concurrency_tests.rs
│
├── docs/
│   ├── architecture.md
│   ├── storage.md
│   ├── indexing.md
│   ├── mcp-tools.md
│   ├── security.md
│   └── development.md
│
└── examples/
    └── config.toml
```

## 19.1 Crate Responsibilities

| Crate | Responsibility |
|---|---|
| `refdesk-core` | Shared models, types, errors |
| `refdesk-discovery` | Sitemap and link discovery |
| `refdesk-crawler` | HTTP fetching and crawl control |
| `refdesk-extractor` | HTML extraction and Markdown normalization |
| `refdesk-chunker` | Document chunking |
| `refdesk-storage` | SQLite, migrations, metadata |
| `refdesk-indexer` | Tantivy writer and index mutations |
| `refdesk-search` | Read-only search and retrieval |
| `refdesk-mcp` | MCP server and tool definitions |
| `refdesk-cli` | CLI and application orchestration |

Avoid unnecessary abstractions. Keep boundaries aligned with actual responsibilities.

---

# 20. Testing Strategy

## 20.1 Unit Tests

Test:

- URL normalization.
- URL scope validation.
- Redirect validation.
- HTML extraction.
- Markdown normalization.
- Chunk boundaries.
- Chunk overlap.
- Code-block handling.
- Search ranking.
- Snippet truncation.
- MCP argument validation.
- Unicode-safe pagination.

## 20.2 Integration Tests

Test:

- Register a source.
- Crawl a local test website.
- Extract and normalize pages.
- Generate chunks.
- Store metadata.
- Build the Tantivy index.
- Search content.
- Retrieve a chunk.
- Retrieve a paginated document.
- Refresh changed content.
- Remove a source.
- Verify removed content is no longer searchable.

Use local test HTTP servers for deterministic tests.

## 20.3 Concurrency Tests

Mandatory tests:

1. A single writer acquires the exclusive lock.
2. A second writer receives the expected error.
3. The lock is released after successful completion.
4. The lock is released after process termination.
5. MCP searches while indexing is active.
6. MCP never performs index writes.
7. SQLite busy and locked errors are handled.
8. MCP detects generation changes.
9. Reader reload succeeds after a new commit.
10. Interrupted mutations are detected.
11. Recovery reconciles database and index state.

## 20.4 MCP Contract Tests

Verify:

- Exactly five tools are exposed.
- Search defaults to five results.
- Search maximum is twenty.
- Snippets never exceed 1,200 characters.
- Maximum two results per document.
- Every search result includes document and chunk IDs.
- `get_chunk` returns complete content.
- `get_document` respects pagination.
- `get_document` returns correct offsets.
- Unicode characters are not split incorrectly.
- No refresh or mutation tool is exposed.

---

# 21. Performance Targets

These are initial engineering targets, not published benchmark claims.

| Area | Target |
|---|---|
| Startup | Fast local startup |
| Search | Sub-100 ms for a modest local index |
| Memory | Bounded by configured concurrency and index size |
| Crawl concurrency | Configurable |
| Search payload | Bounded by result limits |
| Document retrieval | Paginated |
| Deployment | One native executable |

Benchmark with representative documentation collections before advertising measured performance.

---

# 22. Development Roadmap

## Phase 1 — Foundation

- [ ] Create Rust workspace.
- [ ] Define shared types and errors.
- [ ] Implement configuration.
- [ ] Implement logging.
- [ ] Implement CLI skeleton.
- [ ] Initialize data directory.
- [ ] Add database migrations.

## Phase 2 — Storage and Index Ownership

- [ ] Implement SQLite repositories.
- [ ] Implement Tantivy schema.
- [ ] Implement exclusive writer lock.
- [ ] Implement generation metadata.
- [ ] Implement index-operation journal.
- [ ] Implement read-only index opening.
- [ ] Test writer contention.

## Phase 3 — Discovery and Crawling

- [ ] Implement URL normalization.
- [ ] Implement sitemap discovery.
- [ ] Implement sitemap index handling.
- [ ] Implement internal-link discovery.
- [ ] Implement bounded HTTP crawler.
- [ ] Implement robots.txt handling.
- [ ] Implement SSRF protections.
- [ ] Implement redirect validation.

## Phase 4 — Extraction and Chunking

- [ ] Implement HTML extraction.
- [ ] Implement Markdown normalization.
- [ ] Preserve headings and code blocks.
- [ ] Implement heading-aware chunking.
- [ ] Implement overlap.
- [ ] Add deterministic chunking tests.

## Phase 5 — Indexing and Recovery

- [ ] Implement initial indexing.
- [ ] Implement content hashing.
- [ ] Implement incremental refresh.
- [ ] Implement source removal.
- [ ] Implement index commit handling.
- [ ] Implement operation recovery.
- [ ] Implement index generation updates.

## Phase 6 — Search and Retrieval

- [ ] Implement BM25 search.
- [ ] Implement field weighting.
- [ ] Implement source filtering.
- [ ] Implement per-document limits.
- [ ] Implement bounded snippets.
- [ ] Implement chunk retrieval.
- [ ] Implement document pagination.
- [ ] Implement CLI search and get.

## Phase 7 — MCP

- [ ] Integrate rmcp.
- [ ] Implement `search_docs`.
- [ ] Implement `get_chunk`.
- [ ] Implement `get_document`.
- [ ] Implement `list_sources`.
- [ ] Implement `get_source_status`.
- [ ] Enforce read-only behavior.
- [ ] Implement reader generation checks.
- [ ] Test with compatible MCP clients.

## Phase 8 — Release

- [ ] Complete unit tests.
- [ ] Complete integration tests.
- [ ] Complete recovery tests.
- [ ] Complete concurrency tests.
- [ ] Test Windows.
- [ ] Test Linux.
- [ ] Test macOS.
- [ ] Add CI workflows.
- [ ] Add installation documentation.
- [ ] Add MCP configuration examples.
- [ ] Publish the first release.

---

# 23. V1 Acceptance Criteria

## Core Functionality

- [ ] Users can register documentation websites.
- [ ] Users can index accessible HTML pages.
- [ ] Content is extracted and normalized.
- [ ] Documents are chunked deterministically.
- [ ] SQLite stores canonical content and metadata.
- [ ] Tantivy stores searchable chunks.
- [ ] CLI search works.
- [ ] Refresh updates changed content.
- [ ] Remove deletes source content.

## Index Ownership

- [ ] CLI is the only index writer.
- [ ] MCP server is read-only.
- [ ] `index`, `refresh`, and `remove` acquire the exclusive lock.
- [ ] Concurrent writers fail clearly.
- [ ] SQLite WAL is enabled.
- [ ] SQLite busy timeout is configured.
- [ ] Index generations are tracked.
- [ ] Incomplete mutations can be detected and recovered.

## MCP

- [ ] Exactly five tools are exposed.
- [ ] Search defaults to five results.
- [ ] Search maximum is twenty results.
- [ ] Snippets are limited to 1,200 characters.
- [ ] Maximum two results per document.
- [ ] Search results contain document and chunk IDs.
- [ ] Complete chunk retrieval works.
- [ ] Document pagination works.
- [ ] Default document page size is 8,000 characters.
- [ ] No MCP refresh operation exists.

## Quality

- [ ] Unit tests pass.
- [ ] Integration tests pass.
- [ ] Concurrency tests pass.
- [ ] Recovery tests pass.
- [ ] URL security tests pass.
- [ ] Cross-platform builds are verified.

---

# 24. Future Enhancements

Do not implement these before the initial release is stable.

| Feature | Description |
|---|---|
| Semantic search | Search conceptually related content |
| Hybrid search | Combine BM25 and vector retrieval |
| Git repository ingestion | Index README files and project documentation |
| Local Markdown ingestion | Index local documentation directories |
| JavaScript rendering | Support dynamic documentation |
| Incremental crawling | Reduce refresh time |
| Local embeddings | Semantic retrieval without hosted APIs |
| TUI | Interactive terminal search interface |
| Watch mode | Detect local documentation changes |
| Multiple profiles | Separate projects and environments |
| Optional MCP refresh | Explicitly enabled write operations |
| Search analytics | Local-only search diagnostics |

Potential future source types:

- Documentation websites.
- Markdown directories.
- Git repositories.
- Local PDF and text documentation.
- OpenAPI specifications.

Each new source type should use a common ingestion interface rather than introducing source-specific logic into the search engine.

---

# 25. Open-Source Strategy

## 25.1 README Positioning

Suggested opening:

# RefDesk

A local reference desk for your documentation. Search and retrieve technical docs through MCP.

## 25.2 README Structure

1. Introduction.
2. Problem and solution.
3. Features.
4. Architecture.
5. Installation.
6. Quick start.
7. CLI usage.
8. MCP integration.
9. Configuration.
10. Supported sources.
11. Security.
12. Development.
13. Roadmap.
14. Contributing.
15. License.

## 25.3 Contribution Priorities

Encourage contributions around:

- Documentation extraction.
- Search relevance.
- Cross-platform support.
- Crawler reliability.
- MCP compatibility.
- Performance benchmarks.
- Tests and documentation.

Avoid advertising features that have not been implemented.

---

# 26. Project Naming

The working project name is **RefDesk**.

The name reflects the product's role as a local reference desk for technical documentation.

Before publishing, verify:

- [ ] crates.io package availability.
- [ ] GitHub repository-name availability.
- [ ] Domain availability.
- [ ] Existing software conflicts.
- [ ] Trademark conflicts.
- [ ] CLI executable-name conflicts.

The name has not yet been verified as available.

## Naming Convention

| Item | Name |
|---|---|
| Project | RefDesk |
| CLI | `refdesk` |
| Main Cargo package | `refdesk` (directory `crates/refdesk-cli`) |
| Core crate | `refdesk-core` |
| Config directory | `~/.refdesk/` |
| Config file | `config.toml` |
| Database | `metadata.db` |
| Index directory | `index/` |
| Lock directory | `locks/` |

All names must be updated consistently if the project name changes.

---

# 27. Final Architectural Decisions

| Decision | V3 specification |
|---|---|
| Project name | RefDesk (working name) |
| Language | Rust |
| Deployment | Local native executable |
| Metadata database | SQLite |
| Search engine | Tantivy |
| HTTP client | Reqwest |
| HTML parser | Scraper |
| CLI | Clap |
| MCP implementation | rmcp |
| Chunk target | 300 words |
| Chunk minimum | 50 words |
| Chunk maximum | 500 words |
| Chunk overlap | 50 words |
| Search default | 5 results |
| Search maximum | 20 results |
| Snippet maximum | 1,200 characters |
| Results per document | 2 |
| Document page size | 8,000 characters |
| Index writer | CLI only |
| MCP server | Read-only |
| Writer coordination | Exclusive OS-backed file lock |
| SQLite concurrency | WAL and busy timeout |
| Index consistency | Operation journal and recovery |
| MCP tools | Five |
| MCP refresh | Excluded from initial release |

---

# 28. Engineering Principles

RefDesk should follow these principles throughout implementation:

1. **Local-first:** Documentation and indexes remain on the user's machine.
2. **Read-only MCP:** AI clients retrieve information without controlling indexing.
3. **Single writer:** Index mutations have one coordinated owner.
4. **Bounded responses:** MCP tools return only the information required.
5. **Deterministic processing:** Identical content and configuration should produce predictable chunks.
6. **Recoverable operations:** Interrupted indexing must not silently corrupt the searchable knowledge base.
7. **Secure crawling:** User-provided URLs must be validated and constrained.
8. **Cross-platform:** Windows, Linux, and macOS are first-class targets.
9. **Simple deployment:** No mandatory external infrastructure.
10. **Incremental development:** Build a reliable core before adding advanced retrieval features.

**V3 objective:** Deliver a dependable local documentation engine that AI coding assistants can query through MCP, with predictable payload sizes, controlled index ownership, and recoverable indexing operations.
