//! `--json` output, checked on the real binary. No network: `add` only registers.

use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn refdesk(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_refdesk"))
        .arg("--data-dir")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn json(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&refdesk(dir, args)).unwrap()
}

#[test]
fn sources_prints_json() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(json(dir.path(), &["sources", "--json"]), json!([]));

    refdesk(dir.path(), &["add", "https://a.test/docs", "--name", "A"]);
    let all = json(dir.path(), &["sources", "--json"]);
    assert_eq!(all.as_array().unwrap().len(), 1);
    assert_eq!(all[0]["name"], "A");
    assert_eq!(all[0]["status"], "pending");
    assert_eq!(all[0]["last_indexed_at"], Value::Null);
}

#[test]
fn status_prints_json() {
    let dir = tempfile::tempdir().unwrap();
    refdesk(dir.path(), &["add", "https://a.test/docs", "--name", "A"]);
    let id = json(dir.path(), &["sources", "--json"])[0]["id"].clone();

    let s = json(dir.path(), &["status", id.as_str().unwrap(), "--json"]);
    assert_eq!(s["source_id"], id);
    assert_eq!(s["document_count"], 0);
    assert_eq!(s["last_crawl"], Value::Null);
}
