use thiserror::Error;

/// Expected application failures (spec §17). Messages are shown to users as-is.
#[derive(Debug, Error)]
pub enum RefDeskError {
    #[error("Source not found: {0}")]
    SourceNotFound(String),
    #[error("Source already registered: {0}")]
    SourceAlreadyExists(String),
    #[error("Invalid URL: {0}")]
    InvalidUrl(String),
    #[error("Crawl failed: {0}")]
    CrawlFailed(String),
    #[error("Content extraction failed: {0}")]
    ExtractionFailed(String),
    #[error(
        "Unable to open the search index ({0}).\nRun `refdesk doctor` to diagnose the storage directory."
    )]
    IndexUnavailable(String),
    #[error(
        "Another process is currently modifying the RefDesk index.\n\nWait for the indexing operation to finish, then retry."
    )]
    WriterLockUnavailable,
    #[error("Database error: {0}")]
    DatabaseError(String),
    #[error("Search failed: {0}")]
    SearchFailed(String),
    #[error("Document not found: {0}")]
    DocumentNotFound(String),
    #[error("Chunk not found: {0}")]
    ChunkNotFound(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Invalid pack: {0}")]
    InvalidPack(String),
    #[error("Invalid configuration:\n{0}")]
    InvalidConfiguration(String),
    #[error(
        "An incomplete indexing operation was detected.\nRun `refdesk doctor` to inspect the index state."
    )]
    RecoveryRequired,
    #[error("Update failed: {0}")]
    UpdateFailed(String),
    #[error("Update refused, nothing was replaced: {0}")]
    UpdateChecksum(String),
    #[error(
        "No release binary for this platform ({0}).\nInstall from source instead: cargo install refdesk"
    )]
    UpdateNoAsset(String),
    #[error("Could not replace the refdesk binary: {0}")]
    UpdateReplaceFailed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, RefDeskError>;
