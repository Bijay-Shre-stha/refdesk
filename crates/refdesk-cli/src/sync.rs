//! `refdesk sync`: index the docs for every dependency in a lockfile that isn't indexed yet.
//! Each one goes through [`Store::import`] or [`Store::sync`], so journaling and recovery are
//! unchanged.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use refdesk_core::{
    Config, DocumentationSource, RefDeskError, Result, SourceStatus as Status, stable_id,
};
use refdesk_crawler::{NetworkPolicy, resolve, validate_source_url};
use refdesk_indexer::{Mode, Store};
use refdesk_storage::Db;

use crate::cargo_lock::{self, Crate};
use crate::catalog::{self, Entry, PackFile};
use crate::lockfiles;

/// A docs site `sync` wants indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    pub url: String,
    /// A ready-made pack of this site, used instead of crawling it.
    pub pack: Option<PackFile>,
    /// For a crate, [`Crate::docs_root`]: `url` is a guess at the library directory in it.
    pub root: Option<String>,
}

impl Target {
    fn from_crate(c: &Crate, catalog: &[Entry]) -> Result<Self> {
        let url = validate_source_url(&c.docs_url())?.to_string();
        // The URL holds the version, so this only finds a pack of exactly this version.
        let pack = catalog.iter().find(|e| e.url == url);
        Ok(Self {
            name: c.source_name(),
            pack: pack.and_then(|e| e.pack.clone()),
            url,
            root: Some(c.docs_root()),
        })
    }

    fn from_entry(e: &Entry) -> Self {
        Self {
            name: e.label(),
            url: e.url.clone(),
            pack: e.pack.clone(),
            root: None,
        }
    }

    /// The library name if `url` is the top page of a library in this crate's `root`.
    fn library<'a>(&self, url: &'a str) -> Option<&'a str> {
        let lib = url.strip_prefix(self.root.as_ref()?)?;
        let lib = lib.trim_end_matches("index.html").trim_end_matches('/');
        (!lib.is_empty() && !lib.contains('/')).then_some(lib)
    }

    /// Replace the guess with the library docs.rs redirects to. On any failure the guess stays,
    /// and indexing it reports the problem.
    fn find_library(&mut self, cfg: &Config, policy: NetworkPolicy) {
        let Some(root) = &self.root else { return };
        // `resolve` checks the address itself.
        let Ok(from) = root.parse() else { return };
        match resolve(&cfg.crawler, &from, policy) {
            Ok(u) => {
                if let Some(lib) = self.library(u.as_str()) {
                    self.url = format!("{root}{lib}/index.html");
                }
            }
            Err(e) => tracing::debug!("{e}"),
        }
    }

    /// The ID `Db::add_source` gives this URL.
    fn id(&self) -> String {
        stable_id("src", &[&self.url])
    }
}

/// What the lockfiles ask for.
#[derive(Debug, Default)]
pub struct Wanted {
    /// One per docs site, in lockfile order.
    pub targets: Vec<Target>,
    /// Where the docs and the installed version differ.
    pub notes: Vec<String>,
    /// npm and Python packages the catalog doesn't know.
    pub unknown: BTreeSet<String>,
}

/// Turn lockfiles (path and text) into docs sites. A crate's docs are on docs.rs; an npm or
/// Python package has to be in the catalog. `only` keeps the named packages, direct or not.
pub fn wanted(
    locks: &[(PathBuf, String)],
    only: &[String],
    all: bool,
    catalog: &[Entry],
) -> Result<Wanted> {
    let direct_only = !all && only.is_empty();
    let (mut out, mut seen) = (Wanted::default(), BTreeSet::new());
    let add = |out: &mut Wanted, t: Target| {
        // react and react-dom share one site.
        if !out.targets.iter().any(|x| x.url == t.url) {
            out.targets.push(t);
        }
    };
    for (path, text) in locks {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let (ecosystem, packages) = if file.ends_with(".json") {
            ("npm", lockfiles::npm(text, direct_only))
        } else if file == "uv.lock" {
            ("pypi", lockfiles::uv(text, direct_only))
        } else {
            for c in cargo_lock::crates(text, &[], direct_only)? {
                if only.is_empty() || only.contains(&c.name) {
                    add(&mut out, Target::from_crate(&c, catalog)?);
                    seen.insert(c.name);
                }
            }
            continue;
        };
        let packages = match packages {
            // An old or broken lockfile doesn't stop the ones beside it.
            Err(e) if locks.len() > 1 => {
                out.notes.push(format!("skipped {}: {e}", path.display()));
                continue;
            }
            p => p?,
        };
        for (name, version) in packages {
            // Both are printed, and a lockfile may come from an untrusted repository.
            if [&name, &version]
                .iter()
                .any(|s| s.contains(char::is_control))
            {
                return Err(RefDeskError::InvalidInput(format!(
                    "{file}: invalid package {name:?} {version:?}"
                )));
            }
            if !only.is_empty() && !only.contains(&name) {
                continue;
            }
            match catalog::docs_for(catalog, &format!("{ecosystem}:{name}"), &version) {
                Some(e) => {
                    if !e.covers(&version) {
                        let docs = e.version.as_deref().unwrap_or("the latest version");
                        out.notes.push(format!(
                            "{name} {version} is installed; its docs cover {docs}"
                        ));
                    }
                    add(&mut out, Target::from_entry(e));
                }
                None => {
                    out.unknown.insert(name.clone());
                }
            }
            seen.insert(name);
        }
    }
    match only.iter().find(|n| !seen.contains(*n)) {
        Some(missing) => Err(RefDeskError::InvalidInput(format!(
            "{missing} is not a registry package in the lockfile"
        ))),
        None => Ok(out),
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
        .map(|mut t| {
            // A crate may be registered under its real library name, beside a failed guess.
            let known = sources
                .iter()
                .filter(|s| s.base_url == t.url || t.library(&s.base_url).is_some())
                .min_by_key(|s| match s.status {
                    Status::Indexed => 0,
                    Status::PartiallyIndexed => 1,
                    _ => 2,
                });
            if let Some(s) = known {
                t.url.clone_from(&s.base_url);
            }
            let action = match known.map(|s| s.status) {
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
            Action::Register | Action::Index if t.pack.is_some() => "pack",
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
    for (i, (mut t, action)) in todo.into_iter().enumerate() {
        let at = format!("[{}/{total}] {}", i + 1, t.name);
        if matches!(action, Action::Register | Action::Index) && t.pack.is_none() {
            t.find_library(cfg, policy);
        }
        let id = t.id();
        let registered = store.db.get_source(&id).is_ok();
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
            Action::Register | Action::Index => {}
        }
        if let Some(file) = &t.pack {
            // A pack that can't be used is no loss: nothing was imported, so crawl instead.
            let imported = catalog::fetch(file, &t.url, &cfg.storage).and_then(|p| {
                let docs = p.manifest.documents;
                store.import(p, Some(&t.name), registered)?;
                Ok(docs)
            });
            match imported {
                Ok(docs) => {
                    println!("{at}: imported a ready-made pack ({docs} documents)");
                    sum.indexed += 1;
                    continue;
                }
                Err(e) => eprintln!("{at}: {e}\nCrawling the site instead."),
            }
        }
        println!("{at}: indexing {}", t.url);
        let synced = if registered {
            Ok(())
        } else {
            store.db.add_source(&t.name, &t.url).map(|_| ())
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

const LOCKFILES: [&str; 3] = ["Cargo.lock", "package-lock.json", "uv.lock"];

/// Every known lockfile in `dir`, or in its nearest parent that has one.
pub fn find_locks(dir: &Path) -> Result<Vec<PathBuf>> {
    dir.ancestors()
        .map(|d| LOCKFILES.map(|f| d.join(f)))
        .map(|files| files.into_iter().filter(|p| p.is_file()).collect())
        .find(|found: &Vec<_>| !found.is_empty())
        .ok_or_else(|| {
            RefDeskError::InvalidInput(format!(
                "no {} in {} or its parent directories; pass one with --lock <path>",
                LOCKFILES.join(", "),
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
            pack: None,
            root: None,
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
    fn every_lockfile_of_the_nearest_parent_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("crates/app/src");
        std::fs::create_dir_all(&deep).unwrap();
        let locks = ["Cargo.lock", "uv.lock"].map(|f| dir.path().join(f));
        for l in &locks {
            std::fs::write(l, "").unwrap();
        }
        assert_eq!(find_locks(&deep).unwrap(), locks);
        let nearer = dir.path().join("crates/package-lock.json");
        std::fs::write(&nearer, "").unwrap();
        assert_eq!(find_locks(&deep).unwrap(), [nearer]);
    }

    #[test]
    fn a_custom_library_name_is_read_from_the_redirect() {
        let (_dir, cfg, rt, _site, _) = fixture();
        let docs = rt.block_on(serve(|path, _| match path {
            "/md-5/1.0.0/" => Resp::redirect("/md-5/1.0.0/md5/"),
            "/md-5/1.0.0/md5/" | "/md-5/1.0.0/md5/index.html" => {
                Resp::html("<main><h1>md5</h1><p>The quokka digest.</p></main>")
            }
            _ => Resp::status(404),
        }));
        let root = format!("{}/md-5/1.0.0/", docs.base);
        let crate_ = Target {
            name: "md-5@1.0.0".into(),
            url: format!("{root}md_5/index.html"),
            pack: None,
            root: Some(root.clone()),
        };
        // What an earlier version left behind: the wrong guess, registered and failed.
        let store = Store::open(&cfg).unwrap();
        store.db.add_source("md-5@1.0.0", &crate_.url).unwrap();
        drop(store);

        let first = run(&cfg, vec![crate_.clone()], LOCAL).unwrap();
        assert_eq!((first.indexed, first.failed), (1, 0));
        let search = SearchService::open(&cfg).unwrap();
        let hits = search.search("quokka", None, None).unwrap();
        assert_eq!(hits.results[0].url, format!("{root}md5/index.html"));

        // The next run knows it by its real name, and asks docs.rs nothing.
        let before = docs.hits().len();
        assert_eq!(run(&cfg, vec![crate_], LOCAL).unwrap().skipped, 1);
        assert_eq!(docs.hits().len(), before);
    }

    #[test]
    fn a_crate_target_has_the_id_its_source_gets() {
        let c = Crate {
            name: "serde-json".into(),
            version: "1.0.0+x".into(),
        };
        let t = Target::from_crate(&c, &[]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("m.db"), 1000).unwrap();
        assert_eq!(db.add_source(&t.name, &t.url).unwrap().id, t.id());
    }

    #[test]
    fn npm_and_python_packages_are_matched_through_the_catalog() {
        use crate::catalog::tests::entry;
        let catalog = [
            entry("react", &["npm:react", "npm:react-dom"], None),
            entry("vite", &["npm:vite"], Some("7")),
            entry("django", &["pypi:django"], Some("5.2")),
            entry("flask", &["pypi:flask", "npm:zod"], Some("3")), // npm:zod shares the site
        ];
        let lock = |f: &str, text: &str| (PathBuf::from("/p").join(f), text.to_string());
        let locks = [
            lock("package-lock.json", lockfiles::tests::NPM),
            lock("uv.lock", lockfiles::tests::UV),
        ];
        let w = wanted(&locks, &[], false, &catalog).unwrap();
        let names: Vec<_> = w.targets.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["react", "vite@7", "flask@3", "django@5.2"]);
        assert_eq!(
            w.notes,
            [
                "react 18.3.1 is installed; its docs cover the latest version",
                "react 19.2.1 is installed; its docs cover the latest version",
                "django 6.0.1 is installed; its docs cover 5.2",
            ]
        );
        let unknown: Vec<_> = w.unknown.iter().map(String::as_str).collect();
        assert_eq!(unknown, ["@scope/ui", "numpy", "pytest", "requests"]);

        // An npm 6 lockfile is only a note when there is another one to read.
        let old = lock("package-lock.json", r#"{"lockfileVersion":1}"#);
        assert!(wanted(std::slice::from_ref(&old), &[], false, &catalog).is_err());
        let w = wanted(&[old, locks[1].clone()], &[], false, &catalog).unwrap();
        assert_eq!(w.targets.len(), 2);
        assert!(w.notes[0].contains("skipped"), "{:?}", w.notes);

        let one = wanted(&locks, &["vite".into()], false, &catalog).unwrap();
        assert_eq!((one.targets.len(), one.unknown.len()), (1, 0));
        let e = wanted(&locks, &["nope".into()], false, &catalog).unwrap_err();
        assert!(e.to_string().contains("nope"), "{e}");
    }

    #[test]
    fn a_crate_uses_only_a_pack_of_its_exact_version() {
        use crate::catalog::tests::{entry, pack_file};
        let mut e = entry("tokio", &["cargo:tokio"], Some("1.40.0"));
        e.url = "https://docs.rs/tokio/1.40.0/tokio/index.html".into();
        e.pack = Some(pack_file("https://x.test/p".into(), b"x"));
        let target = |version: &str| {
            let c = Crate {
                name: "tokio".into(),
                version: version.into(),
            };
            Target::from_crate(&c, std::slice::from_ref(&e)).unwrap()
        };
        assert!(target("1.40.0").pack.is_some());
        assert!(target("1.40.1").pack.is_none());
    }

    #[test]
    fn a_pack_replaces_the_crawl_and_a_bad_one_falls_back_to_it() {
        use crate::catalog::tests::pack_file;
        use refdesk_indexer::pack;
        // The site is indexed and exported on one machine...
        let (dir, cfg, rt, site, targets) = fixture();
        let good = targets[1].clone();
        run(&cfg, vec![good.clone()], LOCAL).unwrap();
        let file = dir.path().join("good.rdpack");
        pack::export(&cfg, &good.id(), &file).unwrap();
        let bytes = std::fs::read(&file).unwrap();
        let served = bytes.clone();
        let packs = rt.block_on(serve(move |_, _| {
            Resp::new(200, "application/octet-stream", served.clone())
        }));
        let mut packed = good.clone();
        packed.pack = Some(pack_file(format!("{}/good", packs.base), &bytes));

        // ...and a second one gets it without a request to the site, registered before or not.
        for registered in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let cfg = Config {
                data_dir: dir.path().to_path_buf(),
                ..cfg.clone()
            };
            cfg.ensure_layout().unwrap();
            if registered {
                let store = Store::open(&cfg).unwrap();
                store.db.add_source(&good.name, &good.url).unwrap();
            }
            let before = site.hits().len();
            assert_eq!(run(&cfg, vec![packed.clone()], LOCAL).unwrap().indexed, 1);
            assert_eq!(site.hits().len(), before, "the site was crawled");
            let search = SearchService::open(&cfg).unwrap();
            let hits = search.search("zebra", None, None).unwrap();
            assert_eq!(hits.results.len(), 1);
        }

        let dir = tempfile::tempdir().unwrap();
        let cfg = Config {
            data_dir: dir.path().to_path_buf(),
            ..cfg
        };
        cfg.ensure_layout().unwrap();
        packed.pack.as_mut().unwrap().sha256 = "0".repeat(64);
        let before = site.hits().len();
        assert_eq!(run(&cfg, vec![packed], LOCAL).unwrap().indexed, 1);
        assert!(site.hits().len() > before, "no crawl after a refused pack");
    }
}
