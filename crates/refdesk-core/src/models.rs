//! Shared data model (spec §7). Document/chunk/search types arrive with the phases that use them.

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
