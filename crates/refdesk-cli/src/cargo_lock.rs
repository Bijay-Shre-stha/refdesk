//! `refdesk add --cargo-lock`: one docs.rs source per crates.io package version in a Cargo.lock.

use std::collections::BTreeSet;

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
    // ponytail: assumes lib name = crate name with `-` → `_`. `sync` corrects a custom
    // `[lib] name` from the redirect at `docs_root`; `add --cargo-lock` stays offline.
    pub fn docs_url(&self) -> String {
        format!(
            "{}{}/index.html",
            self.docs_root(),
            self.name.replace('-', "_")
        )
    }

    /// The directory of this version on docs.rs. It redirects to the library's own directory.
    pub fn docs_root(&self) -> String {
        format!("https://docs.rs/{}/{}/", self.name, self.version)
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
    // Dependency entries are "name", "name version" or "name version (source)"; cargo adds the
    // version and source only when they're needed to tell packages apart.
    let direct: Vec<(&str, Option<&str>, Option<&str>)> = lock
        .package
        .iter()
        .filter(|p| p.source.is_none())
        .flat_map(|p| &p.dependencies)
        .map(|d| {
            let mut it = d.splitn(3, ' ');
            let (name, version) = (it.next().unwrap_or_default(), it.next());
            let source = it.next().map(|s| s.trim_matches(['(', ')']));
            (name, version, source)
        })
        .collect();
    let is_direct = |p: &Package| {
        direct.iter().any(|&(n, v, src)| {
            n == p.name
                && v.is_none_or(|v| v == p.version)
                && src.is_none_or(|s| p.source.as_deref() == Some(s))
        })
    };
    let registry: Vec<&Package> = lock
        .package
        .iter()
        .filter(|p| p.source.as_deref().is_some_and(from_crates_io))
        .collect();
    // #2: report an --only name against the whole lockfile, before --direct-only narrows it.
    if let Some(missing) = only
        .iter()
        .find(|n| !registry.iter().any(|p| &p.name == *n))
    {
        return Err(RefDeskError::InvalidInput(format!(
            "{missing} is not a crates.io package in this Cargo.lock"
        )));
    }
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
    let found: BTreeSet<Crate> = registry
        .into_iter()
        .filter(|p| only.is_empty() || only.contains(&p.name))
        .filter(|p| !direct_only || is_direct(p))
        .map(|p| Crate {
            name: p.name.clone(),
            version: p.version.clone(),
        })
        .collect();
    if let Some(indirect) = only.iter().find(|n| !found.iter().any(|c| &c.name == *n)) {
        return Err(RefDeskError::InvalidInput(format!(
            "{indirect} is in this Cargo.lock, but not as a direct dependency (drop --direct-only)"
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
        // bytes is in the lock, but only tokio depends on it.
        let e = crates(LOCK, &["bytes".into()], true)
            .unwrap_err()
            .to_string();
        assert!(e.contains("not as a direct dependency"), "{e}");
    }

    #[test]
    fn direct_dependency_source_is_respected() {
        // The workspace depends on the git copy of `dup`; the crates.io copy with the same
        // name and version is only an indirect dependency.
        let lock = r#"
[[package]]
name = "app"
version = "0.1.0"
dependencies = ["dup 1.0.0 (git+https://github.com/example/dup#abc)"]

[[package]]
name = "dup"
version = "1.0.0"
source = "git+https://github.com/example/dup#abc"

[[package]]
name = "dup"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        assert!(crates(lock, &[], true).unwrap().is_empty());
        assert_eq!(crates(lock, &[], false).unwrap().len(), 1);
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
