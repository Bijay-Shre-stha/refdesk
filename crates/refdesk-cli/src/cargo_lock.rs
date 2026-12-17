//! `refdesk add --cargo-lock`: one docs.rs source per crates.io package version in a Cargo.lock.

use std::collections::{BTreeSet, HashSet};

use refdesk_core::{RefDeskError, Result};
use serde::Deserialize;

#[derive(Deserialize)]
struct Lock {
    #[serde(default)]
    package: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    source: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
}

/// A crates.io package at an exact version.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Crate {
    pub name: String,
    pub version: String,
}

impl Crate {
    pub fn source_name(&self) -> String {
        format!("{}@{}", self.name, self.version)
    }

    /// The crate's rustdoc root. `index.html`, not `/`: rustdoc links back to `index.html`,
    /// so the root is fetched once, and the scope is still the `<lib>/` directory.
    // ponytail: assumes lib name = crate name with `-` → `_`; a crate with a custom `[lib] name`
    // gets a 404 root. Read the name from docs.rs's redirect if that shows up in practice.
    pub fn docs_url(&self) -> String {
        format!(
            "https://docs.rs/{}/{}/{}/index.html",
            self.name,
            self.version,
            self.name.replace('-', "_")
        )
    }
}

/// docs.rs only builds crates.io packages: path, git and other-registry packages are skipped.
fn from_crates_io(source: &str) -> bool {
    matches!(
        source,
        "registry+https://github.com/rust-lang/crates.io-index" | "sparse+https://index.crates.io/"
    )
}

/// The crates.io packages in `lock`, one per name and version, sorted. `only` keeps the named
/// crates; `direct_only` keeps what the workspace's own (non-registry) packages depend on.
pub fn crates(lock: &str, only: &[String], direct_only: bool) -> Result<Vec<Crate>> {
    let lock: Lock =
        toml::from_str(lock).map_err(|e| RefDeskError::InvalidInput(format!("Cargo.lock: {e}")))?;
    // Dependency entries are "name", "name version" or "name version (source)".
    let direct: HashSet<(&str, Option<&str>)> = lock
        .package
        .iter()
        .filter(|p| p.source.is_none())
        .flat_map(|p| &p.dependencies)
        .map(|d| {
            let mut it = d.split_whitespace();
            (it.next().unwrap_or_default(), it.next())
        })
        .collect();
    // Names and versions go into a docs.rs URL path: allow only what crates.io itself allows.
    let safe = |s: &str, extra: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    if let Some(p) = lock
        .package
        .iter()
        .find(|p| !safe(&p.name, "-_") || !safe(&p.version, ".-+"))
    {
        return Err(RefDeskError::InvalidInput(format!(
            "Cargo.lock: invalid package {:?} {:?}",
            p.name, p.version
        )));
    }
    let found: BTreeSet<Crate> = lock
        .package
        .iter()
        .filter(|p| p.source.as_deref().is_some_and(from_crates_io))
        .filter(|p| only.is_empty() || only.contains(&p.name))
        .filter(|p| {
            !direct_only
                || direct.contains(&(p.name.as_str(), None))
                || direct.contains(&(p.name.as_str(), Some(p.version.as_str())))
        })
        .map(|p| Crate {
            name: p.name.clone(),
            version: p.version.clone(),
        })
        .collect();
    if let Some(missing) = only.iter().find(|n| !found.iter().any(|c| &c.name == *n)) {
        return Err(RefDeskError::InvalidInput(format!(
            "{missing} is not a crates.io package in this Cargo.lock"
        )));
    }
    Ok(found.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"
version = 4

[[package]]
name = "app"
version = "0.1.0"
dependencies = ["serde", "tokio 1.40.0", "local-util"]

[[package]]
name = "local-util"
version = "0.1.0"
dependencies = ["itoa"]

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "tokio"
version = "1.40.0"
source = "sparse+https://index.crates.io/"
dependencies = ["bytes"]

[[package]]
name = "tokio"
version = "0.2.25"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "bytes"
version = "1.6.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "itoa"
version = "1.0.15"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "from-git"
version = "0.3.0"
source = "git+https://github.com/example/from-git?rev=abc#abc"

[[package]]
name = "private"
version = "2.0.0"
source = "registry+https://my-registry.example/index"
"#;

    fn names(v: Vec<Crate>) -> Vec<String> {
        v.iter().map(Crate::source_name).collect()
    }

    #[test]
    fn registry_packages_only_sorted_and_versioned() {
        let all = names(crates(LOCK, &[], false).unwrap());
        assert_eq!(
            all,
            [
                "bytes@1.6.0",
                "itoa@1.0.15",
                "serde@1.0.200",
                "tokio@0.2.25",
                "tokio@1.40.0"
            ]
        );
    }

    #[test]
    fn direct_only_and_only_filters() {
        // Direct = deps of the workspace/path packages; "tokio 1.40.0" pins the version.
        let direct = names(crates(LOCK, &[], true).unwrap());
        assert_eq!(direct, ["itoa@1.0.15", "serde@1.0.200", "tokio@1.40.0"]);
        let only = names(crates(LOCK, &["tokio".into()], false).unwrap());
        assert_eq!(only, ["tokio@0.2.25", "tokio@1.40.0"]);
        assert!(crates(LOCK, &["from-git".into()], false).is_err());
    }

    #[test]
    fn odd_names_and_versions_are_refused() {
        for (name, version) in [("a/../b", "1.0.0"), ("x?y", "1.0.0"), ("ok", "1.0.0#frag")] {
            let lock = format!(
                "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"sparse+https://index.crates.io/\"\n"
            );
            assert!(crates(&lock, &[], false).is_err(), "{name} {version}");
        }
    }

    #[test]
    fn docs_url_uses_the_lib_name() {
        let c = Crate {
            name: "serde-json".into(),
            version: "1.0.0".into(),
        };
        assert_eq!(
            c.docs_url(),
            "https://docs.rs/serde-json/1.0.0/serde_json/index.html"
        );
    }
}
