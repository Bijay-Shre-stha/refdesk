use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use refdesk_core::{Config, RefDeskError};
use refdesk_crawler::{NetworkPolicy, validate_source_url};
use refdesk_indexer::{Mode, Store, WriterLock};
use refdesk_storage::Db;
use tracing_subscriber::EnvFilter;
use url::Url;

/// A local reference desk for your documentation.
#[derive(Parser)]
#[command(name = "refdesk", version, about)]
struct Cli {
    /// Data directory (default: ~/.refdesk)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Register a documentation source
    Add {
        url: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove a source and its indexed content
    Remove { source_id: String },
    /// List sources
    Sources,
    /// Perform initial indexing of a source
    Index { source_id: String },
    /// Re-crawl and update a source
    Refresh { source_id: String },
    /// Search indexed content
    Search {
        query: String,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Retrieve a document or chunk
    #[command(subcommand)]
    Get(GetCommand),
    /// Display source status
    Status { source_id: String },
    /// Start the read-only MCP server
    Serve,
    /// Diagnose installation and storage
    Doctor {
        /// Rebuild the whole search index from the metadata database
        #[arg(long)]
        repair: bool,
    },
    /// Display version
    Version,
}

#[derive(Subcommand)]
enum GetCommand {
    /// Retrieve a paginated document
    Document {
        document_id: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long)]
        max_chars: Option<usize>,
    },
    /// Retrieve one complete chunk
    Chunk { chunk_id: String },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::Version = cli.command {
        println!("refdesk {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let cfg = Config::load(cli.data_dir.as_deref())?;
    // Logs go to stderr: stdout is reserved for command output and the MCP protocol.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new(&cfg.general.log_level)),
        )
        .with_writer(std::io::stderr)
        .init();
    cfg.ensure_layout()?;

    match cli.command {
        Command::Doctor { repair } => doctor(&cfg, repair),
        Command::Add { url, name } => {
            let url = validate_source_url(&url)?;
            let name = name.unwrap_or_else(|| default_name(&url));
            let s = open_db(&cfg)?.add_source(&name, url.as_str())?;
            println!("Added {}  {}  {}", s.id, s.name, s.base_url);
            println!("Next: refdesk index {}", s.id);
            Ok(())
        }
        Command::Sources => {
            let sources = open_db(&cfg)?.list_sources()?;
            if sources.is_empty() {
                println!("No sources. Add one with `refdesk add <url>`.");
            }
            for s in sources {
                let last = s.last_indexed_at.as_deref().unwrap_or("never");
                println!(
                    "{}  {:<18} {}  {}  (last indexed: {last})",
                    s.id, s.status, s.name, s.base_url
                );
            }
            Ok(())
        }
        Command::Status { source_id } => {
            let db = open_db(&cfg)?;
            let s = db.get_source(&source_id)?;
            let (docs, chunks) = db.source_counts(&s.id)?;
            println!("source:       {} ({})", s.name, s.id);
            println!("url:          {}", s.base_url);
            println!("status:       {}", s.status);
            println!(
                "last indexed: {}",
                s.last_indexed_at.as_deref().unwrap_or("never")
            );
            println!("documents:    {docs}");
            println!("chunks:       {chunks}");
            match db.last_crawl(&s.id)? {
                Some(c) => println!(
                    "last crawl:   {} (discovered {}, processed {}, failed {})",
                    c.status, c.pages_discovered, c.pages_processed, c.pages_failed
                ),
                None => println!("last crawl:   none"),
            }
            Ok(())
        }
        Command::Index { source_id } => sync(&cfg, &source_id, Mode::Index),
        Command::Refresh { source_id } => sync(&cfg, &source_id, Mode::Refresh),
        Command::Remove { source_id } => {
            let generation = Store::open(&cfg)?.remove(&source_id)?;
            println!("Removed {source_id} (generation {generation})");
            Ok(())
        }
        Command::Search { .. } | Command::Get(_) => todo_phase(6),
        Command::Serve => todo_phase(7),
        Command::Version => unreachable!("handled above"),
    }
}

fn todo_phase(phase: u8) -> Result<()> {
    bail!("not implemented yet (planned for phase {phase})")
}

fn sync(cfg: &Config, source_id: &str, mode: Mode) -> Result<()> {
    let store = Store::open(cfg)?;
    let r = store.sync(cfg, source_id, mode, NetworkPolicy::default())?;
    println!(
        "{source_id}: {} - {} pages crawled, {} failed; {} documents updated ({} chunks), {} unchanged, {} removed; generation {}",
        r.status,
        r.stats.processed,
        r.stats.failed,
        r.changed,
        r.chunks,
        r.unchanged,
        r.deleted,
        r.generation
    );
    if r.stats.failed > 0 {
        println!(
            "Some pages failed; see `refdesk status {source_id}`. Run `refdesk refresh {source_id}` to retry."
        );
        // Exit 2 = partial (committed, but incomplete), distinct from 1 = error, for scripts.
        drop(store); // release the writer lock before exiting
        std::process::exit(2);
    }
    Ok(())
}

fn open_db(cfg: &Config) -> Result<Db> {
    Ok(Db::open(
        &cfg.data_dir.join("metadata.db"),
        cfg.storage.sqlite_busy_timeout_ms,
    )?)
}

/// "https://docs.rs/tokio/" -> "docs.rs/tokio"
fn default_name(url: &Url) -> String {
    format!("{}{}", url.host_str().unwrap_or_default(), url.path())
        .trim_end_matches('/')
        .to_string()
}

fn doctor(cfg: &Config, repair: bool) -> Result<()> {
    if repair {
        // Opening the store recovers interrupted ops first; repair then rebuilds everything.
        let generation = Store::open(cfg)?.repair()?;
        println!("repair:      index rebuilt from the metadata database (generation {generation})");
    }
    println!("data dir:    {}", cfg.data_dir.display());
    let db = open_db(cfg)?;
    println!("database:    ok (schema v{})", db.user_version()?);

    let index = refdesk_indexer::open_or_create(&cfg.data_dir.join("index"))?;
    let docs = refdesk_indexer::open_reader(&index)?.searcher().num_docs();
    println!(
        "index:       ok (schema v{}, generation {}, {docs} chunks)",
        db.meta("schema_version")?.unwrap_or_default(),
        db.generation()?
    );

    let lock = match WriterLock::acquire(&cfg.data_dir) {
        Ok(_) => "free",
        Err(RefDeskError::WriterLockUnavailable) => "held (an index/refresh/remove is running)",
        Err(e) => return Err(e.into()),
    };
    println!("writer lock: {lock}");

    let ops = db.incomplete_operations()?;
    if ops.is_empty() {
        println!("operations:  no incomplete operations");
    } else {
        println!(
            "operations:  {} incomplete (recovery runs before the next index write, or run `refdesk doctor --repair`)",
            ops.len()
        );
        for op in ops {
            let src = op.source_id.as_deref().unwrap_or("-");
            println!(
                "  {}  {}  {}  {}  started {}",
                op.id, op.operation_type, src, op.status, op.started_at
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_names() {
        let n = |s| default_name(&Url::parse(s).unwrap());
        assert_eq!(n("https://docs.rs/tokio/"), "docs.rs/tokio");
        assert_eq!(n("https://Example.COM"), "example.com");
    }
}
