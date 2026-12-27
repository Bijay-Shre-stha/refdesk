//! The built-in catalog: where the docs of popular packages live, and the ready-made packs in
//! the `refdesk-packs` repository. Each pack's size and SHA-256 are compiled in, so a file
//! swapped in that repository is refused.
// ponytail: adding or updating a pack needs a RefDesk release. Move to a signed, downloadable
// catalog if packs start changing more often than releases.

use std::collections::HashSet;
use std::io::Write;
use std::time::Duration;

use refdesk_core::config::Storage;
use refdesk_core::{RefDeskError, Result};
use refdesk_crawler::validate_source_url;
use refdesk_indexer::pack::{self, Pack};
use serde::Deserialize;

const PACKS: &str = "https://github.com/Bijay-Shre-stha/refdesk-packs/releases/download/";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    /// `cargo:tokio`, `npm:react`, `pypi:requests`.
    pub packages: Vec<String>,
    /// The version the docs cover; none for a site that always documents the latest one.
    pub version: Option<String>,
    pub url: String,
    /// The docs' license. None = unclear, so we may not redistribute them as a pack.
    pub license: Option<License>,
    pub pack: Option<PackFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct License {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackFile {
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

impl Entry {
    /// `django@6.0`, or `react` for a site without versions.
    pub fn label(&self) -> String {
        match &self.version {
            Some(v) => format!("{}@{v}", self.name),
            None => self.name.clone(),
        }
    }

    /// Whether the docs cover `installed`: docs for "6.0" cover 6.0.3, not 6.1 or 6.01.
    pub fn covers(&self, installed: &str) -> bool {
        self.version.as_deref().is_some_and(|v| {
            installed
                .strip_prefix(v)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    }
}

pub fn builtin() -> Result<Vec<Entry>> {
    parse(include_str!("../catalog.json"))
}

fn parse(json: &str) -> Result<Vec<Entry>> {
    let bad = |m: String| RefDeskError::InvalidInput(format!("catalog: {m}"));
    let entries: Vec<Entry> = serde_json::from_str(json).map_err(|e| bad(e.to_string()))?;
    let mut labels = HashSet::new();
    for e in &entries {
        let label = e.label();
        let check = |ok: bool, what: &str| {
            if ok {
                Ok(())
            } else {
                Err(bad(format!("{label}: {what}")))
            }
        };
        check(labels.insert(label.clone()), "listed twice")?;
        check(!e.name.is_empty() && !e.name.contains('@'), "bad name")?;
        let known = |p: &String| {
            p.split_once(':')
                .is_some_and(|(eco, n)| ["cargo", "npm", "pypi"].contains(&eco) && !n.is_empty())
        };
        check(
            !e.packages.is_empty() && e.packages.iter().all(known),
            "bad packages",
        )?;
        check(
            validate_source_url(&e.url)?.as_str() == e.url,
            "url is not in its normal form",
        )?;
        if let Some(l) = &e.license {
            check(
                !l.name.is_empty() && l.url.starts_with("https://"),
                "bad license",
            )?;
        }
        if let Some(p) = &e.pack {
            check(e.license.is_some(), "a pack needs a license")?;
            check(p.url.starts_with(PACKS), "pack is not in refdesk-packs")?;
            check(p.size > 0, "bad pack size")?;
            let hex = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
            check(
                p.sha256.len() == 64 && p.sha256.bytes().all(hex),
                "bad pack sha256",
            )?;
        }
    }
    Ok(entries)
}

/// Entries whose name or a package name contains `text`, in catalog order.
pub fn search<'a>(entries: &'a [Entry], text: &str) -> Vec<&'a Entry> {
    let text = text.to_lowercase();
    entries
        .iter()
        .filter(|e| e.name.contains(&text) || e.packages.iter().any(|p| p.contains(&text)))
        .collect()
}

/// The entry for `name` or `name@version`. A bare name gets the first one listed: the newest.
pub fn find<'a>(entries: &'a [Entry], spec: &str) -> Option<&'a Entry> {
    entries.iter().find(|e| e.name == spec || e.label() == spec)
}

/// The docs for a package such as `npm:react`: the entry covering `installed`, else the newest.
pub fn docs_for<'a>(entries: &'a [Entry], package: &str, installed: &str) -> Option<&'a Entry> {
    let of = || {
        entries
            .iter()
            .filter(|e| e.packages.iter().any(|p| p == package))
    };
    of().find(|e| e.covers(installed)).or_else(|| of().next())
}

/// Download `file` and check it completely: size, SHA-256, every [`pack::read`] check, and that
/// it holds the docs of `source_url`. Nothing is written but a temporary file.
pub fn fetch(file: &PackFile, source_url: &str, limits: &Storage) -> Result<Pack> {
    let invalid = |m: String| RefDeskError::InvalidPack(format!("{}: {m}", file.url));
    if file.size > limits.pack_max_bytes {
        return Err(invalid(format!(
            "{} bytes, over storage.pack_max_bytes ({})",
            file.size, limits.pack_max_bytes
        )));
    }
    let mut bytes = Vec::new();
    self_update::Download::from_url(&file.url)
        .max_download_size(file.size)
        .timeout(DOWNLOAD_TIMEOUT)
        .download_to(&mut bytes)
        .map_err(|e| invalid(format!("download failed: {e}")))?;
    if bytes.len() as u64 != file.size || pack::sha256_hex(&bytes) != file.sha256 {
        return Err(invalid(
            "refused: it is not the file this RefDesk release expects".into(),
        ));
    }
    let mut tmp = tempfile::NamedTempFile::new()?;
    tmp.write_all(&bytes)?;
    drop(bytes); // `read` holds the whole pack again
    let pack = pack::read(tmp.path(), limits)?;
    if pack.source.base_url != source_url {
        return Err(invalid(format!(
            "it holds {}, not {source_url}",
            pack.source.base_url
        )));
    }
    Ok(pack)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use refdesk_crawler::test_server::{Resp, Server, serve};

    pub fn entry(name: &str, packages: &[&str], version: Option<&str>) -> Entry {
        Entry {
            name: name.into(),
            packages: packages.iter().map(|p| p.to_string()).collect(),
            version: version.map(String::from),
            url: format!("https://{name}.example/docs/{}", version.unwrap_or("")),
            license: None,
            pack: None,
        }
    }

    pub fn pack_file(url: String, body: &[u8]) -> PackFile {
        PackFile {
            url,
            size: body.len() as u64,
            sha256: pack::sha256_hex(body),
        }
    }

    #[test]
    fn the_builtin_catalog_is_valid() {
        let entries = builtin().unwrap();
        assert!(entries.len() >= 20);
        // A crate's pack is found by its docs.rs URL, so that must be the one `sync` builds.
        for e in &entries {
            for name in e.packages.iter().filter_map(|p| p.strip_prefix("cargo:")) {
                let c = crate::cargo_lock::Crate {
                    name: name.into(),
                    version: e.version.clone().expect("a crate entry has a version"),
                };
                assert_eq!(e.url, c.docs_url());
            }
        }
    }

    #[test]
    fn bad_entries_are_refused() {
        let pack = format!(
            r#"{{"url":"{PACKS}v1/a.rdpack","size":1,"sha256":"{}"}}"#,
            "a".repeat(64)
        );
        let json = |license: &str, pack: &str, extra: &str| {
            format!(
                r#"{{"name":"a","packages":["npm:a"],"url":"https://a.test/","license":{license},"pack":{pack}{extra}}}"#
            )
        };
        let mit = r#"{"name":"MIT","url":"https://a.test/LICENSE"}"#;
        let good = json(mit, &pack, "");
        assert_eq!(parse(&format!("[{good}]")).unwrap().len(), 1);
        for (why, bad) in [
            ("twice", format!("{good},{good}")),
            ("no license", json("null", &pack, "")),
            ("unknown field", json(mit, &pack, r#","x":1"#)),
            (
                "other host",
                json(mit, &pack.replace("github.com", "evil.test"), ""),
            ),
            ("short hash", json(mit, &pack.replace("aaaa", "a"), "")),
            ("ecosystem", good.replace("npm:a", "gem:a")),
            (
                "private",
                good.replace("https://a.test/\"", "http://127.0.0.1/\""),
            ),
        ] {
            assert!(parse(&format!("[{bad}]")).is_err(), "{why}");
        }
    }

    #[test]
    fn lookups_prefer_the_covering_version() {
        let all = [
            entry("django", &["pypi:django"], Some("6.0")),
            entry("django", &["pypi:django"], Some("5.2")),
            entry("react", &["npm:react", "npm:react-dom"], None),
        ];
        let docs = |v| docs_for(&all, "pypi:django", v).unwrap().label();
        assert_eq!(docs("5.2.9"), "django@5.2");
        assert_eq!(docs("5.20"), "django@6.0"); // 5.2 doesn't cover 5.20: the newest
        assert!(docs_for(&all, "npm:django", "5.2").is_none());
        assert_eq!(find(&all, "django").unwrap().label(), "django@6.0");
        assert_eq!(find(&all, "django@5.2").unwrap().label(), "django@5.2");
        assert!(find(&all, "django@4").is_none());
        assert_eq!(search(&all, "React-DOM").len(), 1);
    }

    fn server(rt: &tokio::runtime::Runtime, body: &'static [u8], length: bool) -> Server {
        rt.block_on(serve(move |_, _| {
            let mut r = Resp::new(200, "application/octet-stream", body);
            r.length = length;
            r
        }))
    }

    fn refusal(file: &PackFile, limits: &Storage) -> String {
        let e = fetch(file, "https://a.test/", limits).unwrap_err();
        assert!(matches!(e, RefDeskError::InvalidPack(_)), "{e}");
        e.to_string()
    }

    #[test]
    fn a_wrong_hash_is_refused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let s = server(&rt, b"swapped!", true);
        let file = pack_file(format!("{}/a", s.base), b"original");
        assert!(refusal(&file, &Storage::default()).contains("not the file"));
    }

    #[test]
    fn a_wrong_size_is_refused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        // With and without a Content-Length to trust.
        for length in [true, false] {
            let s = server(&rt, b"original and more", length);
            let file = pack_file(format!("{}/a", s.base), b"original");
            assert!(refusal(&file, &Storage::default()).contains("download failed"));
        }
    }

    #[test]
    fn a_cut_off_download_is_refused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let s = server(&rt, b"orig", false);
        let file = pack_file(format!("{}/a", s.base), b"original");
        assert!(refusal(&file, &Storage::default()).contains("not the file"));
    }

    #[test]
    fn an_oversized_pack_is_never_requested() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let s = server(&rt, b"original", true);
        let file = pack_file(format!("{}/a", s.base), b"original");
        let limits = Storage {
            pack_max_bytes: 7,
            ..Storage::default()
        };
        assert!(refusal(&file, &limits).contains("pack_max_bytes"));
        assert!(s.hits().is_empty());
    }
}
