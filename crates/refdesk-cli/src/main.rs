use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use refdesk_core::{Config, RefDeskError};
use refdesk_crawler::{NetworkPolicy, validate_source_url};
use refdesk_indexer::{Mode, Report, Store, WriterLock, pack};
use refdesk_search::SearchService;
use refdesk_storage::Db;
use tracing_subscriber::EnvFilter;
use url::Url;

mod cargo_lock;
mod catalog;
mod lockfiles;
mod setup;
mod sync;
mod update;

/// A local reference desk for your documentation.
#[derive(Parser)]
#[command(name = "refdesk", version, about)]
struct Cli {
    /// Data directory (default: ~/.refdesk)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Print `search`, `get`, `sources` and `status` results as JSON
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Register a documentation source
    Add {
        /// Documentation URL (or use --cargo-lock)
        #[arg(required_unless_present = "cargo_lock", conflicts_with = "cargo_lock")]
        url: Option<String>,
        #[arg(long, conflicts_with = "cargo_lock")]
        name: Option<String>,
        /// Register docs.rs pages for the crates.io packages in this Cargo.lock
        #[arg(long)]
        cargo_lock: Option<PathBuf>,
        /// With --cargo-lock: only these crates (comma-separated)
        #[arg(
            long,
            value_delimiter = ',',
            requires = "cargo_lock",
            conflicts_with = "url"
        )]
        only: Vec<String>,
        /// With --cargo-lock: only the workspace's direct dependencies
        #[arg(long, requires = "cargo_lock", conflicts_with = "url")]
        direct_only: bool,
        /// With --cargo-lock: register them (default: only list what would be registered)
        #[arg(long, requires = "cargo_lock", conflicts_with = "url")]
        yes: bool,
    },
    /// Remove a source and its indexed content
    Remove { source_id: String },
    /// List sources
    Sources,
    /// Perform initial indexing of a source
    Index { source_id: String },
    /// Re-crawl and update a source
    Refresh { source_id: String },
    /// Index the docs for this project's Rust, npm and Python dependencies that aren't indexed yet
    Sync {
        /// Cargo.lock, package-lock.json or uv.lock to read (default: every one in this
        /// directory, or in its nearest parent that has one)
        #[arg(long)]
        lock: Option<PathBuf>,
        /// Include indirect dependencies
        #[arg(long)]
        all: bool,
        /// Only these packages, direct or not (comma-separated)
        #[arg(long, value_delimiter = ',', conflicts_with = "all")]
        only: Vec<String>,
        /// Only list what would be indexed
        #[arg(long)]
        dry_run: bool,
    },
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
    /// Get a ready-made pack, or export and import your own
    #[command(subcommand)]
    Pack(PackCommand),
    /// Connect AI clients (Claude Code, Codex, VS Code, Cursor) to the MCP server
    Setup {
        /// Only these clients (comma-separated; default: every one found)
        #[arg(long, value_delimiter = ',')]
        client: Vec<setup::Client>,
        /// Make the changes (default: only list them)
        #[arg(long)]
        yes: bool,
    },
    /// Update refdesk to the latest GitHub release
    Update {
        /// Only print the current and latest version
        #[arg(long)]
        check: bool,
    },
    /// Display version
    Version,
}

#[derive(Subcommand)]
enum PackCommand {
    /// Find documentation in the built-in catalog
    Search { text: String },
    /// Download a ready-made pack and import it, with no crawl
    Get {
        /// Catalog name, such as `react` or `django@6.0`
        name: String,
        /// Replace an existing source with the same base URL
        #[arg(long)]
        replace: bool,
    },
    /// Write one source to a portable, verifiable pack file
    Export {
        source_id: String,
        /// Output file (default: <source-id>.rdpack)
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// Load a pack as a source, with no network access
    Import {
        path: PathBuf,
        /// Name for the imported source (default: the name in the pack)
        #[arg(long = "as")]
        name: Option<String>,
        /// Replace an existing source with the same base URL
        #[arg(long)]
        replace: bool,
    },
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
        // MCP clients capture stderr into log files; colour codes only help a terminal.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .init();
    cfg.ensure_layout()?;

    // `serve` never touches the network or the cache; stdout stays clean (the notice is stderr).
    let quiet = matches!(cli.command, Command::Serve | Command::Update { .. });
    if !quiet && std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        let cache = cfg.data_dir.join("update-check.json");
        let now = time::OffsetDateTime::now_utc();
        let fetch = || update::latest(update::GITHUB_API, Duration::from_secs(2)).ok();
        if let Some(n) = update::notice(
            cfg.general.update_check,
            &cache,
            now,
            update::CURRENT,
            fetch,
        ) {
            eprintln!("{n}");
        }
    }

    match cli.command {
        Command::Doctor { repair } => doctor(&cfg, repair),
        Command::Add {
            cargo_lock: Some(lock),
            only,
            direct_only,
            yes,
            ..
        } => add_cargo_lock(&cfg, &lock, &only, direct_only, yes),
        Command::Add { url, name, .. } => {
            let url = validate_source_url(&url.unwrap_or_default())?;
            let name = name.unwrap_or_else(|| default_name(&url));
            let s = open_db(&cfg)?.add_source(&name, url.as_str())?;
            println!("Added {}  {}  {}", s.id, s.name, s.base_url);
            println!("Next: refdesk index {}", s.id);
            Ok(())
        }
        Command::Sources => {
            let sources = open_db(&cfg)?.list_sources()?;
            if cli.json {
                let all: Vec<_> = sources.iter().map(refdesk_mcp::source_json).collect();
                return print_json(&all);
            }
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
            if cli.json {
                return print_json(&refdesk_mcp::status_json(&db, &source_id)?);
            }
            let s = db.get_source(&source_id)?;
            let (docs, chunks) = db.source_counts(&s.id)?;
            println!("source:       {} ({})", s.name, s.id);
            println!("url:          {}", s.base_url);
            println!("status:       {}", s.status);
            println!(
                "last indexed: {}",
                s.last_indexed_at.as_deref().unwrap_or("never")
            );
            if let Some(at) = &s.imported_at {
                println!("imported:     {at} (from a pack; `refdesk refresh` re-crawls it)");
            }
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
        Command::Pack(PackCommand::Search { text }) => {
            let entries = catalog::builtin()?;
            let found = catalog::search(&entries, &text);
            if found.is_empty() {
                println!(
                    "Nothing in the catalog matches {text:?}. Any site can be added with `refdesk add <url>`."
                );
            }
            for e in found {
                let license = e.license.as_ref().map_or("license unclear", |l| &l.name);
                let how = match &e.pack {
                    Some(p) => format!(
                        "refdesk pack get {} ({} KiB)",
                        e.label(),
                        p.size.div_ceil(1024)
                    ),
                    None => format!("no pack; refdesk add {}", e.url),
                };
                println!("{:<20} {license:<16} {how}", e.label());
            }
            Ok(())
        }
        Command::Pack(PackCommand::Get { name, replace }) => pack_get(&cfg, &name, replace),
        Command::Pack(PackCommand::Export { source_id, output }) => {
            let out = output.unwrap_or_else(|| PathBuf::from(format!("{source_id}.rdpack")));
            let m = pack::export(&cfg, &source_id, &out)?;
            println!(
                "Exported {} ({} documents, {} chunks) to {}",
                m.source_name,
                m.documents,
                m.chunks,
                out.display()
            );
            Ok(())
        }
        Command::Pack(PackCommand::Import {
            path,
            name,
            replace,
        }) => {
            // Validate before taking the writer lock: a bad pack never touches the index.
            let p = pack::read(&path, &cfg.storage)?;
            // The same check `add` makes, so a pack can't register a private or loopback URL.
            validate_source_url(&p.source.base_url)?;
            let (id, docs) = (p.source.id.clone(), p.manifest.documents);
            let generation = Store::open(&cfg)?.import(p, name.as_deref(), replace)?;
            println!("Imported {id} ({docs} documents, generation {generation})");
            println!(
                "The checksum shows the pack is intact, not who made it: import only packs you trust."
            );
            Ok(())
        }
        Command::Index { source_id } => index_source(&cfg, &source_id, Mode::Index),
        Command::Refresh { source_id } => index_source(&cfg, &source_id, Mode::Refresh),
        Command::Sync {
            lock,
            all,
            only,
            dry_run,
        } => sync_lock(&cfg, lock, all, &only, dry_run),
        Command::Remove { source_id } => {
            let generation = Store::open(&cfg)?.remove(&source_id)?;
            println!("Removed {source_id} (generation {generation})");
            Ok(())
        }
        Command::Search {
            query,
            source,
            limit,
        } => {
            let r = SearchService::open(&cfg)?.search(&query, source.as_deref(), limit)?;
            if cli.json {
                return print_json(&r);
            }
            if r.results.is_empty() {
                println!("No results for {:?}.", r.query);
            }
            for (i, h) in r.results.iter().enumerate() {
                let heading = h
                    .heading
                    .as_deref()
                    .map(|x| format!(" > {x}"))
                    .unwrap_or_default();
                println!("{}. {}{heading}  (score {:.2})", i + 1, h.title, h.score);
                println!("   {}", h.url);
                println!("   document {}  chunk {}", h.document_id, h.chunk_id);
                println!(
                    "   {}\n",
                    h.snippet.split_whitespace().collect::<Vec<_>>().join(" ")
                );
            }
            Ok(())
        }
        Command::Get(GetCommand::Chunk { chunk_id }) => {
            let c = SearchService::open(&cfg)?.get_chunk(&chunk_id)?;
            if cli.json {
                return print_json(&c);
            }
            println!("{}  ({})", c.title, c.url);
            if let Some(h) = &c.heading {
                println!("## {h}");
            }
            println!("\n{}", c.content);
            Ok(())
        }
        Command::Get(GetCommand::Document {
            document_id,
            offset,
            max_chars,
        }) => {
            let p = SearchService::open(&cfg)?.get_document(&document_id, offset, max_chars)?;
            if cli.json {
                return print_json(&p);
            }
            println!("{}  ({})\n", p.title, p.url);
            println!("{}", p.content);
            if let Some(next) = p.next_offset {
                println!(
                    "\n[truncated: chars {}..{}; continue with --offset {next}]",
                    p.offset,
                    p.offset + p.returned_chars
                );
            }
            Ok(())
        }
        Command::Serve => Ok(refdesk_mcp::serve(cfg)?),
        Command::Setup { client, yes } => set_up(cli.data_dir.as_deref(), &client, yes),
        Command::Update { check } => self_update(&cfg, check),
        Command::Version => unreachable!("handled above"),
    }
}

fn set_up(data_dir: Option<&std::path::Path>, only: &[setup::Client], yes: bool) -> Result<()> {
    use clap::ValueEnum;
    let env = setup::Env::detect(data_dir)?;
    let clients: Vec<_> = setup::Client::value_variants()
        .iter()
        .copied()
        .filter(|c| only.contains(c) || (only.is_empty() && env.installed(*c)))
        .collect();
    if clients.is_empty() {
        println!("No supported client found (Claude Code, Codex, VS Code, Cursor).");
        println!(
            "Any other MCP client: run {} {}",
            env.exe,
            env.args.join(" ")
        );
        return Ok(());
    }
    let mut failed = 0;
    for c in &clients {
        println!("{}", c.label());
        // One client failing doesn't stop the others.
        match setup::plan(*c, &env) {
            Ok(steps) => {
                for step in steps {
                    println!("  {step}");
                    if yes && let Err(e) = setup::apply(&step, &env) {
                        println!("  failed: {e:#}");
                        failed += 1;
                    }
                }
            }
            Err(e) => {
                println!("  failed: {e:#}");
                failed += 1;
            }
        }
    }
    let paste: Vec<_> = clients.iter().filter(|c| c.needs_paste()).collect();
    if !paste.is_empty() {
        let names: Vec<_> = paste.iter().map(|c| c.label()).collect();
        println!(
            "\nPaste this into the user rules or instructions of {}:\n\n{}",
            names.join(" and "),
            setup::RULE
        );
    }
    if !yes {
        println!("\nNothing was changed: add --yes to apply.");
    } else if failed == 0 {
        println!("\nDone. Restart the clients, then run `refdesk sync` in a Rust project.");
    }
    if failed > 0 {
        anyhow::bail!("{failed} setup steps failed");
    }
    Ok(())
}

fn self_update(cfg: &Config, check: bool) -> Result<()> {
    let current = update::CURRENT;
    if check {
        let latest = update::latest(update::GITHUB_API, Duration::from_secs(30))?;
        println!("current: {current}\nlatest:  {latest}");
        return Ok(());
    }
    let exe = std::env::current_exe()?;
    let cargo_home = std::env::var_os("CARGO_HOME").map(PathBuf::from);
    if update::installed_by_cargo(&exe, cargo_home) {
        println!("Installed with cargo; run: cargo install refdesk");
        return Ok(());
    }
    // Lock the default data dir too: an `index` there must not see its binary swapped.
    let mut dirs = vec![cfg.data_dir.clone()];
    if let Ok(default) = Config::load(None)
        && default.data_dir != cfg.data_dir
    {
        dirs.push(default.data_dir);
    }
    match update::update(&dirs, update::GITHUB_API, &exe, current)? {
        Some(new) => println!("Updated {current} → {new}"),
        None => println!("refdesk {current} is up to date"),
    }
    Ok(())
}

/// One docs.rs source per crates.io package version. Already-registered versions are kept as
/// they are, and versions no longer in the lock are never removed (use `refdesk remove`).
fn add_cargo_lock(
    cfg: &Config,
    lock: &std::path::Path,
    only: &[String],
    direct_only: bool,
    yes: bool,
) -> Result<()> {
    let text = std::fs::read_to_string(lock)
        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", lock.display()))?;
    let crates = cargo_lock::crates(&text, only, direct_only)?;
    if !yes {
        for c in &crates {
            println!("{:<32} {}", c.source_name(), c.docs_url());
        }
        println!(
            "{} crate versions. Nothing registered yet: add --yes to register them \
             (narrow the list with --only or --direct-only).",
            crates.len()
        );
        return Ok(());
    }
    let db = open_db(cfg)?;
    let (mut added, mut existing, mut failed) = (Vec::new(), 0, 0);
    // One bad crate doesn't hide the others: every outcome is printed, then the summary.
    for c in &crates {
        let res = validate_source_url(&c.docs_url())
            .and_then(|url| db.add_source(&c.source_name(), url.as_str()));
        match res {
            Ok(s) => {
                println!("Added {}  {}", s.id, s.name);
                added.push(s.id);
            }
            Err(RefDeskError::SourceAlreadyExists(_)) => {
                println!("Already registered  {}", c.source_name());
                existing += 1;
            }
            Err(e) => {
                eprintln!("Failed  {}: {e}", c.source_name());
                failed += 1;
            }
        }
    }
    println!(
        "{} added, {existing} already registered, {failed} failed.",
        added.len()
    );
    for id in &added {
        println!("Next: refdesk index {id}");
    }
    if failed > 0 {
        anyhow::bail!("{failed} crate versions could not be registered");
    }
    Ok(())
}

fn print_json(v: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn print_report(source_id: &str, r: &Report) {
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
}

/// The download and every check on it come before the writer lock, so a bad pack or a slow
/// network never blocks or touches the index.
fn pack_get(cfg: &Config, name: &str, replace: bool) -> Result<()> {
    let entries = catalog::builtin()?;
    let Some(e) = catalog::find(&entries, name) else {
        anyhow::bail!("{name} is not in the catalog; try `refdesk pack search <text>`");
    };
    let Some(file) = &e.pack else {
        anyhow::bail!(
            "{} has no ready-made pack; crawl its site instead: refdesk add {}",
            e.label(),
            e.url
        );
    };
    let id = refdesk_core::stable_id("src", &[&e.url]);
    if !replace && open_db(cfg)?.get_source(&id).is_ok() {
        anyhow::bail!(
            "{} is already registered ({id}); pass --replace to overwrite it",
            e.url
        );
    }
    println!("Downloading {}", file.url);
    let p = catalog::fetch(file, &e.url, &cfg.storage)?;
    let docs = p.manifest.documents;
    Store::open(cfg)?.import(p, Some(&e.label()), replace)?;
    println!("Imported {} as {id} ({docs} documents)", e.label());
    if let Some(l) = &e.license {
        println!("Docs from {}, licensed {} ({})", e.url, l.name, l.url);
    }
    Ok(())
}

fn sync_lock(
    cfg: &Config,
    lock: Option<PathBuf>,
    all: bool,
    only: &[String],
    dry_run: bool,
) -> Result<()> {
    let paths = match lock {
        Some(l) => vec![l],
        None => sync::find_locks(&std::env::current_dir()?)?,
    };
    let mut locks = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", path.display()))?;
        println!("Reading {}", path.display());
        locks.push((path, text));
    }
    let sync::Wanted {
        targets,
        notes,
        unknown,
    } = sync::wanted(&locks, only, all, &catalog::builtin()?)?;
    for n in notes {
        println!("note: {n}");
    }
    if !unknown.is_empty() {
        let names: Vec<_> = unknown.into_iter().collect();
        println!(
            "Not in the catalog (add their docs with `refdesk add <url>`): {}",
            names.join(", ")
        );
    }
    println!("{} docs sites for this project", targets.len());
    if dry_run {
        return Ok(sync::dry_run(cfg, targets)?);
    }
    let s = sync::run(cfg, targets, NetworkPolicy::default())?;
    println!(
        "{} indexed, {} partly indexed, {} skipped, {} failed.",
        s.indexed, s.partial, s.skipped, s.failed
    );
    // Same exit codes as `index`: 1 = error, 2 = committed but incomplete.
    if s.failed > 0 {
        anyhow::bail!(
            "{} sites could not be indexed; run `refdesk sync` again to retry them",
            s.failed
        );
    }
    if s.partial > 0 {
        std::process::exit(2);
    }
    Ok(())
}

fn index_source(cfg: &Config, source_id: &str, mode: Mode) -> Result<()> {
    let store = Store::open(cfg)?;
    let r = store.sync(cfg, source_id, mode, NetworkPolicy::default())?;
    print_report(source_id, &r);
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
    fn cli_definition_is_valid() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        let add = |args: &[&str]| Cli::try_parse_from([&["refdesk", "add"], args].concat());
        assert!(add(&[]).is_err(), "a URL or --cargo-lock is required");
        assert!(add(&["https://x.dev", "--cargo-lock", "Cargo.lock"]).is_err());
        assert!(
            add(&["https://x.dev", "--yes"]).is_err(),
            "--yes needs --cargo-lock"
        );
        assert!(add(&["--cargo-lock", "Cargo.lock", "--only", "a,b", "--yes"]).is_ok());
    }

    #[test]
    fn default_names() {
        let n = |s| default_name(&Url::parse(s).unwrap());
        assert_eq!(n("https://docs.rs/tokio/"), "docs.rs/tokio");
        assert_eq!(n("https://Example.COM"), "example.com");
    }
}
