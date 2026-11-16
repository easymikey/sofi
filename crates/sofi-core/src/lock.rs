//! What is already pinned: the packages of a library's `package-lock.json`,
//! or the `[pins]` of a config file. `fetch` and `vendor` start from it.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    fetch::Check,
    file::{self, Dir, File},
    npmrc::Beside,
    package::{Integrity, PackageName, ParseError, Pin, TarballUrl, Version},
};

/// Why a lock cannot be used.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// No lock above the manifest.
    #[error("the library at {} has no package-lock.json; run npm install there once", dir.display())]
    NoLock {
        /// The directory of the manifest looked above.
        dir: PathBuf,
    },
    /// The lock is not JSON.
    #[error("cannot read the lock {}", path.display())]
    Syntax {
        /// The lock.
        path: PathBuf,
        /// What the JSON reader says.
        #[source]
        source: serde_json::Error,
    },
    /// An entry the digest or the tarball URL of which cannot be used.
    #[error("cannot use the lock entry {name} {version}")]
    Entry {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
        /// Why the entry is refused.
        #[source]
        source: ParseError,
    },
    /// The lock is not text.
    #[error(transparent)]
    #[diagnostic(transparent)]
    NotText(#[from] file::Error),
}

/// Where the packages come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// The `[pins]` of a config file.
    Pins,
    /// The lock at this path.
    Lock(PathBuf),
}

/// A package to fetch: what it is, and what its tarball must be.
pub type Entry = (PackageName, Version, Check);

/// Packages and library folders, and the directory whose `.npmrc` routes them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub struct Locked {
    origin: Origin,
    dir: PathBuf,
    packages: Vec<Entry>,
}

/// The path and the text of the lock above `manifest`.
fn text_of(manifest: &Path, lock: File) -> Result<(PathBuf, String), Error> {
    let File::Found { .. } = lock else {
        let dir = manifest.parent().unwrap_or_else(|| Path::new(""));
        return Err(Error::NoLock { dir: dir.to_owned() });
    };
    Ok(lock.found()?)
}

/// The entry of the lock under `key`, unless it lacks a part: a link or a git
/// dependency has no digest or tarball, and is skipped.
fn entry(key: &str, entry: &serde_json::Value) -> Option<Result<Entry, Error>> {
    let text = |field: &str| entry.get(field)?.as_str();
    let name = PackageName::try_from(key.rsplit_once("node_modules/")?.1).ok()?;
    let version = Version::parse(text("version")?).ok()?;
    let tarball = TarballUrl::try_from(text("resolved")?);
    // A weaker digest would weaken the check, so the entry fails instead.
    let source = Integrity::try_from(text("integrity")?)
        .and_then(|integrity| tarball.map(|tarball| Check::Locked(Box::new((tarball, integrity)))));
    Some(match source {
        Ok(source) => Ok((name, version, source)),
        Err(source) => Err(Error::Entry { name, version, source }),
    })
}

impl Locked {
    /// The packages of a lock found above `manifest`, as its runtime packages:
    /// every entry of `packages` but the root and the dev-only ones.
    ///
    /// # Errors
    ///
    /// The lock is missing, is not JSON, or has an entry with no usable digest or tarball URL.
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::path::Path;
    /// # use sofi_core::{file::File, lock::Locked};
    /// # fn main() -> Result<(), Box<dyn core::error::Error>> {
    /// let text = r#"{"packages": {"": {}, "node_modules/lit": {"version": "3.0.0",
    ///     "resolved": "https://r/lit.tgz", "integrity": "sha512-x"}}}"#;
    /// let lock = File::Found { path: "lib/package-lock.json".into(), bytes: text.as_bytes().to_vec(), mode: None };
    /// assert_eq!(Locked::lock(Path::new("lib/package.json"), lock)?.entries().len(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub fn lock(manifest: &Path, lock: File) -> Result<Self, Error> {
        let (path, text) = text_of(manifest, lock)?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|source| Error::Syntax { path: path.clone(), source })?;
        value
            .get("packages")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(_, found)| found.get("dev") != Some(&serde_json::Value::Bool(true)))
            .filter_map(|(key, found)| entry(key, found))
            .collect::<Result<_, _>>()
            .map(|packages| Self { origin: Origin::Lock(path), dir, packages })
    }

    /// The packages `pins` name, to fetch against the digest each pin holds;
    /// `dir` is the directory of the config file.
    ///
    /// # Examples
    ///
    /// ```
    /// # use std::collections::BTreeMap;
    /// # use sofi_core::lock::Locked;
    /// let locked = Locked::pinned("app".into(), BTreeMap::new());
    /// assert!(locked.entries().is_empty());
    /// ```
    pub fn pinned(dir: PathBuf, pins: BTreeMap<PackageName, Pin>) -> Self {
        let packages = pins
            .into_iter()
            .map(|(name, Pin { version, integrity })| (name, version, Check::Pinned(integrity)))
            .collect();
        Self { origin: Origin::Pins, dir, packages }
    }

    /// Where the packages come from.
    #[must_use]
    pub const fn origin(&self) -> &Origin {
        &self.origin
    }

    /// The packages, in the order of the lock or of the names of the pins.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.packages
    }
}

/// The `.npmrc` that routes the packages is the one beside the lock or the config file.
impl Beside for Locked {
    fn dir(&self) -> PathBuf {
        self.dir.clone()
    }
}

impl file::Dirs for Locked {
    fn dirs(&self) -> Vec<Dir> {
        let cached = self
            .packages
            .iter()
            .map(|(name, version, _)| Dir::Cached { name: name.clone(), version: version.clone() });
        let folder = matches!(self.origin, Origin::Lock(_)).then(|| Dir::Folder(self.dir.clone()));
        cached.chain(folder).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::Dirs;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    fn found(text: &str) -> File {
        File::Found {
            path: "lib/package-lock.json".into(),
            bytes: text.as_bytes().to_vec(),
            mode: None,
        }
    }

    const LOCK: &str = r#"{"lockfileVersion": 3, "packages": {
        "": {"name": "kit", "version": "0.0.0"},
        "node_modules/lit": {"version": "3.3.1", "resolved": "https://r/lit-3.3.1.tgz", "integrity": "sha512-a"},
        "node_modules/lit/node_modules/@lit/reactive": {"version": "2.0.0", "resolved": "https://r/reactive-2.0.0.tgz", "integrity": "sha512-b"},
        "node_modules/typescript": {"version": "5.9.2", "resolved": "https://r/ts.tgz", "integrity": "sha512-c", "dev": true},
        "node_modules/linked": {"resolved": "../linked", "link": true}
    }}"#;

    #[test]
    fn a_lock_lists_its_runtime_packages_without_the_root_and_dev_only_ones() -> TestResult {
        let locked = Locked::lock(Path::new("lib/package.json"), found(LOCK))?;
        let names: Vec<_> = locked.entries().iter().map(|(name, ..)| name.to_string()).collect();
        assert_eq!(names, ["lit", "@lit/reactive"]);
        assert_eq!(locked.origin(), &Origin::Lock("lib/package-lock.json".into()));
        assert_eq!(locked.dirs().last(), Some(&Dir::Folder("lib".into())));
        Ok(())
    }

    #[test]
    fn a_missing_lock_is_told_with_the_directory_of_its_manifest() {
        let missing = File::Missing { path: "lib/package-lock.json".into() };
        let error = Locked::lock(Path::new("lib/package.json"), missing).err();
        assert_eq!(
            error.map(|error| error.to_string()),
            Some(
                "the library at lib has no package-lock.json; run npm install there once"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_lock_that_is_not_json_is_a_syntax_error() {
        let error = Locked::lock(Path::new("lib/package.json"), found("x")).err();
        assert!(matches!(error, Some(Error::Syntax { .. })));
    }

    #[test]
    fn an_entry_without_a_sha512_digest_fails_the_lock() {
        let weak = r#"{"packages": {"node_modules/lit": {"version": "3.3.1",
            "resolved": "https://r/lit.tgz", "integrity": "sha1-a"}}}"#;
        let error = Locked::lock(Path::new("lib/package.json"), found(weak)).err();
        assert!(matches!(error, Some(Error::Entry { .. })));
    }
}
