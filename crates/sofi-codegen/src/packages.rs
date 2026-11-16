//! Packages: resolving specifiers through package.json `exports` and the
//! lock, and where sofi's cache keeps each package. With `files`, the only
//! modules that touch the disk or the environment.
use std::{
    io,
    path::{Path, PathBuf},
};

pub(crate) mod exports;
#[cfg(test)]
mod exports_cases;

/// The file in a cached package that holds the `sha512-<base64>` digest its
/// tarball was verified against when it was installed.
const INTEGRITY_FILE: &str = ".sofi-integrity";

/// sofi's package cache: the directory `sofi fetch` fills, a package at
/// `npm/<name>@<version>/`, and generation reads dependency types from.
///
/// # Examples
///
/// ```
/// let cache = sofi_codegen::Cache::new("/c");
/// let lit = cache.package("lit", "3.3.1").ok_or("not a plain name")?;
/// assert!(lit.path().ends_with("lit@3.3.1"));
/// assert!(cache.package("../x", "1").is_none());
/// # Ok::<(), &str>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    /// The cache in the directory `root`.
    ///
    /// # Examples
    ///
    /// ```
    /// let cache = sofi_codegen::Cache::new("tests/fixtures/cache");
    /// # let _ = cache;
    /// ```
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The cache of the user running sofi: `$XDG_CACHE_HOME/sofi`, else
    /// `~/.cache/sofi`, else `%LOCALAPPDATA%\sofi`; none without any of them.
    /// Both the library and the `sofi` binary use it unless told another.
    ///
    /// # Examples
    ///
    /// ```
    /// let cache = sofi_codegen::Cache::user();
    /// # let _ = cache;
    /// ```
    #[must_use]
    pub fn user() -> Option<Self> {
        user_root(env_path).map(Self::new)
    }

    /// Where the cache keeps `name` at `version`; none when either would
    /// leave the cache.
    ///
    /// # Examples
    ///
    /// ```
    /// let cache = sofi_codegen::Cache::new("/c");
    /// assert!(cache.package("@a/b", "1.0.0").is_some());
    /// assert!(cache.package("a", "1/../../x").is_none());
    /// ```
    #[must_use]
    pub fn package(&self, name: &str, version: &str) -> Option<PackageDir> {
        let dir = PathBuf::from(format!("{name}@{version}"));
        dir.components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
            .then(|| PackageDir(self.npm().join(dir)))
    }

    /// The directory the packages are in.
    pub(crate) fn npm(&self) -> PathBuf {
        self.root.join("npm")
    }
}

/// The non-empty environment variable `name`, as a path.
fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The root of the user's cache with the environment given as a function.
fn user_root(var: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    var("XDG_CACHE_HOME")
        .map(|dir| dir.join("sofi"))
        .or_else(|| var("HOME").map(|home| home.join(".cache").join("sofi")))
        .or_else(|| var("LOCALAPPDATA").map(|dir| dir.join("sofi")))
}

/// The directory of one package in the [`Cache`], which may not be there.
///
/// # Examples
///
/// ```
/// let lit = sofi_codegen::Cache::new("/nowhere").package("lit", "3.3.1").ok_or("bad name")?;
/// assert!(!lit.verified("sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg=="));
/// # Ok::<(), &str>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDir(PathBuf);

impl PackageDir {
    /// The directory.
    ///
    /// # Examples
    ///
    /// ```
    /// let lit = sofi_codegen::Cache::new("/c").package("lit", "3.3.1").ok_or("bad name")?;
    /// assert_eq!(lit.path(), std::path::Path::new("/c/npm/lit@3.3.1"));
    /// # Ok::<(), &str>(())
    /// ```
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Whether the package was installed from a tarball verified against
    /// one of the digests in `integrity`. The cache is keyed by name and
    /// version only, so a package another lock installed does not count.
    ///
    /// # Examples
    ///
    /// ```
    /// let lit = sofi_codegen::Cache::new("/nowhere").package("lit", "3.3.1").ok_or("bad name")?;
    /// assert!(!lit.verified("sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg=="));
    /// # Ok::<(), &str>(())
    /// ```
    #[must_use]
    pub fn verified(&self, integrity: &str) -> bool {
        std::fs::read_to_string(self.0.join(INTEGRITY_FILE))
            .is_ok_and(|held| integrity.split_whitespace().any(|hash| hash == held.trim()))
    }

    /// Replaces what the directory holds with the files `unpack` writes into
    /// the directory it is given, recorded as verified against the digest
    /// `integrity`. The files go into a sibling first and are renamed into
    /// place: the package is there whole with its digest, or not at all.
    ///
    /// # Errors
    ///
    /// When `unpack` fails or the files cannot be put in place, unless
    /// another run installed the package with `integrity` meanwhile.
    ///
    /// # Examples
    ///
    /// ```
    /// let tmp = tempfile::tempdir().map_err(|error| error.to_string())?;
    /// let tiny = sofi_codegen::Cache::new(tmp.path()).package("tiny", "1.0.0").ok_or("bad name")?;
    /// tiny.install("sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==", |dir| std::fs::write(dir.join("package.json"), "{}"))
    ///     .map_err(|error| error.to_string())?;
    /// assert!(tiny.verified("sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg=="));
    /// # Ok::<(), String>(())
    /// ```
    pub fn install(
        &self,
        integrity: &str,
        unpack: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let staging = self.0.with_file_name(format!(".partial-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&staging));
        let placed = std::fs::create_dir_all(&staging)
            .and_then(|()| unpack(&staging))
            .and_then(|()| std::fs::write(staging.join(INTEGRITY_FILE), integrity))
            // What is there came from another lock or an older sofi; it goes
            // only once the new files are whole.
            .inspect(|()| drop(std::fs::remove_dir_all(&self.0)))
            .and_then(|()| std::fs::rename(&staging, &self.0));
        // After a failure nothing is left beside the package.
        drop(std::fs::remove_dir_all(&staging));
        // Another run may have installed it first.
        placed.or_else(|error| self.verified(integrity).then_some(()).ok_or(error))
    }
}

/// One package of a library's tree pinned at an exact version, with the
/// integrity of its tarball: what a `[pins]` entry of `sofi.toml` holds.
///
/// # Examples
///
/// ```
/// let pin = sofi_codegen::Pin {
///     name: "lit".to_owned(),
///     version: "3.3.1".to_owned(),
///     integrity: "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==".to_owned(),
/// };
/// # let _ = pin;
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    /// The package name, `@scope/name` for a scoped one.
    pub name: String,
    /// The exact version.
    pub version: String,
    /// The `sha512-<base64>` digest of the tarball.
    pub integrity: String,
}

/// What names the version of each package of the library's tree: a
/// package-lock.json, or the pins of `sofi.toml`.
pub(crate) enum Lock<'a> {
    /// A package-lock.json, read from `path`.
    File { path: PathBuf, value: serde_json::Value },
    /// The pins given to [`Elements::pins`](crate::Elements::pins).
    Pins(&'a [Pin]),
}

impl Lock<'_> {
    /// The version and, unless a link, the integrity of the top-level
    /// package `name`.
    pub(crate) fn locked(&self, name: &str) -> Option<(&str, Option<&str>)> {
        match self {
            Self::File { value, .. } => file_entry(value, name),
            Self::Pins(pins) => pins
                .iter()
                .find(|pin| pin.name == name)
                .map(|pin| (pin.version.as_str(), Some(pin.integrity.as_str()))),
        }
    }

    /// The name and version of every top-level package that is not a dev
    /// dependency.
    pub(crate) fn packages(&self) -> Vec<(&str, &str)> {
        match self {
            Self::File { value, .. } => file_packages(value),
            Self::Pins(pins) => pins.iter().map(|pin| (&*pin.name, &*pin.version)).collect(),
        }
    }

    /// The file the lock was read from; none for pins.
    pub(crate) fn path(&self) -> Option<&Path> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::Pins(_) => None,
        }
    }
}

/// The version and integrity of the top-level package `name` in the
/// package-lock.json `value`.
// shortcut: only the top-level `node_modules/<name>` entry counts, never a
// nested one; upgrade when a library needs two versions of one package.
fn file_entry<'a>(value: &'a serde_json::Value, name: &str) -> Option<(&'a str, Option<&'a str>)> {
    let entry = value.get("packages")?.get(format!("node_modules/{name}").as_str())?;
    let integrity = entry.get("integrity").and_then(serde_json::Value::as_str);
    Some((entry.get("version")?.as_str()?, integrity))
}

/// The name and version of every top-level package of the package-lock.json
/// `value` that is not a dev dependency.
fn file_packages(value: &serde_json::Value) -> Vec<(&str, &str)> {
    value
        .get("packages")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry.get("dev") != Some(&serde_json::Value::Bool(true)))
        .filter_map(top_level)
        .collect()
}

/// The name and version of a lock entry for a top-level package.
fn top_level<'a>((key, entry): (&'a String, &'a serde_json::Value)) -> Option<(&'a str, &'a str)> {
    let name = key.strip_prefix("node_modules/").filter(|name| !name.contains("node_modules/"))?;
    Some((name, entry.get("version")?.as_str()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::integrity;

    /// The cache root when the environment holds `vars`.
    fn root(vars: &[(&str, &str)]) -> Option<PathBuf> {
        let var = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| PathBuf::from(v.1));
        user_root(var)
    }

    #[test]
    fn the_cache_root_follows_xdg_then_home_then_local_app_data() {
        let all = &[("XDG_CACHE_HOME", "/x"), ("HOME", "/h"), ("LOCALAPPDATA", "/l")];
        assert_eq!(root(all), Some("/x/sofi".into()));
        assert_eq!(root(&all[1..]), Some("/h/.cache/sofi".into()));
        assert_eq!(root(&all[2..]), Some("/l/sofi".into()));
        assert_eq!(root(&[]), None);
    }

    #[test]
    fn a_failed_install_keeps_the_package_that_was_there() -> io::Result<()> {
        let tmp = tempfile::tempdir()?;
        let tiny = Cache::new(tmp.path()).package("tiny", "1.0.0").ok_or(io::ErrorKind::Other)?;
        let old = integrity(b"old");
        tiny.install(&old, |dir| std::fs::write(dir.join("package.json"), "{}"))?;
        let failed = tiny.install(&integrity(b"new"), |_| Err(io::ErrorKind::Other.into()));
        assert!(failed.is_err());
        assert!(tiny.verified(&old));
        Ok(())
    }

    #[test]
    fn a_package_lives_at_name_at_version_and_cannot_leave_the_cache() {
        let cache = Cache::new("/c");
        let dir = |name, version| cache.package(name, version).map(|dir| dir.0);
        assert_eq!(dir("lit", "3.3.1"), Some("/c/npm/lit@3.3.1".into()));
        assert_eq!(dir("@a/b", "1.0.0"), Some("/c/npm/@a/b@1.0.0".into()));
        assert_eq!(dir("../x", "1"), None);
        assert_eq!(dir("a", "1/../../x"), None);
        assert_eq!(dir("/abs", "1"), None);
    }

    #[test]
    fn a_lock_and_pins_name_the_same_versions() {
        let real = integrity(b"lit 3.3.1");
        let pins =
            [Pin { name: "lit".to_owned(), version: "3.3.1".to_owned(), integrity: real.clone() }];
        let lit = serde_json::json!({ "version": "3.3.1", "integrity": real });
        let value = serde_json::json!({ "packages": { "node_modules/lit": lit } });
        let file = Lock::File { path: PathBuf::from("package-lock.json"), value };
        assert_eq!(Lock::Pins(&pins).locked("lit"), file.locked("lit"));
        assert_eq!(Lock::Pins(&pins).packages(), file.packages());
        assert_eq!(file.locked("lit"), Some(("3.3.1", Some(real.as_str()))));
    }
}
