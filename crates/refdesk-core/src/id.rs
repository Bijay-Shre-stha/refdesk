//! Deterministic IDs. Recovery (spec §6.5) reconciles SQLite and Tantivy by these,
//! so the same inputs must always yield the same ID, across runs and platforms.

use sha2::{Digest, Sha256};

/// `<prefix>_<16 hex chars>` from SHA-256 of the parts (NUL-separated, so ("ab","c") != ("a","bc")).
pub fn stable_id(prefix: &str, parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0]);
    }
    let hex: String = h.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{prefix}_{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_and_separator_safe() {
        // Pinned value: changing the algorithm would orphan every stored ID.
        // Expected value cross-checked with: printf 'https://example.com/\0' | sha256sum
        assert_eq!(
            stable_id("src", &["https://example.com/"]),
            "src_7a78884b1d0de6e3"
        );
        assert_eq!(stable_id("x", &["a"]).len(), "x_".len() + 16);
        assert_ne!(stable_id("x", &["ab", "c"]), stable_id("x", &["a", "bc"]));
        assert_ne!(stable_id("x", &["a"]), stable_id("x", &["b"]));
    }
}
