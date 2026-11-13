//! Packages: resolving specifiers through package.json `exports` and the
//! lock, and where sofi's cache keeps each package. With `files`, the only
//! modules that touch the disk or the environment.
use std::path::{Path, PathBuf};

pub(crate) mod exports;
#[cfg(test)]
mod exports_cases;

/// The root of sofi's cache: `$XDG_CACHE_HOME/sofi`, else `~/.cache/sofi`,
/// else `%LOCALAPPDATA%\sofi` where there is no home. Both the library and
/// the `sofi` binary use this rule; a caller that wants another directory
/// says so ([`Elements::cache`](crate::Elements::cache)).
///
/// # Examples
///
/// ```
/// let root = sofi_core::cache_root();
/// # let _ = root;
/// ```
#[doc(hidden)]
#[must_use]
pub fn cache_root() -> Option<PathBuf> {
    cache_root_from(|name| {
        std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
    })
}

/// [`cache_root`] with the environment given as a function.
fn cache_root_from(var: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    var("XDG_CACHE_HOME")
        .map(|dir| dir.join("sofi"))
        .or_else(|| var("HOME").map(|home| home.join(".cache").join("sofi")))
        .or_else(|| var("LOCALAPPDATA").map(|dir| dir.join("sofi")))
}

/// Where the cache under `root` keeps `name` at `version`; none when either
/// would leave the cache.
///
/// # Examples
///
/// ```
/// let dir = sofi_core::package_dir(std::path::Path::new("/c"), "lit", "3.3.1");
/// assert!(dir.is_some_and(|dir| dir.ends_with("lit@3.3.1")));
/// assert!(sofi_core::package_dir(std::path::Path::new("/c"), "../x", "1").is_none());
/// ```
#[doc(hidden)]
#[must_use]
pub fn package_dir(root: &Path, name: &str, version: &str) -> Option<PathBuf> {
    let dir = PathBuf::from(format!("{name}@{version}"));
    dir.components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
        .then(|| root.join("npm").join(dir))
}

/// The file in a cached package that holds the `sha512-<base64>` digest its
/// tarball was verified against when `sofi fetch` installed it.
#[doc(hidden)]
pub const INTEGRITY_FILE: &str = ".sofi-integrity";

/// Whether the cached package in `dir` was verified against one of the
/// digests in `integrity`. The cache is keyed by name and version only, so a
/// package another lock installed under the same key does not count.
///
/// # Examples
///
/// ```
/// let dir = std::path::Path::new("/nowhere/npm/lit@3.3.1");
/// assert!(!sofi_core::is_verified(dir, "sha512-x"));
/// ```
#[doc(hidden)]
#[must_use]
pub fn is_verified(dir: &Path, integrity: &str) -> bool {
    std::fs::read_to_string(dir.join(INTEGRITY_FILE))
        .is_ok_and(|held| integrity.split_whitespace().any(|hash| hash == held.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cache root when the environment holds `vars`.
    fn root(vars: &[(&str, &str)]) -> Option<PathBuf> {
        let var = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| PathBuf::from(v.1));
        cache_root_from(var)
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
    fn a_package_lives_at_name_at_version_and_cannot_leave_the_cache() {
        let dir = |name, version| package_dir(Path::new("/c"), name, version);
        assert_eq!(dir("lit", "3.3.1"), Some("/c/npm/lit@3.3.1".into()));
        assert_eq!(dir("@a/b", "1.0.0"), Some("/c/npm/@a/b@1.0.0".into()));
        assert_eq!(dir("../x", "1"), None);
        assert_eq!(dir("a", "1/../../x"), None);
        assert_eq!(dir("/abs", "1"), None);
    }
}
