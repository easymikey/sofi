//! What a plan cannot go on without ([`Request`]) and what the shell brought
//! back ([`Responses`]). The plan only asks the answers; the shell, which
//! reaches files and sockets, fills them one need at a time and plans again.

use alloc::collections::BTreeMap;
use std::path::PathBuf;

use crate::{
    ask, elements,
    fetch::{self, Package, RegistryError, Tarball, Unpacked},
    file::{self, Dir, File},
    package::{Integrity, PackageName, RegistryUrl, Version},
    secret::{Bearer, Text},
};

/// One release the cache is asked for, by the digest it must have.
///
/// # Examples
///
/// ```
/// # use sofi_core::{exchange::Release, package::{Integrity, PackageName, Version}};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let release = Release {
///     name: PackageName::try_from("lit")?,
///     version: Version::parse("3.3.1")?,
///     integrity: Integrity::try_from("sha512-x")?,
/// };
/// assert_eq!(release.name.as_str(), "lit");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Release {
    /// The package.
    pub name: PackageName,
    /// The release.
    pub version: Version,
    /// The digest the cached release must have.
    pub integrity: Integrity,
}

/// What the cache holds of a [`Release`].
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::InCache;
/// assert_ne!(InCache::Absent, InCache::NoCache);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InCache {
    /// It is there with that digest, unpacked in this directory.
    Dir(PathBuf),
    /// The cache does not hold it, or holds another digest.
    Absent,
    /// The world has no cache directory at all.
    NoCache,
}

/// A value that can be followed by `.cached()`: it names the releases it
/// wants to know the cache state of.
#[diagnostic::on_unimplemented(
    message = "`cached` needs releases: `{Self}` names none",
    label = "this value has no releases to look up",
    note = "`.cached()` goes on a value with `impl exchange::Releases`"
)]
pub trait Releases {
    /// The releases to look up.
    fn releases(&self) -> Vec<Release>;
}

/// How a request is signed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Auth {
    /// No token.
    Anonymous,
    /// The token of `.npmrc` for the registry.
    Bearer(Bearer),
}

/// Where to ask for a package, and how.
///
/// # Examples
///
/// ```
/// # use sofi_core::{exchange::{Auth, Route}, package::RegistryUrl};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let route = Route { registry: RegistryUrl::npmjs(), auth: Auth::Anonymous };
/// assert!(route < Route { registry: RegistryUrl::try_from("https://z.dev")?, auth: Auth::Anonymous });
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Route {
    /// The registry to ask.
    pub registry: RegistryUrl,
    /// How to sign the request.
    pub auth: Auth,
}

/// Something outside the process a plan has to know before it can go on.
/// Each need has its own answer field in [`Responses`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// A file.
    Read(PathBuf),
    /// The nearest `package-lock.json` above this manifest.
    Lock(PathBuf),
    /// Where the dir is, and the files under it, relative to it.
    List(Dir),
    /// The `.npmrc` of this directory over the user's.
    Npmrc(PathBuf),
    /// What the registry of `route` says of `name`, as sent.
    Packument {
        /// The package.
        name: PackageName,
        /// Where to ask, and how.
        route: Route,
    },
    /// What the registry of `route` warns of `name` at `version`, an advisory per line.
    Advisories {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
        /// Where to ask, and how.
        route: Route,
    },
    /// Download, verify and unpack unless the cache has it.
    Install {
        /// The package.
        package: Box<Package>,
        /// What to do when the tarball is not the one pinned.
        tarball: Tarball,
    },
    /// Where the cache keeps a release, when it has it with that digest.
    Cached(Release),
    /// The elements of a manifest.
    Describe(elements::Request),
    /// The mistakes of markup files, against the elements of a manifest.
    Lint(elements::Check),
    /// What the person picked from the labels.
    Choose {
        /// The question.
        title: &'static str,
        /// The choices.
        labels: Vec<&'static str>,
        /// Numbers the question, so asking again is a new need.
        asked: usize,
    },
    /// A line the person typed.
    Line {
        /// The question.
        title: String,
        /// What an empty line, and a run without a terminal, answers.
        default: Option<String>,
        /// Numbers the question, so asking again is a new need.
        asked: usize,
    },
}

/// Everything the shell has brought so far, one map per kind of [`Request`].
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::Responses;
/// assert!(Responses::default().read.is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Responses {
    /// The files read.
    pub read: BTreeMap<PathBuf, Result<File, file::Error>>,
    /// The locks found, by manifest.
    pub lock: BTreeMap<PathBuf, Result<File, file::Error>>,
    /// The directories listed: where each is, and its files relative to it.
    pub list: BTreeMap<Dir, Result<(PathBuf, Vec<PathBuf>), file::Error>>,
    /// The `.npmrc` texts, by directory.
    pub npmrc: BTreeMap<PathBuf, Result<Text, file::Error>>,
    /// The packuments, as sent.
    pub packument: BTreeMap<(PackageName, Route), Result<String, RegistryError>>,
    /// The advisories, an advisory per line.
    pub advisories: BTreeMap<(PackageName, Version, Route), Result<String, RegistryError>>,
    /// The packages put into the cache.
    pub install: BTreeMap<(Package, Tarball), Result<Unpacked, fetch::Error>>,
    /// What the cache holds, by release.
    pub cached: BTreeMap<Release, InCache>,
    /// The manifests described.
    pub describe: BTreeMap<elements::Request, Result<elements::Module, elements::Error>>,
    /// The mistakes found, by what was checked.
    pub lint: BTreeMap<elements::Check, Result<Vec<elements::Finding>, elements::Error>>,
    /// The menu picks, by question number.
    pub choose: BTreeMap<usize, Result<ask::Choice, ask::Error>>,
    /// The typed lines, by question number.
    pub line: BTreeMap<usize, Result<String, ask::Error>>,
}
