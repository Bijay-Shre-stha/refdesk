//! Tantivy index ownership (spec §6.1–6.2, §10.1).
//! Only a holder of [`WriterLock`] can get an [`IndexWriter`]; readers never need the lock.
//! [`Store`] runs the index mutations (index, refresh, remove, recovery, repair).

mod mutation;
pub mod pack;
pub use mutation::{Mode, Report, Store, entry};

use std::fs::{File, TryLockError};
use std::path::Path;

use refdesk_core::{RefDeskError, Result};
use tantivy::directory::MmapDirectory;
use tantivy::schema::{STORED, STRING, Schema, TEXT};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument};

/// Writer memory budget. ponytail: fixed 50 MB; make it configurable if large crawls need more.
const WRITER_BUDGET_BYTES: usize = 50_000_000;

/// Index schema v1 (matches `index_metadata.schema_version = 1`).
/// IDs and URL are exact-match strings; title/heading/content are tokenized text.
/// Everything is stored so search results and snippets need no extra lookup.
pub fn schema() -> Schema {
    let mut b = Schema::builder();
    for f in ["chunk_id", "document_id", "source_id", "url"] {
        b.add_text_field(f, STRING | STORED);
    }
    for f in ["title", "heading", "content"] {
        b.add_text_field(f, TEXT | STORED);
    }
    b.build()
}

fn unavailable(e: impl std::fmt::Display) -> RefDeskError {
    RefDeskError::IndexUnavailable(e.to_string())
}

/// Open the index in `dir`, creating it on first use.
pub fn open_or_create(dir: &Path) -> Result<Index> {
    std::fs::create_dir_all(dir)?;
    let mmap = MmapDirectory::open(dir).map_err(unavailable)?;
    Index::open_or_create(mmap, schema()).map_err(unavailable)
}

/// A reader that only sees new commits when `reload()` is called after a generation bump (§6.4).
pub fn open_reader(index: &Index) -> Result<IndexReader> {
    index
        .reader_builder()
        .reload_policy(ReloadPolicy::Manual)
        .try_into()
        .map_err(unavailable)
}

/// Exclusive OS-level lock on `<data_dir>/locks/writer.lock`, released on drop or process exit.
/// The file's existence means nothing; only the lock does.
#[derive(Debug)]
pub struct WriterLock {
    file: File,
}

impl WriterLock {
    pub fn acquire(data_dir: &Path) -> Result<Self> {
        let locks = data_dir.join("locks");
        std::fs::create_dir_all(&locks)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(locks.join("writer.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(TryLockError::WouldBlock) => Err(RefDeskError::WriterLockUnavailable),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

impl Drop for WriterLock {
    /// Closing the file is not enough on Unix: a child process being spawned by another thread
    /// briefly holds a copy of the descriptor, and the lock lives until every copy is closed.
    fn drop(&mut self) {
        // If this fails, closing the file still releases the lock.
        let _ = self.file.unlock();
    }
}

/// The only way to get a writer: proof of holding the lock is required at compile time.
pub fn open_writer(index: &Index, _lock: &WriterLock) -> Result<IndexWriter<TantivyDocument>> {
    index.writer(WRITER_BUDGET_BYTES).map_err(unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use tantivy::doc;

    #[test]
    fn second_lock_fails_and_drop_releases() {
        let dir = tempfile::tempdir().unwrap();
        let first = WriterLock::acquire(dir.path()).unwrap();
        let err = WriterLock::acquire(dir.path()).unwrap_err();
        assert!(matches!(err, RefDeskError::WriterLockUnavailable));
        assert!(
            err.to_string()
                .contains("Another process is currently modifying")
        );
        drop(first);
        WriterLock::acquire(dir.path()).unwrap();
    }

    /// What a child process inherits between fork and exec.
    #[test]
    fn drop_releases_even_if_the_handle_was_duplicated() {
        let dir = tempfile::tempdir().unwrap();
        let lock = WriterLock::acquire(dir.path()).unwrap();
        let _copy = lock.file.try_clone().unwrap();
        drop(lock);
        WriterLock::acquire(dir.path()).unwrap();
    }

    /// Re-runs this test binary as a child that holds the lock, kills it, and checks the lock is freed.
    #[test]
    fn lock_released_when_holder_process_dies() {
        if let Ok(dir) = std::env::var("REFDESK_TEST_LOCK_HOLDER") {
            let _lock = WriterLock::acquire(Path::new(&dir)).unwrap();
            println!("REFDESK_LOCKED");
            std::thread::sleep(std::time::Duration::from_secs(60));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "lock_released_when_holder_process_dies",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("REFDESK_TEST_LOCK_HOLDER", dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        assert!(
            out.lines()
                .map_while(|l| l.ok())
                .any(|l| l.contains("REFDESK_LOCKED")),
            "child never took the lock"
        );
        assert!(matches!(
            WriterLock::acquire(dir.path()),
            Err(RefDeskError::WriterLockUnavailable)
        ));
        child.kill().unwrap();
        child.wait().unwrap();
        WriterLock::acquire(dir.path()).expect("lock must be released when the holder dies");
    }

    #[test]
    fn readers_work_while_a_writer_holds_the_lock() {
        let data = tempfile::tempdir().unwrap();
        let index_dir = data.path().join("index");
        let index = open_or_create(&index_dir).unwrap();
        let lock = WriterLock::acquire(data.path()).unwrap();
        let mut writer = open_writer(&index, &lock).unwrap();

        let s = index.schema();
        let f = |n| s.get_field(n).unwrap();
        writer
            .add_document(doc!(
                f("chunk_id") => "chk_1", f("document_id") => "doc_1", f("source_id") => "src_1",
                f("url") => "https://a.test/", f("title") => "Intro",
                f("heading") => "Install", f("content") => "cargo add tokio",
            ))
            .unwrap();
        writer.commit().unwrap();

        // A separate open of the same index, with the writer still alive.
        let other = open_or_create(&index_dir).unwrap();
        let reader = open_reader(&other).unwrap();
        assert_eq!(reader.searcher().num_docs(), 1);

        // Manual policy: a new commit is invisible until reload().
        writer
            .add_document(doc!(f("chunk_id") => "chk_2", f("content") => "more"))
            .unwrap();
        writer.commit().unwrap();
        assert_eq!(reader.searcher().num_docs(), 1);
        reader.reload().unwrap();
        assert_eq!(reader.searcher().num_docs(), 2);
    }

    #[test]
    fn reopening_keeps_the_schema() {
        let dir = tempfile::tempdir().unwrap();
        drop(open_or_create(dir.path()).unwrap());
        assert_eq!(open_or_create(dir.path()).unwrap().schema(), schema());
    }
}
