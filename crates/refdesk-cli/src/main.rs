use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use refdesk_core::Config;
use tracing_subscriber::EnvFilter;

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
    Doctor,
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
        Command::Doctor => {
            println!("data dir: {}", cfg.data_dir.display());
            println!("layout:   ok (index/, locks/, logs/)");
            Ok(())
        }
        Command::Add { .. } | Command::Sources | Command::Status { .. } => todo_phase(2),
        Command::Index { .. } | Command::Refresh { .. } | Command::Remove { .. } => todo_phase(5),
        Command::Search { .. } | Command::Get(_) => todo_phase(6),
        Command::Serve => todo_phase(7),
        Command::Version => unreachable!("handled above"),
    }
}

fn todo_phase(phase: u8) -> Result<()> {
    bail!("not implemented yet (planned for phase {phase})")
}
