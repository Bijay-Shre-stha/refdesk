//! `refdesk update` and the daily "newer version" notice. Never reachable from `serve`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use refdesk_core::{RefDeskError, Result};
use refdesk_indexer::WriterLock;
use self_update::backends::github::{Update, UpdateBuilder};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const GITHUB_API: &str = "https://api.github.com";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

// ponytail: SHA256SUMS.txt catches broken downloads, not a hijacked release (both come from
// the same release). Add artifact attestation or minisign checks when that threat matters.
fn updater(api: &str, current: &str) -> UpdateBuilder {
    let mut b = Update::configure();
    b.api_base_url(api)
        .repo_owner("Bijay-Shre-stha")
        .repo_name("refdesk")
        .bin_name("refdesk")
        // release.yml packs `refdesk-v<version>-<target>/refdesk[.exe]`.
        .bin_path_in_archive("refdesk-v{{ version }}-{{ target }}/{{ bin }}")
        .current_version(current)
        .checksum_from_asset("SHA256SUMS.txt")
        .no_confirm(true)
        .show_output(false)
        .show_download_progress(false);
    if api == GITHUB_API {
        // GH_TOKEN / GITHUB_TOKEN: needed while the repo is private, and lifts the 60/h limit.
        b.auth_token_from_env();
    }
    b
}

/// The latest published release version.
pub fn latest(api: &str, timeout: Duration) -> Result<String> {
    let releases = updater(api, CURRENT)
        .timeout(timeout)
        .build()
        .map_err(map_err)?
        .get_latest_release()
        .map_err(map_err)?;
    releases
        .latest()
        .map(|r| r.version().to_string())
        .ok_or_else(|| RefDeskError::UpdateFailed("no release found".into()))
}

/// The writer lock of every existing data dir: while held, no index write is running.
fn lock_all(data_dirs: &[PathBuf]) -> Result<Vec<WriterLock>> {
    data_dirs
        .iter()
        .filter(|d| d.exists())
        .map(|d| WriterLock::acquire(d))
        .collect()
}

/// Replace `install` with the latest release. The download is verified into a staged file
/// beside `install` without any lock; the writer locks are held only for the swap itself.
/// Returns `Some(new_version)`, or `None` when already up to date.
pub fn update(
    data_dirs: &[PathBuf],
    api: &str,
    install: &Path,
    current: &str,
) -> Result<Option<String>> {
    drop(lock_all(data_dirs)?); // fail fast, before downloading, if an index write is running
    let staged = install.with_file_name(format!(
        ".refdesk-update-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    let status = updater(api, current)
        .bin_install_path(&staged)
        .build()
        .map_err(map_err)?
        .update()
        .map_err(map_err);
    let swapped = match &status {
        Ok(s) if s.is_updated() => lock_all(data_dirs).and_then(|_locks| swap(&staged, install)),
        _ => Ok(()),
    };
    let _ = std::fs::remove_file(&staged); // gone after a swap; cleanup after any failure
    swapped?;
    let status = status?;
    Ok(status.is_updated().then(|| status.version().to_string()))
}

/// Move `staged` over `install`; the running exe needs `self_replace` (Windows can't overwrite it).
fn swap(staged: &Path, install: &Path) -> Result<()> {
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    let running = std::env::current_exe().ok();
    let res = if running.is_some_and(|r| canon(&r) == canon(install)) {
        self_replace::self_replace(staged).and_then(|()| std::fs::remove_file(staged))
    } else {
        std::fs::rename(staged, install)
    };
    res.map_err(|e| RefDeskError::UpdateReplaceFailed(format!("{}: {e}", install.display())))
}

fn map_err(e: self_update::Error) -> RefDeskError {
    use self_update::Error as E;
    match e {
        E::NoReleaseFound {
            target: Some(t), ..
        } => RefDeskError::UpdateNoAsset(t),
        E::ChecksumMismatch { .. } | E::ChecksumSourceInvalid { .. } => {
            RefDeskError::UpdateChecksum(e.to_string())
        }
        // Only the staged copy is written here; `swap` reports failures on the real binary.
        E::InstallPathNotWritable { .. } => RefDeskError::UpdateReplaceFailed(e.to_string()),
        e => RefDeskError::UpdateFailed(e.to_string()),
    }
}

/// Whether `exe` lives in cargo's bin dir, which cargo tracks: `cargo install` must update it.
pub fn installed_by_cargo(exe: &Path, cargo_home: Option<PathBuf>) -> bool {
    let Some(bin) = cargo_home
        .or_else(|| std::env::home_dir().map(|h| h.join(".cargo")))
        .map(|c| c.join("bin"))
    else {
        return false;
    };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(exe).starts_with(canon(&bin))
}

#[derive(Serialize, Deserialize)]
struct Cache {
    checked_at: String,
    latest: String,
}

/// The "newer version" line, if any. `fetch` runs at most once per 24 h of `checked_at`, failed
/// attempts included; a failure (offline, rate limit, bad cache) is silent and keeps the old
/// `latest`.
pub fn notice(
    enabled: bool,
    cache: &Path,
    now: OffsetDateTime,
    current: &str,
    fetch: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if !enabled {
        return None;
    }
    let old: Option<Cache> = std::fs::read(cache)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let fresh = old
        .as_ref()
        .and_then(|c| OffsetDateTime::parse(&c.checked_at, &Rfc3339).ok())
        .is_some_and(|t| t <= now && now - t < time::Duration::hours(24));
    let latest = if fresh {
        old?.latest
    } else {
        // A failed check keeps the old version (or ours) but is recorded, so an offline user
        // isn't retried on every command.
        let latest = fetch()
            .or_else(|| old.map(|c| c.latest))
            .unwrap_or_else(|| current.to_string());
        let c = Cache {
            checked_at: now.format(&Rfc3339).ok()?,
            latest,
        };
        // Write then rename, so a concurrent command never reads a half-written cache.
        let tmp = cache.with_extension(format!("json.{}", std::process::id()));
        let written = std::fs::write(&tmp, serde_json::to_vec(&c).ok()?)
            .and_then(|()| std::fs::rename(&tmp, cache));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        c.latest
    };
    self_update::version::bump_is_greater(current, &latest)
        .unwrap_or(false)
        .then(|| {
            format!(
                "refdesk {latest} is available (you have {current}). Run `refdesk update`, or set `update_check = false` in config.toml to hide this."
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use refdesk_crawler::test_server::{Resp, serve};
    use sha2::{Digest, Sha256};
    use std::cell::Cell;

    const NEW: &str = "9.9.9";

    /// A `.tar.gz` laid out like release.yml's, holding `body` as the binary.
    fn archive(body: &[u8]) -> Vec<u8> {
        let dir = format!("refdesk-v{NEW}-{}", self_update::get_target());
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        let bin = format!("{dir}/refdesk{}", std::env::consts::EXE_SUFFIX);
        tar.append_data(&mut h, bin, body).unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn hex(b: &[u8]) -> String {
        Sha256::digest(b)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect()
    }

    /// Fake GitHub API and assets; `sums(asset, archive)` gives the SHA256SUMS.txt body.
    fn fake_release(
        rt: &tokio::runtime::Runtime,
        sums: impl Fn(&str, &[u8]) -> String + Send + Sync + 'static,
    ) -> String {
        fake_release_with(rt, sums, || {})
    }

    /// As [`fake_release`], running `on_download` while serving the archive.
    fn fake_release_with(
        rt: &tokio::runtime::Runtime,
        sums: impl Fn(&str, &[u8]) -> String + Send + Sync + 'static,
        on_download: impl Fn() + Send + Sync + 'static,
    ) -> String {
        let asset = format!("refdesk-v{NEW}-{}.tar.gz", self_update::get_target());
        let tgz = archive(b"new binary");
        rt.block_on(serve(move |path, base| {
            let release = serde_json::json!({
                "tag_name": format!("v{NEW}"),
                "created_at": "2026-12-01T00:00:00Z",
                "assets": [
                    { "name": asset, "url": format!("{base}/dl/{asset}") },
                    { "name": "SHA256SUMS.txt", "url": format!("{base}/dl/SHA256SUMS.txt") },
                ],
            });
            match path {
                p if p.ends_with("/releases/latest") => {
                    Resp::new(200, "application/json", release.to_string())
                }
                p if p.contains("/releases") => {
                    Resp::new(200, "application/json", format!("[{release}]"))
                }
                "/dl/SHA256SUMS.txt" => Resp::new(200, "text/plain", sums(&asset, &tgz)),
                p if p == format!("/dl/{asset}") => {
                    on_download();
                    Resp::new(200, "application/octet-stream", tgz.clone())
                }
                _ => Resp::status(404),
            }
        }))
        .base
    }

    /// A tempdir data dir holding a stand-in binary (never the test binary itself).
    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir
            .path()
            .join(format!("refdesk{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&exe, b"old binary").unwrap();
        (dir, exe)
    }

    fn good_sums(asset: &str, tgz: &[u8]) -> String {
        format!("{}  {asset}\n", hex(tgz))
    }

    #[test]
    fn newer_release_replaces_the_binary() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let api = fake_release(&rt, good_sums);
        let (dir, exe) = setup();
        let r = update(&[dir.path().into()], &api, &exe, "0.1.0").unwrap();
        assert_eq!(r.as_deref(), Some(NEW));
        assert_eq!(std::fs::read(&exe).unwrap(), b"new binary");
        assert_eq!(latest(&api, Duration::from_secs(5)).unwrap(), NEW);
    }

    #[test]
    fn writer_lock_is_free_during_the_download() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (dir, exe) = setup();
        let data = dir.path().to_path_buf();
        let free = std::sync::Arc::new(std::sync::Mutex::new(None));
        let seen = free.clone();
        let api = fake_release_with(&rt, good_sums, move || {
            *seen.lock().unwrap() = Some(WriterLock::acquire(&data).is_ok());
        });
        update(&[dir.path().into()], &api, &exe, "0.1.0").unwrap();
        assert_eq!(
            *free.lock().unwrap(),
            Some(true),
            "lock held during download"
        );
        assert_eq!(std::fs::read(&exe).unwrap(), b"new binary");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().collect();
        assert!(
            left.iter().all(|e| !e
                .file_name()
                .to_string_lossy()
                .starts_with(".refdesk-update")),
            "staged file left behind"
        );
    }

    #[test]
    fn same_version_is_up_to_date() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let api = fake_release(&rt, good_sums);
        let (dir, exe) = setup();
        assert_eq!(update(&[dir.path().into()], &api, &exe, NEW).unwrap(), None);
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
    }

    #[test]
    fn bad_or_missing_checksum_is_refused() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let wrong = fake_release(&rt, |a, _| format!("{}  {a}\n", "0".repeat(64)));
        let missing = fake_release(&rt, |_, tgz| format!("{}  other.tar.gz\n", hex(tgz)));
        for api in [wrong, missing] {
            let (dir, exe) = setup();
            let e = update(&[dir.path().into()], &api, &exe, "0.1.0").unwrap_err();
            assert!(matches!(e, RefDeskError::UpdateChecksum(_)), "{e}");
            assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
        }
    }

    #[test]
    fn held_writer_lock_refuses() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let api = fake_release(&rt, good_sums);
        let (dir, exe) = setup();
        // The lock of any known data dir blocks the swap, not just the active one.
        let other = tempfile::tempdir().unwrap();
        let _held = WriterLock::acquire(other.path()).unwrap();
        let dirs = [dir.path().into(), other.path().into()];
        let e = update(&dirs, &api, &exe, "0.1.0").unwrap_err();
        assert!(matches!(e, RefDeskError::WriterLockUnavailable));
        assert_eq!(std::fs::read(&exe).unwrap(), b"old binary");
    }

    #[test]
    fn notice_uses_a_daily_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("update-check.json");
        let t0 = OffsetDateTime::parse("2026-12-17T10:00:00Z", &Rfc3339).unwrap();
        let calls = Cell::new(0);
        let fetch = |v: Option<&str>| {
            calls.set(calls.get() + 1);
            v.map(String::from)
        };
        let shows = |n: Option<String>, v: &str| n.is_some_and(|s| s.contains(v));

        // Failed check with no cache: silent, but the attempt is recorded.
        let earlier = t0 - time::Duration::hours(30);
        assert_eq!(notice(true, &cache, earlier, "0.2.0", || fetch(None)), None);
        assert_eq!(notice(true, &cache, earlier, "0.2.0", || fetch(None)), None);
        assert_eq!(
            calls.get(),
            1,
            "a failed check must not be retried within 24 h"
        );
        // Successful check: notice shown, cache written.
        assert!(shows(
            notice(true, &cache, t0, "0.2.0", || fetch(Some("0.3.0"))),
            "0.3.0"
        ));
        let files = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(files, 1, "only the cache, no temp file left behind");
        // Within 24 h: cached value, no network call.
        let later = t0 + time::Duration::hours(23);
        assert!(shows(
            notice(true, &cache, later, "0.2.0", || fetch(Some("9.0.0"))),
            "0.3.0"
        ));
        assert_eq!(calls.get(), 2);
        // Up to date: silent.
        assert_eq!(notice(true, &cache, later, "0.3.0", || fetch(None)), None);
        // After 24 h, a failed check keeps the old cache.
        let next_day = t0 + time::Duration::hours(25);
        assert!(shows(
            notice(true, &cache, next_day, "0.2.0", || fetch(None)),
            "0.3.0"
        ));
        assert_eq!(calls.get(), 3);
        // ...and that failed attempt is recorded too.
        notice(true, &cache, next_day, "0.2.0", || fetch(None));
        assert_eq!(calls.get(), 3);
        // Opted out: no notice and no network call.
        assert_eq!(
            notice(false, &cache, next_day, "0.2.0", || fetch(None)),
            None
        );
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn failed_cache_write_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("update-check.json");
        std::fs::create_dir(&cache).unwrap(); // a directory: the rename onto it fails
        let now = OffsetDateTime::now_utc();
        notice(true, &cache, now, "0.2.0", || Some("0.3.0".into()));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["update-check.json"], "temp file left behind");
    }

    #[test]
    fn cargo_bin_is_detected() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let exe = bin.join("refdesk");
        std::fs::write(&exe, b"x").unwrap();
        assert!(installed_by_cargo(&exe, Some(home.path().into())));
        assert!(!installed_by_cargo(&exe, Some(home.path().join("other"))));
    }
}
