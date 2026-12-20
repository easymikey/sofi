//! What a plan cannot go on without ([`Request`]) and what the shell brought
//! back ([`Responses`]). The plan only asks the answers; the shell, which
//! reaches files and sockets, fills them one need at a time and plans again.

use alloc::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use std::path::PathBuf;

pub use crate::command::generate::{
    RunOptions,
    work::{CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs, GenerationJob},
};
pub use crate::command::vendor::{
    VENDORED_FILE_MODE, VendorOutcome, VendorPlans, VendorRequest, VendorWrite, VendorWriteSource,
};
pub use crate::npmrc::Registry;
use crate::{
    advisory::AdvisoryRecord,
    elements,
    event::Event,
    fetch::{self, FetchOutcome, Package, RegistryError, TarballChangePolicy},
    file::{self, CopyPair, CopyStatus, Dir, File},
    integrity::Integrity,
    package_name::{PackageId, PackageName},
    registry::Packument,
    secret::Text,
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

/// Sealed GADT mapping each query key to its response table, output type,
/// [`Request`] constructor, and optional progress [`Event`].
pub(crate) trait Query: sealed::Sealed + Ord + Clone {
    type Key: Ord;
    type Output: Clone;

    fn key(&self) -> &Self::Key;
    fn table(responses: &Responses) -> &BTreeMap<Self::Key, Self::Output>;
    fn into_request(self) -> Request;
    fn event(&self) -> Option<Event>;
}

/// Query key for reading a file path from [`Responses::read`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReadPath(pub(crate) PathBuf);

/// Query key for reading `.npmrc` routing from [`Responses::npmrc`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct NpmrcDir(pub(crate) PathBuf);

macro_rules! impl_queries {
    ($(
        $ty:ty => {
            key: $key:ty,
            output: $out:ty,
            table: $table:ident,
            key_ref: |$self_key:ident| $key_expr:expr,
            request: $req_expr:expr,
            event: $ev_expr:expr,
        }
    ),* $(,)?) => {
        $(
            impl sealed::Sealed for $ty {}
            impl Query for $ty {
                type Key = $key;
                type Output = $out;

                fn key(&self) -> &Self::Key {
                    let $self_key = self;
                    $key_expr
                }

                fn table(responses: &Responses) -> &BTreeMap<Self::Key, Self::Output> {
                    &responses.$table
                }

                fn into_request(self) -> Request {
                    ($req_expr)(self)
                }

                fn event(&self) -> Option<Event> {
                    ($ev_expr)(self)
                }
            }
        )*
    };
}

impl_queries! {
    ReadPath => {
        key: PathBuf,
        output: Result<File, file::Error>,
        table: read,
        key_ref: |q| &q.0,
        request: |q: Self| Request::Read(q.0),
        event: |q: &Self| Some(Event::Reading(q.0.clone())),
    },
    CopyPair => {
        key: Self,
        output: Result<CopyStatus, file::Error>,
        table: copy_check,
        key_ref: |q| q,
        request: Request::CopyCheck,
        event: |_| None,
    },
    NpmrcDir => {
        key: PathBuf,
        output: Result<Text, file::Error>,
        table: npmrc,
        key_ref: |q| &q.0,
        request: |q: Self| Request::Npmrc(q.0),
        event: |q: &Self| Some(Event::Npmrc(q.0.clone())),
    },
    Dir => {
        key: Self,
        output: Result<(PathBuf, Vec<PathBuf>), file::Error>,
        table: list,
        key_ref: |q| q,
        request: Self::into_dir_request,
        event: |q: &Self| Some(Event::Listing(q.clone())),
    },
    (PackageName, Registry) => {
        key: Self,
        output: Result<PackumentResponse, RegistryError>,
        table: packument,
        key_ref: |q| q,
        request: |(name, registry)| Request::Packument { name, registry },
        event: |(name, registry): &Self| Some(Event::LookingUp {
            name: name.clone(),
            registry: registry.url.clone(),
        }),
    },
    (PackageId, Registry) => {
        key: Self,
        output: Result<Vec<AdvisoryRecord>, RegistryError>,
        table: advisories,
        key_ref: |q| q,
        request: |(id, registry)| Request::Advisories { id, registry },
        event: |(id, registry): &Self| Some(Event::Auditing {
            id: id.clone(),
            registry: registry.url.clone(),
        }),
    },
    (Package, TarballChangePolicy) => {
        key: Self,
        output: Result<FetchOutcome, fetch::Error>,
        table: fetch,
        key_ref: |q| q,
        request: |(package, tarball_change_policy)| Request::Fetch {
            package: Box::new(package),
            tarball_change_policy,
        },
        event: |_| None,
    },
    Integrity => {
        key: Self,
        output: InCache,
        table: cached,
        key_ref: |q| q,
        request: Request::Cached,
        event: |_| None,
    },
    elements::ManifestComparison => {
        key: Self,
        output: Result<elements::ManifestDiff, elements::Error>,
        table: manifest_diffs,
        key_ref: |q| q,
        request: Request::CompareManifests,
        event: |q: &Self| Some(Event::Describing(q.after.clone())),
    },
    elements::LintRequest => {
        key: Self,
        output: Result<Vec<elements::FileFinding>, elements::Error>,
        table: lint,
        key_ref: |q| q,
        request: Request::Lint,
        event: |q: &Self| {
            q.targets
                .first()
                .map(|target| Event::Describing(elements::Manifest::File(target.manifest.clone())))
        },
    },
    CodegenRequest => {
        key: Self,
        output: Result<CodegenResponse, Vec<String>>,
        table: generate,
        key_ref: |q| q,
        request: |q| Request::Generate(Box::new(q)),
        event: |_| None,
    },
    VendorRequest => {
        key: Self,
        output: Result<VendorOutcome, Vec<String>>,
        table: vendor,
        key_ref: |q| q,
        request: |q| Request::Vendor(Box::new(q)),
        event: |_| None,
    },
}

impl Dir {
    const fn into_dir_request(self) -> Request {
        Request::List(self)
    }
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
