//! `config.toml` loading and validation (spec §13).

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{RefDeskError, Result};

/// Hard ceilings from the spec; config may lower them but never raise them (§10.3).
pub const MAX_SEARCH_LIMIT: usize = 20;
pub const MAX_SNIPPET_CHARS: usize = 1200;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub crawler: Crawler,
    pub chunking: Chunking,
    pub search: Search,
    pub mcp: Mcp,
    pub storage: Storage,
    /// Resolved data directory (flag > `general.data_dir` > `~/.refdesk`). Set by [`Config::load`].
    #[serde(skip)]
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub data_dir: Option<String>,
    pub log_level: String,
    /// Print a notice, at most once a day, when a newer release exists (never in `serve`).
    pub update_check: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Crawler {
    pub max_pages: u32,
    pub max_depth: u32,
    pub concurrency: u32,
    pub request_timeout_secs: u64,
    pub max_retries: u32,
    pub delay_between_requests_ms: u64,
    pub max_response_bytes: u64,
    pub respect_robots_txt: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Chunking {
    pub target_words: u32,
    pub min_words: u32,
    pub max_words: u32,
    pub overlap_words: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Search {
    pub default_limit: usize,
    pub max_limit: usize,
    pub max_results_per_document: usize,
    pub snippet_max_chars: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Mcp {
    pub document_max_chars: usize,
    pub reader_reload_interval_secs: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Storage {
    pub sqlite_busy_timeout_ms: u64,
    /// Largest pack file `pack import` reads.
    pub pack_max_bytes: u64,
    /// Largest single line (one document or chunk) in a pack.
    pub pack_max_line_bytes: u64,
}

impl Default for General {
    fn default() -> Self {
        Self {
            data_dir: None,
            log_level: "info".into(),
            update_check: true,
        }
    }
}

impl Default for Crawler {
    fn default() -> Self {
        Self {
            max_pages: 5000,
            max_depth: 10,
            concurrency: 5,
            request_timeout_secs: 20,
            max_retries: 3,
            delay_between_requests_ms: 250,
            max_response_bytes: 5_242_880,
            respect_robots_txt: true,
        }
    }
}

impl Default for Chunking {
    fn default() -> Self {
        Self {
            target_words: 300,
            min_words: 50,
            max_words: 500,
            overlap_words: 50,
        }
    }
}

impl Default for Search {
    fn default() -> Self {
        Self {
            default_limit: 5,
            max_limit: MAX_SEARCH_LIMIT,
            max_results_per_document: 2,
            snippet_max_chars: MAX_SNIPPET_CHARS,
        }
    }
}

impl Default for Mcp {
    fn default() -> Self {
        Self {
            document_max_chars: 8000,
            reader_reload_interval_secs: 2,
        }
    }
}

impl Default for Storage {
    fn default() -> Self {
        Self {
            sqlite_busy_timeout_ms: 5000,
            pack_max_bytes: 256 << 20, // 256 MiB; import holds about 3x this in memory
            pack_max_line_bytes: 16 << 20, // 16 MiB
        }
    }
}

impl Config {
    /// Load `<dir>/config.toml` (if present) where `<dir>` is `data_dir_flag` or `~/.refdesk`,
    /// validate it, and resolve the effective data directory.
    pub fn load(data_dir_flag: Option<&Path>) -> Result<Self> {
        let base = match data_dir_flag {
            Some(p) => p.to_path_buf(),
            None => home()?.join(".refdesk"),
        };
        let path = base.join("config.toml");
        let mut cfg = match std::fs::read_to_string(&path) {
            Ok(text) => {
                Self::from_toml(&text).map_err(|e| prefix(e, &path.display().to_string()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.into()),
        };
        cfg.data_dir = match (data_dir_flag, &cfg.general.data_dir) {
            (Some(p), _) => p.to_path_buf(),
            (None, Some(d)) => expand_tilde(d)?,
            (None, None) => base,
        };
        Ok(cfg)
    }

    /// Parse and validate config text. `data_dir` is left unresolved.
    pub fn from_toml(text: &str) -> Result<Self> {
        let cfg: Self =
            toml::from_str(text).map_err(|e| RefDeskError::InvalidConfiguration(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Check every setting; report all problems at once so users can fix them in one pass.
    fn validate(&self) -> Result<()> {
        let mut errs = Vec::new();
        let mut check = |ok: bool, msg: &str| {
            if !ok {
                errs.push(format!("  - {msg}"));
            }
        };
        let (cr, ch, s, m) = (&self.crawler, &self.chunking, &self.search, &self.mcp);

        check(
            ["error", "warn", "info", "debug", "trace"].contains(&self.general.log_level.as_str()),
            "general.log_level must be one of: error, warn, info, debug, trace",
        );
        check(cr.max_pages > 0, "crawler.max_pages must be greater than 0");
        check(cr.max_depth > 0, "crawler.max_depth must be greater than 0");
        check(
            cr.concurrency > 0,
            "crawler.concurrency must be greater than 0",
        );
        check(
            cr.request_timeout_secs > 0,
            "crawler.request_timeout_secs must be greater than 0",
        );
        check(
            cr.max_response_bytes > 0,
            "crawler.max_response_bytes must be greater than 0",
        );
        check(
            ch.min_words > 0 && ch.min_words <= ch.target_words && ch.target_words <= ch.max_words,
            "chunking must satisfy 0 < min_words <= target_words <= max_words",
        );
        check(
            // Overlap must leave room for new words, or chunking never advances.
            ch.overlap_words < ch.target_words,
            "chunking.overlap_words must be less than chunking.target_words",
        );
        check(
            (1..=MAX_SEARCH_LIMIT).contains(&s.max_limit),
            "search.max_limit must be between 1 and 20",
        );
        check(
            s.default_limit >= 1 && s.default_limit <= s.max_limit,
            "search.default_limit must be between 1 and search.max_limit",
        );
        check(
            s.max_results_per_document > 0,
            "search.max_results_per_document must be greater than 0",
        );
        check(
            (1..=MAX_SNIPPET_CHARS).contains(&s.snippet_max_chars),
            "search.snippet_max_chars must be between 1 and 1200",
        );
        check(
            m.document_max_chars > 0,
            "mcp.document_max_chars must be greater than 0",
        );
        check(
            m.reader_reload_interval_secs > 0,
            "mcp.reader_reload_interval_secs must be greater than 0",
        );
        check(
            self.storage.sqlite_busy_timeout_ms > 0,
            "storage.sqlite_busy_timeout_ms must be greater than 0",
        );
        check(
            self.storage.pack_max_line_bytes > 0
                && self.storage.pack_max_line_bytes <= self.storage.pack_max_bytes,
            "storage must satisfy 0 < pack_max_line_bytes <= pack_max_bytes",
        );

        if errs.is_empty() {
            Ok(())
        } else {
            Err(RefDeskError::InvalidConfiguration(errs.join("\n")))
        }
    }

    /// Create the data directory layout (spec §6.2). Safe to call repeatedly.
    pub fn ensure_layout(&self) -> Result<()> {
        for sub in ["index", "locks", "logs"] {
            std::fs::create_dir_all(self.data_dir.join(sub))?;
        }
        Ok(())
    }
}

fn home() -> Result<PathBuf> {
    std::env::home_dir().ok_or_else(|| {
        RefDeskError::InvalidConfiguration(
            "cannot determine the home directory; pass --data-dir".into(),
        )
    })
}

fn expand_tilde(p: &str) -> Result<PathBuf> {
    // Only "~" or "~/..." means our home; "~user" is left alone.
    match p.strip_prefix("~") {
        Some("") => home(),
        Some(rest) if rest.starts_with(['/', '\\']) => Ok(home()?.join(&rest[1..])),
        _ => Ok(PathBuf::from(p)),
    }
}

fn prefix(e: RefDeskError, path: &str) -> RefDeskError {
    match e {
        RefDeskError::InvalidConfiguration(msg) => {
            RefDeskError::InvalidConfiguration(format!("{path}\n{msg}"))
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err_text(toml: &str) -> String {
        Config::from_toml(toml).unwrap_err().to_string()
    }

    #[test]
    fn defaults_are_valid_and_match_spec() {
        let c = Config::from_toml("").unwrap();
        assert_eq!(c.crawler.max_pages, 5000);
        assert_eq!(c.chunking.target_words, 300);
        assert_eq!(c.search.default_limit, 5);
        assert_eq!(c.search.max_limit, 20);
        assert_eq!(c.search.snippet_max_chars, 1200);
        assert_eq!(c.mcp.document_max_chars, 8000);
        assert_eq!(c.storage.sqlite_busy_timeout_ms, 5000);
    }

    #[test]
    /// The published example (spec §13 values) must always load, so it can't drift.
    fn example_config_parses() {
        let text = include_str!("../../../examples/config.toml");
        let c = Config::from_toml(text).unwrap();
        assert_eq!(c.search.max_limit, 20);
        assert_eq!(c.mcp.document_max_chars, 8000);
    }

    #[test]
    fn each_rule_rejects_bad_values() {
        let cases = [
            ("[general]\nlog_level = \"loud\"", "log_level"),
            ("[crawler]\nmax_pages = 0", "max_pages"),
            ("[crawler]\nmax_depth = 0", "max_depth"),
            ("[crawler]\nconcurrency = 0", "concurrency"),
            (
                "[crawler]\nrequest_timeout_secs = 0",
                "request_timeout_secs",
            ),
            ("[crawler]\nmax_response_bytes = 0", "max_response_bytes"),
            ("[chunking]\nmin_words = 400", "min_words <= target_words"),
            ("[chunking]\nmax_words = 100", "target_words <= max_words"),
            ("[chunking]\noverlap_words = 300", "overlap_words"),
            ("[search]\nmax_limit = 21", "max_limit"),
            ("[search]\ndefault_limit = 0", "default_limit"),
            (
                "[search]\nmax_results_per_document = 0",
                "max_results_per_document",
            ),
            ("[search]\nsnippet_max_chars = 1201", "snippet_max_chars"),
            ("[mcp]\ndocument_max_chars = 0", "document_max_chars"),
            (
                "[mcp]\nreader_reload_interval_secs = 0",
                "reader_reload_interval_secs",
            ),
            (
                "[storage]\nsqlite_busy_timeout_ms = 0",
                "sqlite_busy_timeout_ms",
            ),
        ];
        for (toml, needle) in cases {
            let msg = err_text(toml);
            assert!(msg.contains(needle), "{toml:?} -> {msg}");
        }
    }

    #[test]
    fn reports_all_problems_at_once() {
        let msg = err_text("[crawler]\nmax_pages = 0\nconcurrency = 0");
        assert!(
            msg.contains("max_pages") && msg.contains("concurrency"),
            "{msg}"
        );
    }

    #[test]
    fn unknown_keys_and_bad_types_are_rejected() {
        assert!(err_text("[crawler]\nmax_page = 10").contains("max_page"));
        assert!(err_text("[crawler]\nmax_pages = \"lots\"").contains("max_pages"));
    }

    #[test]
    fn load_resolves_data_dir_and_layout_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = Config::load(Some(tmp.path())).unwrap();
        assert_eq!(cfg.data_dir, tmp.path());
        cfg.ensure_layout().unwrap();
        cfg.ensure_layout().unwrap();
        for sub in ["index", "locks", "logs"] {
            assert!(tmp.path().join(sub).is_dir());
        }
    }

    #[test]
    fn load_reports_invalid_file_with_path() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("config.toml"), "[search]\nmax_limit = 99").unwrap();
        let msg = Config::load(Some(tmp.path())).unwrap_err().to_string();
        assert!(
            msg.contains("config.toml") && msg.contains("max_limit"),
            "{msg}"
        );
    }

    #[test]
    fn tilde_expands_to_home() {
        let p = expand_tilde("~/.refdesk").unwrap();
        assert!(p.ends_with(".refdesk") && !p.to_string_lossy().contains('~'));
        assert_eq!(expand_tilde("~").unwrap(), home().unwrap());
        assert_eq!(expand_tilde("~foo/x").unwrap(), PathBuf::from("~foo/x"));
    }
}
