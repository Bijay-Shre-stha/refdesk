//! Shared data model (spec §7). Search types arrive with the phase that uses them.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentationSource {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_indexed_at: Option<String>,
    pub status: SourceStatus,
    /// When this source was loaded from an offline pack; cleared by the next successful refresh.
    pub imported_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceStatus {
    Pending,
    Crawling,
    Indexed,
    Failed,
    PartiallyIndexed,
}

impl SourceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Crawling => "crawling",
            Self::Indexed => "indexed",
            Self::Failed => "failed",
            Self::PartiallyIndexed => "partially_indexed",
        }
    }
}

impl fmt::Display for SourceStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str()) // pad, not write_str, so `{:<18}` alignment works
    }
}

impl FromStr for SourceStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        [
            Self::Pending,
            Self::Crawling,
            Self::Indexed,
            Self::Failed,
            Self::PartiallyIndexed,
        ]
        .into_iter()
        .find(|v| v.as_str() == s)
        .ok_or_else(|| format!("unknown source status: {s}"))
    }
}

/// One crawled page's normalized content (§7.2). Timestamps are set by SQLite on write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// `stable_id("doc", [source_id, canonical_url])`
    pub id: String,
    pub source_id: String,
    pub url: String,
    pub title: String,
    pub content: String,
    pub content_hash: String,
    pub indexed_at: Option<String>,
    pub updated_at: String,
}

/// One searchable piece of a document (§7.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentChunk {
    /// `stable_id("chk", [document_id, chunk_index])`
    pub id: String,
    pub document_id: String,
    pub source_id: String,
    pub chunk_index: u32,
    pub heading: Option<String>,
    pub content: String,
    pub word_count: u32,
}

/// Outcome of one crawl run (`crawl_runs.status`, spec §9.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrawlStatus {
    Running,
    Completed,
    /// Some pages failed. A partial crawl must never delete documents it didn't see (§12.4).
    Partial,
    Failed,
}

impl CrawlStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::Failed => "failed",
        }
    }
}

/// Page counters for a crawl run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CrawlStats {
    pub discovered: u64,
    pub processed: u64,
    pub failed: u64,
}

impl CrawlStats {
    /// No page fetched → failed; any failure → partial; otherwise completed.
    pub fn status(&self) -> CrawlStatus {
        match (self.processed, self.failed) {
            (0, _) => CrawlStatus::Failed,
            (_, 0) => CrawlStatus::Completed,
            _ => CrawlStatus::Partial,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crawl_status_from_stats() {
        let s = |processed, failed| {
            CrawlStats {
                discovered: 9,
                processed,
                failed,
            }
            .status()
        };
        assert_eq!(s(0, 0), CrawlStatus::Failed);
        assert_eq!(s(0, 3), CrawlStatus::Failed);
        assert_eq!(s(5, 0), CrawlStatus::Completed);
        assert_eq!(s(5, 1), CrawlStatus::Partial);
    }

    #[test]
    fn status_round_trips() {
        for s in [
            "pending",
            "crawling",
            "indexed",
            "failed",
            "partially_indexed",
        ] {
            assert_eq!(s.parse::<SourceStatus>().unwrap().as_str(), s);
        }
        assert!("bogus".parse::<SourceStatus>().is_err());
    }
}
