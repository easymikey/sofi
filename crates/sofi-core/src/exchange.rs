//! Shell requests and responses.
//!
//! The shell fulfills each [`Request`] and reruns the plan with the updated [`Responses`].

use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::path::PathBuf;

use sofi_types::{
    integrity::Integrity,
    package_name::{PackageId, PackageName},
};

use crate::{
    advisory::AdvisoryRecord,
    elements,
    event::Event,
    fetch::{self, FetchOutcome, Package, RegistryError, TarballChangePolicy},
    file::{self, CopyPair, CopyStatus, Dir, File},
    registry::Packument,
    secret::Text,
};
pub use crate::{
    command::{
        generate::{
            RunOptions,
            libraries::GenerationJob,
            work::{
                AssetSource, CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs,
                Stylesheets,
            },
        },
        vendor::{
            VENDORED_FILE_MODE, VendorOutcome, VendorPlans, VendorRequest, VendorWrite,
            VendorWriteSource,
        },
    },
    npmrc::Registry,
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

/// Something a plan must learn from the shell before it can go on.
/// Each need has its own answer field in [`Responses`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Request {
    /// The version of the `sofi` library linked to the shell for `init --build-rs`.
    SofiVersion,
    /// A file.
    Read(PathBuf),
    /// Compare a source file with its destination without buffering contents.
    CopyCheck(CopyPair),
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
    /// What the registry of `registry` warns of the release `id`.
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
        tarball_change_policy: TarballChangePolicy,
    },
    /// Where the cache keeps the package with that digest, when it has it.
    Cached(Integrity),
    /// Compare the selected elements of two manifests.
    CompareManifests(elements::ManifestComparison),
    /// The mistakes of markup files, against the elements of a manifest.
    Lint(elements::LintRequest),
    /// The code of the jobs of a config file, planned by the generator.
    Generate(Box<CodegenRequest>),
    /// Vendor or bundle packages via Oxc in the shell.
    Vendor(Box<VendorRequest>),
}

/// A deterministic batch of independent [`Request`]s a round stops at together.
pub type Requests = BTreeSet<Request>;

mod sealed {
    pub(crate) trait Sealed {}
}

/// Associates a lookup with its answer in [`Responses`], the [`Request`] to
/// issue if missing, and its optional progress [`Event`].
pub(crate) trait Query: sealed::Sealed + Ord + Clone {
    type Key: Ord;
    type Answer: Clone;

    fn key(&self) -> &Self::Key;
    fn answers(responses: &Responses) -> &BTreeMap<Self::Key, Self::Answer>;
    fn into_request(self) -> Request;
    fn event(&self) -> Option<Event>;
}

/// Query key for reading a file path from [`Responses::read`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReadFile(pub(crate) PathBuf);

/// Query key for reading `.npmrc` routing from [`Responses::npmrc`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReadNpmrc(pub(crate) PathBuf);

macro_rules! impl_queries {
    ($(
        $ty:ty => {
            key: $key:ty,
            answer: $answer:ty,
            table: $table:ident,
            key_ref: |$query:ident| $key_expr:expr,
            request: $request:expr,
            event: $event:expr,
        }
    ),* $(,)?) => {
        $(
            impl sealed::Sealed for $ty {}
            impl Query for $ty {
                type Key = $key;
                type Answer = $answer;

                fn key(&self) -> &Self::Key {
                    let $query = self;
                    $key_expr
                }

                fn answers(responses: &Responses) -> &BTreeMap<Self::Key, Self::Answer> {
                    &responses.$table
                }

                fn into_request(self) -> Request {
                    ($request)(self)
                }

                fn event(&self) -> Option<Event> {
                    ($event)(self)
                }
            }
        )*
    };
}

impl_queries! {
    ReadFile => {
        key: PathBuf,
        answer: Result<File, file::Error>,
        table: read,
        key_ref: |query| &query.0,
        request: |ReadFile(path)| Request::Read(path),
        event: |ReadFile(path): &Self| Some(Event::Reading(path.clone())),
    },
    CopyPair => {
        key: Self,
        answer: Result<CopyStatus, file::Error>,
        table: copy_check,
        key_ref: |query| query,
        request: Request::CopyCheck,
        event: |_| None,
    },
    ReadNpmrc => {
        key: PathBuf,
        answer: Result<Text, file::Error>,
        table: npmrc,
        key_ref: |query| &query.0,
        request: |ReadNpmrc(dir)| Request::Npmrc(dir),
        event: |ReadNpmrc(dir): &Self| Some(Event::Npmrc(dir.clone())),
    },
    Dir => {
        key: Self,
        answer: Result<(PathBuf, Vec<PathBuf>), file::Error>,
        table: list,
        key_ref: |query| query,
        request: Request::List,
        event: |dir: &Self| Some(Event::Listing(dir.clone())),
    },
    (PackageName, Registry) => {
        key: Self,
        answer: Result<PackumentResponse, RegistryError>,
        table: packument,
        key_ref: |query| query,
        request: |(name, registry)| Request::Packument { name, registry },
        event: |(name, registry): &Self| Some(Event::LookingUp {
            name: name.clone(),
            registry: registry.url.clone(),
        }),
    },
    (PackageId, Registry) => {
        key: Self,
        answer: Result<Vec<AdvisoryRecord>, RegistryError>,
        table: advisories,
        key_ref: |query| query,
        request: |(id, registry)| Request::Advisories { id, registry },
        event: |(id, registry): &Self| Some(Event::Auditing {
            id: id.clone(),
            registry: registry.url.clone(),
        }),
    },
    (Package, TarballChangePolicy) => {
        key: Self,
        answer: Result<FetchOutcome, fetch::Error>,
        table: fetch,
        key_ref: |query| query,
        request: |(package, tarball_change_policy)| Request::Fetch {
            package: Box::new(package),
            tarball_change_policy,
        },
        event: |_| None,
    },
    Integrity => {
        key: Self,
        answer: InCache,
        table: cached,
        key_ref: |query| query,
        request: Request::Cached,
        event: |_| None,
    },
    elements::ManifestComparison => {
        key: Self,
        answer: Result<elements::ManifestDiff, elements::Error>,
        table: manifest_diffs,
        key_ref: |query| query,
        request: Request::CompareManifests,
        event: |comparison: &Self| Some(Event::Describing(comparison.after.clone())),
    },
    elements::LintRequest => {
        key: Self,
        answer: Result<Vec<elements::FileFinding>, elements::Error>,
        table: lint,
        key_ref: |query| query,
        request: Request::Lint,
        event: |lint: &Self| {
            lint.targets
                .first()
                .map(|target| Event::Describing(elements::Manifest::File(target.manifest.clone())))
        },
    },
    CodegenRequest => {
        key: Self,
        answer: Result<CodegenResponse, Vec<String>>,
        table: generate,
        key_ref: |query| query,
        request: |request| Request::Generate(Box::new(request)),
        event: |_| None,
    },
    VendorRequest => {
        key: Self,
        answer: Result<VendorOutcome, Vec<String>>,
        table: vendor,
        key_ref: |query| query,
        request: |request| Request::Vendor(Box::new(request)),
        event: |_| None,
    },
}

/// A registry answer parsed once when received. Replays and tarball lookup
/// share the result, including failures, without retaining any raw JSON.
#[derive(Debug, Clone)]
pub struct PackumentResponse(Result<Arc<Packument>, Arc<serde_json::Error>>);

impl From<&str> for PackumentResponse {
    fn from(text: &str) -> Self {
        Self(text.parse().map(Arc::new).map_err(Arc::new))
    }
}

impl PackumentResponse {
    /// Shares the parsed document with the caller.
    ///
    /// # Errors
    /// Returns the parse error if the registry returned an invalid packument.
    pub fn parsed(&self) -> Result<Arc<Packument>, &serde_json::Error> {
        self.0.as_ref().map(Arc::clone).map_err(AsRef::as_ref)
    }
}

/// Registry answers keyed by the complete request, including the TLS policy.
pub type PackumentMap = BTreeMap<(PackageName, Registry), Result<PackumentResponse, RegistryError>>;

/// Everything the shell has brought so far, one field per kind of [`Request`].
///
/// # Examples
///
/// ```
/// # use sofi_core::exchange::Responses;
/// assert!(Responses::default().read.is_empty());
/// ```
#[derive(Debug, Clone, Default)]
pub struct Responses {
    /// The shell's linked `sofi` version, not its own package version.
    pub sofi_version: Option<&'static str>,
    /// The files read.
    pub read: BTreeMap<PathBuf, Result<File, file::Error>>,
    /// Source-to-destination file comparisons without buffered bytes.
    pub copy_check: BTreeMap<CopyPair, Result<CopyStatus, file::Error>>,
    /// The directories listed: where each is, and its files relative to it.
    pub list: BTreeMap<Dir, Result<(PathBuf, Vec<PathBuf>), file::Error>>,
    /// The `.npmrc` texts, by directory.
    pub npmrc: BTreeMap<PathBuf, Result<Text, file::Error>>,
    /// The parsed packuments.
    pub packument: PackumentMap,
    /// Registry warnings in response order, keyed by the requested release and registry.
    pub advisories: BTreeMap<(PackageId, Registry), Result<Vec<AdvisoryRecord>, RegistryError>>,
    /// The packages put into the cache.
    pub fetch: BTreeMap<(Package, TarballChangePolicy), Result<FetchOutcome, fetch::Error>>,
    /// What the cache holds, by digest.
    pub cached: BTreeMap<Integrity, InCache>,
    /// The diff or comparison error for each pair of manifests and its selection.
    pub manifest_diffs:
        BTreeMap<elements::ManifestComparison, Result<elements::ManifestDiff, elements::Error>>,
    /// The findings or manifest error for each lint request.
    pub lint: BTreeMap<elements::LintRequest, Result<Vec<elements::FileFinding>, elements::Error>>,
    /// What the generator planned, by the jobs asked.
    pub generate: BTreeMap<CodegenRequest, Result<CodegenResponse, Vec<String>>>,
    /// What `--used` / `--bundle` vendoring planned.
    pub vendor: BTreeMap<VendorRequest, Result<VendorOutcome, Vec<String>>>,
}
