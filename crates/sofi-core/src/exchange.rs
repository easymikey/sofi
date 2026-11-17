//! What a plan cannot go on without ([`Request`]) and what the shell brought
//! back ([`Responses`]). The plan only asks the answers; the shell, which
//! reaches files and sockets, fills them one need at a time and plans again.

use alloc::collections::BTreeMap;
use std::path::PathBuf;

pub use crate::command::generate::work::{Answer, Asked, Editor, Effect, Kind, Library};
use crate::{
    ask, elements,
    fetch::{self, Package, RegistryError, Tarball, Unpacked},
    file::{self, Dir, File},
    package::{Integrity, PackageId, PackageName, RegistryUrl},
    secret::{Bearer, Text},
};

/// What the cache holds under a digest.
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::InCache;
/// assert_ne!(InCache::Absent, InCache::NoCache);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InCache {
    /// It is there, unpacked in this directory.
    Dir(PathBuf),
    /// The cache does not hold it.
    Absent,
    /// The world has no cache directory at all.
    NoCache,
}

/// A value that can be followed by `.cached()`: it names the digests it wants
/// to know the cache state of.
#[diagnostic::on_unimplemented(
    message = "`cached` needs cache keys: `{Self}` names none",
    label = "this value has no cache keys to look up",
    note = "`.cached()` goes on a value with `impl exchange::CacheKeys`"
)]
pub trait CacheKeys {
    /// The digests to look up.
    fn cache_keys(&self) -> Vec<Integrity>;
}

/// The registry a package is asked from, and the token it takes, if any.
///
/// # Examples
///
/// ```
/// # use sofi_core::{exchange::Registry, package::RegistryUrl};
/// # fn main() -> Result<(), Box<dyn core::error::Error>> {
/// let registry = Registry { url: RegistryUrl::npmjs(), token: None };
/// assert!(registry < Registry { url: RegistryUrl::try_from("https://z.dev")?, token: None });
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Registry {
    /// The registry to ask.
    pub url: RegistryUrl,
    /// The token of `.npmrc` for the registry, if it has one.
    pub token: Option<Bearer>,
}

/// Something outside the process a plan has to know before it can go on.
/// Each need has its own answer field in [`Responses`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// A file.
    Read(PathBuf),
    /// Where the dir is, and the files under it, relative to it.
    List(Dir),
    /// The `.npmrc` of this directory over the user's.
    Npmrc(PathBuf),
    /// What the registry of `registry` says of `name`, as sent.
    Packument {
        /// The package.
        name: PackageName,
        /// Where to ask, and how.
        registry: Registry,
    },
    /// What the registry of `registry` warns of the release `id`, an advisory per line.
    Advisories {
        /// The package release.
        id: PackageId,
        /// Where to ask, and how.
        registry: Registry,
    },
    /// Download, verify and unpack unless the cache has it.
    Fetch {
        /// The package.
        package: Box<Package>,
        /// What to do when the tarball is not the one pinned.
        tarball: Tarball,
    },
    /// Where the cache keeps the package with that digest, when it has it.
    Cached(Integrity),
    /// The elements of a manifest.
    Describe(elements::Request),
    /// The mistakes of markup files, against the elements of a manifest.
    Lint(elements::Check),
    /// The code of the jobs of a config file, planned by the generator.
    Generate(Box<Asked>),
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
    /// The directories listed: where each is, and its files relative to it.
    pub list: BTreeMap<Dir, Result<(PathBuf, Vec<PathBuf>), file::Error>>,
    /// The `.npmrc` texts, by directory.
    pub npmrc: BTreeMap<PathBuf, Result<Text, file::Error>>,
    /// The packuments, as sent.
    pub packument: BTreeMap<(PackageName, Registry), Result<String, RegistryError>>,
    /// The advisories, an advisory per line.
    pub advisories: BTreeMap<(PackageId, Registry), Result<String, RegistryError>>,
    /// The packages put into the cache.
    pub fetch: BTreeMap<(Package, Tarball), Result<Unpacked, fetch::Error>>,
    /// What the cache holds, by digest.
    pub cached: BTreeMap<Integrity, InCache>,
    /// The manifests described.
    pub describe: BTreeMap<elements::Request, Result<elements::Module, elements::Error>>,
    /// The mistakes found, by what was checked.
    pub lint: BTreeMap<elements::Check, Result<Vec<elements::MarkupError>, elements::Error>>,
    /// What the generator planned, by the jobs asked.
    pub generate: BTreeMap<Asked, Answer>,
    /// The menu picks, by question number.
    pub choose: BTreeMap<usize, Result<ask::Choice, ask::Error>>,
    /// The typed lines, by question number.
    pub line: BTreeMap<usize, Result<String, ask::Error>>,
}
