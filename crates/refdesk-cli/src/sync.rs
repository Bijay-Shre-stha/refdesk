//! `refdesk sync`: index the docs for every dependency in a Cargo.lock that isn't indexed yet.
//! Each crate goes through [`Store::sync`], so journaling and recovery are unchanged.

use std::path::{Path, PathBuf};

use refdesk_core::{
    Config, DocumentationSource, RefDeskError, Result, SourceStatus as Status, stable_id,
};
use refdesk_crawler::{NetworkPolicy, validate_source_url};
use refdesk_indexer::{Mode, Store};
use refdesk_storage::Db;

use crate::cargo_lock::Crate;

/// A docs site `sync` wants indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub url: String,
}

impl Target {
    pub fn from_crate(c: &Crate) -> Result<Self> {
        Ok(Self {
            name: c.source_name(),
            url: validate_source_url(&c.docs_url())?.to_string(),
        })
    }

    /// The ID `Db::add_source` gives this URL.
    fn id(&self) -> String {
        stable_id("src", &[&self.url])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Register,
    Index,
    /// Already indexed: a published crate version doesn't change.
    Skip,
    /// Indexed with some failed pages. Left to `refresh`: retrying here would re-crawl the
    /// crate on every sync when one page is permanently broken.
    SkipPartial,
}

/// What to do with each target, in order. Sources that aren't targets are never touched.
pub fn plan(targets: Vec<Target>, sources: &[DocumentationSource]) -> Vec<(Target, Action)> {
    targets
        .into_iter()
        .map(|t| {
            let status = sources.iter().find(|s| s.base_url == t.url);
            let action = match status.map(|s| s.status) {
                None => Action::Register,
                // `crawling` would be a run that died: we hold, or are about to take, the lock.
                Some(Status::Pending | Status::Failed | Status::Crawling) => Action::Index,
                Some(Status::Indexed) => Action::Skip,
                Some(Status::PartiallyIndexed) => Action::SkipPartial,
            };
            (t, action)
        })
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub indexed: usize,
    pub partial: usize,
    pub failed: usize,
    pub skipped: usize,
}

/// Print the plan and change nothing: the database is opened read-only, if it exists at all.
pub fn dry_run(cfg: &Config, targets: Vec<Target>) -> Result<()> {
    let path = cfg.data_dir.join("metadata.db");
    let sources = if path.exists() {
        Db::open_read_only(&path, cfg.storage.sqlite_busy_timeout_ms)?.list_sources()?
    } else {
        Vec::new()
    };
    for (t, action) in plan(targets, &sources) {
        let what = match action {
            Action::Register | Action::Index => "index",
            Action::Skip => "up to date",
            Action::SkipPartial => "partial",
        };
        println!("{what:<11} {:<32} {}", t.name, t.url);
    }
    println!("Dry run: nothing was changed.");
    Ok(())
}

/// Index what's missing. One bad target doesn't stop the rest.
// ponytail: one `Store`, so one writer lock, for the whole run: other writers are refused until
// it ends. Open it per target if that gets in the way.
pub fn run(cfg: &Config, targets: Vec<Target>, policy: NetworkPolicy) -> Result<Summary> {
    // Opened before anything is registered: a held lock leaves the database untouched.
    let store = Store::open(cfg)?;
    let todo = plan(targets, &store.db.list_sources()?);
    let (total, mut sum) = (todo.len(), Summary::default());
    for (i, (t, action)) in todo.into_iter().enumerate() {
        let (at, id) = (format!("[{}/{total}] {}", i + 1, t.name), t.id());
        match action {
            Action::Skip => {
                println!("{at}: already indexed");
                sum.skipped += 1;
                continue;
            }
            Action::SkipPartial => {
                println!("{at}: some pages are missing; retry with `refdesk refresh {id}`");
                sum.skipped += 1;
                continue;
            }
            Action::Register | Action::Index => println!("{at}: indexing {}", t.url),
        }
        let synced = match action {
            Action::Register => store.db.add_source(&t.name, &t.url).map(|_| ()),
            _ => Ok(()),
        }
        .and_then(|()| store.sync(cfg, &id, Mode::Index, policy));
        match synced {
            Ok(r) => {
                crate::print_report(&id, &r);
                match r.status {
                    Status::Indexed => sum.indexed += 1,
                    Status::PartiallyIndexed => sum.partial += 1,
                    _ => sum.failed += 1,
                }
            }
            Err(e) => {
                eprintln!("{at}: {e}");
                sum.failed += 1;
            }
        }
    }
    Ok(sum)
}

/// `Cargo.lock` in `dir` or its nearest parent that has one.
pub fn find_lock(dir: &Path) -> Result<PathBuf> {
    dir.ancestors()
        .map(|d| d.join("Cargo.lock"))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            RefDeskError::InvalidInput(format!(
                "no Cargo.lock in {} or its parent directories; pass one with --lock <path>",
                dir.display()
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use refdesk_crawler::test_server::{Resp, Server, serve};
    use refdesk_search::SearchService;

    const LOCAL: NetworkPolicy = NetworkPolicy {
        allow_loopback: true,
    };

    fn target(name: &str, base: &str) -> Target {
        Target {
            name: name.into(),
            url: format!("{base}/{name}/index.html"),
        }
    }

    /// `good` works, `partial` links to a page that always fails, `bad` doesn't exist.
    fn fixture() -> (
        tempfile::TempDir,
        Config,
        tokio::runtime::Runtime,
        Server,
        Vec<Target>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::default()
        };
        cfg.ensure_layout().unwrap();
        cfg.crawler.delay_between_requests_ms = 0;
        cfg.crawler.max_retries = 0;
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = rt.block_on(serve(|path, _| {
            let page = |word: &str, link: &str| {
                Resp::html(format!(
                    "<main><h1>{word}</h1><p>All about {word} things.</p>{link}</main>"
                ))
            };
            match path {
                "/good/index.html" => page("zebra", ""),
                "/partial/index.html" => page("yak", r#"<a href="broken.html">x</a>"#),
                "/partial/broken.html" => Resp::status(500),
                _ => Resp::status(404),
            }
        }));
        // `bad` first: it must not stop the others.
        let targets = ["bad", "good", "partial"].map(|n| target(n, &server.base));
        (dir, cfg, rt, server, targets.into())
    }

    #[test]
    fn every_status_has_its_action() {
        let source = |name: &str, status| DocumentationSource {
            id: name.into(),
            name: name.into(),
            base_url: target(name, "https://docs.rs").url,
            created_at: String::new(),
            updated_at: String::new(),
            last_indexed_at: None,
            status,
            imported_at: None,
        };
        let cases = [
            ("pending", Status::Pending, Action::Index),
            ("failed", Status::Failed, Action::Index),
            ("crawling", Status::Crawling, Action::Index),
            ("indexed", Status::Indexed, Action::Skip),
            ("partial", Status::PartiallyIndexed, Action::SkipPartial),
        ];
        let mut sources: Vec<_> = cases.iter().map(|c| source(c.0, c.1)).collect();
        sources.push(source("no-longer-in-the-lockfile", Status::Pending));
        let mut targets: Vec<_> = cases
            .iter()
            .map(|c| target(c.0, "https://docs.rs"))
            .collect();
        targets.push(target("new", "https://docs.rs"));

        let got: Vec<_> = plan(targets, &sources).into_iter().map(|p| p.1).collect();
        let mut want: Vec<_> = cases.iter().map(|c| c.2).collect();
        want.push(Action::Register);
        assert_eq!(got, want);
    }

    #[test]
    fn one_bad_target_does_not_stop_the_rest_and_a_second_run_skips() {
        let (_dir, cfg, _rt, server, targets) = fixture();
        let first = run(&cfg, targets.clone(), LOCAL).unwrap();
        let want = Summary {
            indexed: 1,
            partial: 1,
            failed: 1,
            skipped: 0,
        };
        assert_eq!(first, want);
        let hits = SearchService::open(&cfg)
            .unwrap()
            .search("zebra", None, None)
            .unwrap();
        assert_eq!(hits.results.len(), 1);

        let before = server.hits().len();
        let second = run(&cfg, targets, LOCAL).unwrap();
        assert_eq!((second.skipped, second.failed), (2, 1));
        let again = server.hits().split_off(before);
        assert!(
            !again
                .iter()
                .any(|p| p.starts_with("/good") || p.starts_with("/partial")),
            "{again:?}"
        );
    }

    #[test]
    fn an_interrupted_run_is_recovered_and_continued() {
        let (_dir, cfg, _rt, _server, targets) = fixture();
        {
            // What Ctrl-C during the first crawl leaves: a registered source and an open op.
            let store = Store::open(&cfg).unwrap();
            let s = store
                .db
                .add_source(&targets[1].name, &targets[1].url)
                .unwrap();
            store.db.start_operation("index", Some(&s.id)).unwrap();
        }
        assert_eq!(run(&cfg, targets, LOCAL).unwrap().indexed, 1);
        let store = Store::open(&cfg).unwrap();
        assert!(store.db.incomplete_operations().unwrap().is_empty());
    }

    #[test]
    fn a_held_lock_or_a_dry_run_registers_nothing() {
        let (_dir, cfg, _rt, server, targets) = fixture();
        dry_run(&cfg, targets.clone()).unwrap();
        assert!(!cfg.data_dir.join("metadata.db").exists());

        let holder = Store::open(&cfg).unwrap();
        let err = run(&cfg, targets.clone(), LOCAL).unwrap_err();
        assert!(matches!(err, RefDeskError::WriterLockUnavailable), "{err}");
        dry_run(&cfg, targets).unwrap();
        assert!(holder.db.list_sources().unwrap().is_empty());
        assert!(server.hits().is_empty());
    }

    #[test]
    fn the_lockfile_is_found_in_a_parent() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("crates/app/src");
        std::fs::create_dir_all(&deep).unwrap();
        let lock = dir.path().join("Cargo.lock");
        std::fs::write(&lock, "").unwrap();
        assert_eq!(find_lock(&deep).unwrap(), lock);
    }

    #[test]
    fn a_crate_target_has_the_id_its_source_gets() {
        let c = Crate {
            name: "serde-json".into(),
            version: "1.0.0+x".into(),
        };
        let t = Target::from_crate(&c).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("m.db"), 1000).unwrap();
        assert_eq!(db.add_source(&t.name, &t.url).unwrap().id, t.id());
    }
}
