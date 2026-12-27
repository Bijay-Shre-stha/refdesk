//! The npm and Python packages in a project's `package-lock.json` and `uv.lock`.
// ponytail: npm and uv only; add pnpm, yarn or Poetry when someone asks.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use refdesk_core::{RefDeskError, Result};
use serde::Deserialize;

/// Package names and their installed versions, sorted.
pub type Packages = BTreeSet<(String, String)>;

#[derive(Deserialize)]
struct NpmLock {
    /// Install path (`""`, `node_modules/a`, `packages/app`) to package. Absent before npm 7.
    packages: Option<BTreeMap<String, NpmPackage>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NpmPackage {
    /// Set when it differs from the path, as for an `npm:` alias.
    name: Option<String>,
    version: Option<String>,
    /// A workspace member: a link to its own directory.
    link: bool,
    dependencies: BTreeMap<String, String>,
    dev_dependencies: BTreeMap<String, String>,
    optional_dependencies: BTreeMap<String, String>,
}

const MODULES: &str = "node_modules/";

/// The packages in a `package-lock.json`; `direct_only` keeps what the project and its
/// workspace members ask for themselves.
pub fn npm(lock: &str, direct_only: bool) -> Result<Packages> {
    let bad = |m: String| RefDeskError::InvalidInput(format!("package-lock.json: {m}"));
    let lock: NpmLock = serde_json::from_str(lock).map_err(|e| bad(e.to_string()))?;
    let all = lock.packages.ok_or_else(|| {
        bad("no `packages` section; run `npm install` with npm 7 or later to upgrade it".into())
    })?;
    let all = &all;
    let paths: BTreeSet<String> = if direct_only {
        all.iter()
            .filter(|(path, _)| !path.contains(MODULES))
            .flat_map(|(dir, p)| {
                [
                    &p.dependencies,
                    &p.dev_dependencies,
                    &p.optional_dependencies,
                ]
                .into_iter()
                .flat_map(|deps| deps.keys())
                .map(move |name| {
                    // A member's own copy wins over the hoisted one.
                    let own = format!("{dir}/{MODULES}{name}");
                    if all.contains_key(&own) {
                        own
                    } else {
                        format!("{MODULES}{name}")
                    }
                })
            })
            .collect()
    } else {
        all.keys().cloned().collect()
    };
    Ok(paths
        .iter()
        .filter_map(|path| {
            let p = all.get(path).filter(|p| !p.link)?;
            let (_, dir) = path.rsplit_once(MODULES)?;
            let name = p.name.clone().unwrap_or_else(|| dir.to_string());
            Some((name, p.version.clone()?))
        })
        .collect())
}

/// What a workspace root without a `[project]` table asks for: it has no `[[package]]` entry.
#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
struct UvManifest {
    requirements: Vec<UvDependency>,
    dependency_groups: BTreeMap<String, Vec<UvDependency>>,
}

#[derive(Deserialize)]
struct UvLock {
    #[serde(default)]
    manifest: UvManifest,
    #[serde(default)]
    package: Vec<UvPackage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct UvPackage {
    name: String,
    /// Absent for a project with a dynamic version.
    version: Option<String>,
    #[serde(default)]
    source: BTreeMap<String, toml::Value>,
    #[serde(default)]
    dependencies: Vec<UvDependency>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, Vec<UvDependency>>,
    #[serde(default)]
    dev_dependencies: BTreeMap<String, Vec<UvDependency>>,
}

#[derive(Deserialize)]
struct UvDependency {
    name: String,
    /// Only written when the lockfile holds several versions of the package.
    version: Option<String>,
}

impl UvPackage {
    /// The project itself, or a member of its workspace.
    fn is_local(&self) -> bool {
        ["virtual", "editable", "directory"]
            .iter()
            .any(|k| self.source.contains_key(*k))
    }
}

/// The packages in a `uv.lock`, like [`npm`].
pub fn uv(lock: &str, direct_only: bool) -> Result<Packages> {
    let lock: UvLock =
        toml::from_str(lock).map_err(|e| RefDeskError::InvalidInput(format!("uv.lock: {e}")))?;
    let direct: HashSet<(&str, Option<&str>)> = lock
        .package
        .iter()
        .filter(|p| p.is_local())
        .flat_map(|p| {
            let groups = p.optional_dependencies.values();
            let groups = groups.chain(p.dev_dependencies.values()).flatten();
            p.dependencies.iter().chain(groups)
        })
        .chain(&lock.manifest.requirements)
        .chain(lock.manifest.dependency_groups.values().flatten())
        .map(|d| (d.name.as_str(), d.version.as_deref()))
        .collect();
    Ok(lock
        .package
        .iter()
        .filter(|p| !p.is_local())
        .filter(|p| {
            !direct_only
                || direct.contains(&(p.name.as_str(), None))
                || direct.contains(&(p.name.as_str(), p.version.as_deref()))
        })
        .filter_map(|p| Some((p.name.clone(), p.version.clone()?)))
        .collect())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const NPM: &str = r#"{
  "name": "app", "lockfileVersion": 3,
  "packages": {
    "": {
      "workspaces": ["packages/*"],
      "dependencies": { "react": "^19.0.0", "@scope/ui": "^2.0.0", "web": "*" },
      "devDependencies": { "vite": "^7.0.0", "old-react": "npm:react@18" }
    },
    "packages/web": { "name": "web", "version": "1.0.0", "dependencies": { "zod": "^3.0.0" } },
    "node_modules/web": { "resolved": "packages/web", "link": true },
    "node_modules/react": { "version": "19.2.1" },
    "node_modules/old-react": { "name": "react", "version": "18.3.1" },
    "node_modules/@scope/ui": { "version": "2.0.0", "dependencies": { "deep": "1" } },
    "node_modules/deep": { "version": "1.0.0" },
    "node_modules/vite": { "version": "7.1.0", "dev": true },
    "node_modules/zod": { "version": "4.0.0" },
    "packages/web/node_modules/zod": { "version": "3.25.0" }
  }
}"#;

    pub const UV: &str = r#"
version = 1

[[package]]
name = "app"
source = { virtual = "." }
dependencies = [{ name = "django" }, { name = "numpy", version = "2.3.0", marker = "x" }, { name = "lib" }]
[package.optional-dependencies]
http = [{ name = "requests", extra = ["socks"] }]
[package.dev-dependencies]
dev = [{ name = "pytest" }]

[[package]]
name = "lib"
version = "0.1.0"
source = { editable = "lib" }
dependencies = [{ name = "flask" }]

[[package]]
name = "django"
version = "6.0.1"
source = { registry = "https://pypi.org/simple" }
dependencies = [{ name = "sqlparse" }]

[[package]]
name = "sqlparse"
version = "0.5.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "numpy"
version = "2.2.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "numpy"
version = "2.3.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "requests"
version = "2.32.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "pytest"
version = "9.0.0"
source = { registry = "https://pypi.org/simple" }

[[package]]
name = "flask"
version = "3.1.0"
source = { registry = "https://pypi.org/simple" }
"#;

    fn show(p: Packages) -> Vec<String> {
        p.iter().map(|(n, v)| format!("{n}@{v}")).collect()
    }

    #[test]
    fn npm_direct_and_all() {
        assert_eq!(
            show(npm(NPM, true).unwrap()),
            [
                "@scope/ui@2.0.0",
                "react@18.3.1",
                "react@19.2.1",
                "vite@7.1.0",
                "zod@3.25.0"
            ]
        );
        let all = show(npm(NPM, false).unwrap());
        assert_eq!(all.len(), 7, "{all:?}"); // adds deep and the hoisted zod, never `web`
        let old = npm(r#"{"lockfileVersion":1,"dependencies":{}}"#, true).unwrap_err();
        assert!(old.to_string().contains("npm 7"), "{old}");
    }

    #[test]
    fn uv_direct_and_all() {
        assert_eq!(
            show(uv(UV, true).unwrap()),
            [
                "django@6.0.1",
                "flask@3.1.0",
                "numpy@2.3.0",
                "pytest@9.0.0",
                "requests@2.32.0"
            ]
        );
        assert_eq!(uv(UV, false).unwrap().len(), 7);
        // As uv writes it for a root with `[dependency-groups]` but no `[project]`.
        let rootless = r#"
[manifest.dependency-groups]
dev = [{ name = "click" }]

[[package]]
name = "click"
version = "8.5.1"
source = { registry = "https://pypi.org/simple" }
"#;
        assert_eq!(show(uv(rootless, true).unwrap()), ["click@8.5.1"]);
    }
}
