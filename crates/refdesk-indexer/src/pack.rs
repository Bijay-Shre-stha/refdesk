//! Offline packs: one source as a portable, verifiable file (phase 9).
//!
//! JSON Lines. Line 1 is the [`Manifest`]; then one `source` line, then each `document`
//! line followed by its `chunk` lines. The manifest's `body_sha256` covers every byte after
//! the manifest line. A pack carries no IDs: the importer derives them from the URLs, so a
//! pack can't plant IDs that collide with another source.
//!
//! A pack is untrusted input. [`read`] checks everything before anything is written. The
//! checksum catches damage, not forgery: anyone can edit a pack and recompute it, so a pack
//! is only as trustworthy as whoever gave it to you.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;

use refdesk_chunker::word_count as count_words;
use refdesk_core::config::Storage;
use refdesk_core::{
    Config, Document, DocumentChunk, DocumentationSource, RefDeskError, Result, SourceStatus,
    content_hash, stable_id,
};
use refdesk_discovery::{Scope, normalize};
use refdesk_storage::{Db, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FORMAT: &str = "refdesk-pack";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: String,
    pub format_version: u32,
    pub refdesk_version: String,
    pub schema_version: usize,
    pub source_name: String,
    pub root_url: String,
    /// UTC, RFC 3339.
    pub created_at: String,
    pub documents: usize,
    pub chunks: usize,
    pub body_sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Line {
    Source {
        name: String,
        base_url: String,
        status: String,
        last_indexed_at: Option<String>,
    },
    Document {
        url: String,
        title: String,
        content: String,
        indexed_at: Option<String>,
        updated_at: String,
    },
    Chunk {
        document_url: String,
        chunk_index: u32,
        heading: Option<String>,
        content: String,
        word_count: u32,
    },
}

/// A pack that passed every check, with IDs derived for this machine.
#[derive(Debug)]
pub struct Pack {
    pub manifest: Manifest,
    pub source: DocumentationSource,
    pub documents: Vec<(Document, Vec<DocumentChunk>)>,
}

/// Write `source_id` to `out`. Read-only: no writer lock, one SQLite read transaction.
/// The file is written next to `out` and renamed into place, so `out` is never half-written.
pub fn export(cfg: &Config, source_id: &str, out: &Path) -> Result<Manifest> {
    let db = Db::open_read_only(
        &cfg.data_dir.join("metadata.db"),
        cfg.storage.sqlite_busy_timeout_ms,
    )?;
    let (source, mut docs) = db.snapshot(source_id)?;
    if !packable(source.status) {
        return Err(RefDeskError::InvalidInput(format!(
            "{} is {}; only an indexed source can be exported. Run `refdesk index {}` first",
            source.id, source.status, source.id
        )));
    }
    // A source indexed before 0.6.0 can hold pages that are no longer in its scope (other
    // versions of `/en/6.0`), and `read` refuses a pack with any of those.
    let scope = Scope::new(&canonical(&source.base_url)?);
    docs.retain(|(d, _)| url::Url::parse(&d.url).is_ok_and(|u| scope.contains(&u)));
    let line = |l: &Line| serde_json::to_string(l).expect("pack lines serialize") + "\n";
    // ponytail: the body is built in memory; stream it if packs reach gigabytes.
    let mut body = line(&Line::Source {
        name: source.name.clone(),
        base_url: source.base_url.clone(),
        status: source.status.as_str().to_string(),
        last_indexed_at: source.last_indexed_at.clone(),
    });
    for (d, chunks) in &docs {
        body += &line(&Line::Document {
            url: d.url.clone(),
            title: d.title.clone(),
            content: d.content.clone(),
            indexed_at: d.indexed_at.clone(),
            updated_at: d.updated_at.clone(),
        });
        for c in chunks {
            body += &line(&Line::Chunk {
                document_url: d.url.clone(),
                chunk_index: c.chunk_index,
                heading: c.heading.clone(),
                content: c.content.clone(),
                word_count: c.word_count,
            });
        }
    }
    let manifest = Manifest {
        format: FORMAT.into(),
        format_version: FORMAT_VERSION,
        refdesk_version: env!("CARGO_PKG_VERSION").into(),
        schema_version: SCHEMA_VERSION,
        source_name: source.name,
        root_url: source.base_url,
        created_at: db.now()?,
        documents: docs.len(),
        chunks: docs.iter().map(|(_, c)| c.len()).sum(),
        body_sha256: sha256_hex(body.as_bytes()),
    };

    let dir = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, &manifest).map_err(|e| RefDeskError::Io(e.into()))?;
    tmp.write_all(b"\n")?;
    tmp.write_all(body.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(out).map_err(|e| RefDeskError::Io(e.error))?;
    Ok(manifest)
}

/// Read and fully validate a pack. Nothing is written; any problem is `InvalidPack`.
pub fn read(path: &Path, limits: &Storage) -> Result<Pack> {
    // Read at most one byte past the limit, so a lying size (a FIFO, /dev/zero) can't overrun it.
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limits.pack_max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limits.pack_max_bytes {
        return Err(invalid(format!(
            "over storage.pack_max_bytes ({})",
            limits.pack_max_bytes
        )));
    }
    let (head, body) = match bytes.iter().position(|&b| b == b'\n') {
        Some(i) => (&bytes[..i], &bytes[i + 1..]),
        None => return Err(invalid("no manifest line")),
    };
    check_line(head, 1, limits)?;
    let manifest: Manifest =
        serde_json::from_slice(head).map_err(|e| invalid(format!("manifest: {e}")))?;
    if manifest.format != FORMAT || manifest.format_version != FORMAT_VERSION {
        return Err(invalid(format!(
            "unsupported format {} v{} (this refdesk reads {FORMAT} v{FORMAT_VERSION})",
            manifest.format, manifest.format_version
        )));
    }
    if manifest.schema_version > SCHEMA_VERSION {
        return Err(invalid(format!(
            "made by a newer RefDesk ({}, schema v{}); this one supports schema v{SCHEMA_VERSION}. Upgrade refdesk",
            manifest.refdesk_version, manifest.schema_version
        )));
    }
    if sha256_hex(body) != manifest.body_sha256 {
        return Err(invalid(
            "checksum mismatch: the file is damaged or was modified",
        ));
    }
    let body = std::str::from_utf8(body).map_err(|_| invalid("body is not UTF-8"))?;
    parse_body(body, manifest, limits)
}

fn parse_body(body: &str, manifest: Manifest, limits: &Storage) -> Result<Pack> {
    let mut lines = body.split_terminator('\n').enumerate().map(|(i, l)| {
        let n = i + 2; // line 1 is the manifest
        check_line(l.as_bytes(), n, limits)?;
        serde_json::from_str::<Line>(l).map_err(|e| invalid(format!("line {n}: {e}")))
    });

    let Some(Line::Source {
        name,
        base_url,
        status,
        last_indexed_at,
    }) = lines.next().transpose()?
    else {
        return Err(invalid("line 2 must be the source"));
    };
    let base = canonical(&base_url)?;
    if base.as_str() != manifest.root_url || name != manifest.source_name {
        return Err(invalid("source line doesn't match the manifest"));
    }
    check_name(&name)?;
    let status = status.parse::<SourceStatus>().map_err(invalid)?;
    if !packable(status) {
        return Err(invalid(format!(
            "a pack can't hold a source with status {status}"
        )));
    }
    check_time(last_indexed_at.as_deref())?;
    let scope = Scope::new(&base);
    let source_id = stable_id("src", &[base.as_str()]);
    let source = DocumentationSource {
        id: source_id.clone(),
        name,
        base_url: base.to_string(),
        created_at: String::new(),
        updated_at: String::new(),
        last_indexed_at,
        status,
        imported_at: None,
    };

    let mut documents: Vec<(Document, Vec<DocumentChunk>)> = Vec::new();
    let mut by_url: HashMap<String, usize> = HashMap::new();
    let mut chunk_keys: HashSet<(usize, u32)> = HashSet::new();
    for line in lines {
        match line? {
            Line::Source { .. } => return Err(invalid("more than one source line")),
            Line::Document {
                url,
                title,
                content,
                indexed_at,
                updated_at,
            } => {
                let u = canonical(&url)?;
                check_time(indexed_at.as_deref())?;
                check_time(Some(&updated_at))?;
                if !scope.contains(&u) {
                    return Err(invalid(format!("{url} is outside the source's scope")));
                }
                if by_url.insert(u.to_string(), documents.len()).is_some() {
                    return Err(invalid(format!("duplicate document {url}")));
                }
                let id = stable_id("doc", &[&source_id, u.as_str()]);
                documents.push((
                    Document {
                        id,
                        source_id: source_id.clone(),
                        url: u.to_string(),
                        title,
                        content_hash: content_hash(&content),
                        content,
                        indexed_at,
                        updated_at,
                    },
                    Vec::new(),
                ));
            }
            Line::Chunk {
                document_url,
                chunk_index,
                heading,
                content,
                word_count,
            } => {
                let Some(&i) = by_url.get(&document_url) else {
                    return Err(invalid(format!(
                        "chunk {chunk_index} points at {document_url}, which isn't in the pack"
                    )));
                };
                if count_words(&content) != word_count as usize {
                    return Err(invalid(format!(
                        "chunk {chunk_index} of {document_url} has the wrong word_count"
                    )));
                }
                if !chunk_keys.insert((i, chunk_index)) {
                    return Err(invalid(format!(
                        "duplicate chunk {chunk_index} of {document_url}"
                    )));
                }
                let (doc, chunks) = &mut documents[i];
                chunks.push(DocumentChunk {
                    id: stable_id("chk", &[&doc.id, &chunk_index.to_string()]),
                    document_id: doc.id.clone(),
                    source_id: source_id.clone(),
                    chunk_index,
                    heading,
                    content,
                    word_count,
                });
            }
        }
    }
    let chunks = chunk_keys.len();
    if documents.len() != manifest.documents || chunks != manifest.chunks {
        return Err(invalid(format!(
            "count mismatch: the manifest says {} documents and {} chunks, the pack holds {} and {chunks}",
            manifest.documents,
            manifest.chunks,
            documents.len()
        )));
    }
    Ok(Pack {
        manifest,
        source,
        documents,
    })
}

/// Only a finished index can be packed, so an import is never mid-crawl. Export and import
/// share this rule, so export never writes a pack that import would reject.
fn packable(status: SourceStatus) -> bool {
    matches!(
        status,
        SourceStatus::Indexed | SourceStatus::PartiallyIndexed
    )
}

/// A source name shown to users and agents: 1–200 characters, no control characters
/// (which could rewrite a terminal or smuggle instructions into an agent's context).
pub fn check_name(name: &str) -> Result<&str> {
    let n = name.chars().count();
    if n == 0 || n > 200 || name.chars().any(char::is_control) {
        return Err(invalid(
            "a source name must be 1 to 200 characters, with no control characters",
        ));
    }
    Ok(name)
}

/// Timestamps are stored and shown as-is, so they must be in the one format every row uses.
fn check_time(t: Option<&str>) -> Result<()> {
    let ok = t.is_none_or(|t| {
        t.len() == 20
            && t.bytes().zip("0000-00-00T00:00:00Z".bytes()).all(|(c, p)| {
                if p == b'0' {
                    c.is_ascii_digit()
                } else {
                    c == p
                }
            })
    });
    if ok {
        Ok(())
    } else {
        Err(invalid(format!(
            "{t:?} is not a UTC timestamp like 2026-01-31T12:00:00Z"
        )))
    }
}

/// A URL that is already in canonical form; anything else is rejected rather than rewritten.
fn canonical(raw: &str) -> Result<url::Url> {
    let u = normalize(None, raw).map_err(invalid)?;
    if u.as_str() != raw {
        return Err(invalid(format!("{raw} is not a canonical URL")));
    }
    Ok(u)
}

fn check_line(line: &[u8], n: usize, limits: &Storage) -> Result<()> {
    if line.len() as u64 > limits.pack_max_line_bytes {
        return Err(invalid(format!(
            "line {n} is over storage.pack_max_line_bytes ({})",
            limits.pack_max_line_bytes
        )));
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn invalid(msg: impl Into<String>) -> RefDeskError {
    RefDeskError::InvalidPack(msg.into())
}
