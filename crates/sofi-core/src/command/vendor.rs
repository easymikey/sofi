//! `sofi vendor`: the files a browser loads, from the cache and the library
//! folders, into a directory a web server serves.

use alloc::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::path::{Path, PathBuf};

use sofi_types::{
    codegen::CodegenSettings,
    integrity::Integrity,
    package_json::{CaseFoldedPath, PackageJson, ordinary_package_file, shipped_browser_plan},
    package_name::{PackageId, PackageName},
    paths,
    pin::{Pin, Pins},
    range::{ParseError, Version},
};

use crate::{
    command::{
        Command,
        fetch::{self, Fetch, PackageSource},
        generate::{
            self,
            libraries::{GenerationJob, resolve_paths},
        },
    },
    config::{
        AssetPath, Assets, BundleBudget, Bundles, Dependency, LibraryGeneration, Source,
        displayed_value,
    },
    exchange::{CacheKeys, InCache},
    file::{self, CopyPair, CopyPairs, CopyStatus, Dir, Dirs, File, Paths},
    plan::{
        Plan, Project,
        answer::{Cached, CheckedCopies, Listed, Read},
        stage::{Settled, Stage},
    },
    registry,
    report::{ExitStatus, FileChanges, Report},
};

/// Permissions of every file copied by `--used` or `--bundle` vendoring.
pub const VENDORED_FILE_MODE: u32 = 0o644;

/// Source of a file written during `--used` or `--bundle` vendoring.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum VendorWriteSource {
    /// Copy an existing file from the package cache or a local library folder.
    Copy(PathBuf),
    /// Write synthesized bytes (for example a minified JS bundle).
    Bytes(Vec<u8>),
}

/// One destination file write planned by the Oxc vendor/bundle step.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct VendorWrite {
    /// Target file path under `[vendor].dir`.
    pub destination: PathBuf,
    /// File contents or source path to copy.
    pub source: VendorWriteSource,
}

/// What the shell plans for `--used` or `--bundle` vendoring and sync.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct VendorRequest {
    /// Selected config path (`sofi.toml` or `Cargo.toml`) used to locate source roots.
    pub config: PathBuf,
    /// Optional explicit manifest path (`sofi vendor --manifest`).
    pub manifest: Option<PathBuf>,
    /// Resolved vendor output directory.
    pub dir: PathBuf,
    /// URL prefix for serving vendored files and bundles (e.g. `"/vendor"`).
    pub url_prefix: String,
    /// Tree-shake vendored JS to the ESM import graph of used components.
    pub used: bool,
    /// Bundle and minify the reachable ESM graph into `bundle.<hash>.js`.
    pub bundle: bool,
    /// Compute drift without modifying files on disk (`sofi sync --check`).
    pub check: bool,
    /// Resolved generation jobs. A vendor-only project has none.
    pub jobs: Vec<GenerationJob>,
    /// Local path library roots from `[dependencies]`.
    pub libraries: Vec<PathBuf>,
    /// Cached registry packages `(PackageId, cache_dir)`.
    pub packages: Vec<(PackageId, PathBuf)>,
    /// Configured static package assets to keep alongside vendored JS.
    pub assets: Assets,
    /// Package names in TOML `[dependencies]` declaration order.
    pub asset_order: Vec<PackageName>,
    /// Optional relative directories or glob patterns from `[vendor].scan`.
    pub scan: Vec<String>,
    /// Package bundle inputs and final output policy.
    pub(crate) bundles: Bundles,
}

impl VendorRequest {
    /// Returns whether to minify the concatenated stylesheet before hashing.
    #[must_use]
    pub const fn minify_css(&self) -> bool {
        self.bundles.minify_css
    }

    /// Returns the configured limits for final bundled bytes.
    #[must_use]
    pub const fn budget(&self) -> BundleBudget {
        self.bundles.budget
    }

    /// Returns the configured standalone bundle path for `name`, if any.
    #[must_use]
    pub fn bundle_file(&self, name: &PackageName) -> Option<&Path> {
        self.bundles.files.get(name).map(AssetPath::as_path)
    }
}

/// Result of planning `--used` / `--bundle` vendoring in the shell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorOutcome {
    /// Destination writes/copies to apply cleanly.
    pub writes: Vec<VendorWrite>,
    /// Stale `bundle.*.js` files to remove from `[vendor].dir`.
    pub removals: Vec<PathBuf>,
    /// Existing files or stale bundles that drifted under `--check`.
    pub drift: Vec<PathBuf>,
    /// Public bundle URL (`"<url-prefix>/bundle.<hash>.js"`) when bundled.
    pub bundle_url: Option<String>,
    /// Public stylesheet URLs in package declaration order.
    pub stylesheet_urls: Vec<String>,
    /// Summary lines for stdout reporting.
    pub lines: Vec<String>,
}

/// A value that can supply an optional [`VendorRequest`] to [`Plan::vendor`](crate::Plan::vendor).
#[diagnostic::on_unimplemented(
    message = "`vendor` needs a request: `{Self}` supplies none",
    label = "this value does not implement `VendorPlans`"
)]
pub trait VendorPlans {
    /// Returns the vendor request to run in the shell, or `None` when `[vendor]` is absent.
    fn vendor_request(&self) -> Option<VendorRequest>;
}

/// Copies the JavaScript of the libraries into a directory a server serves.
#[derive(Debug, Clone)]
pub struct Vendor {
    /// The directory to write `<name>@<version>/...` into, for example `static/vendor` [default: `[vendor].dir` in `sofi.toml`]
    pub dir: Option<PathBuf>,
    /// The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the path libraries and the `[pins]` of the config file]
    pub manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
    pub config: PathBuf,
    /// Tree-shake vendored JS files to the ESM import graph of components used in project sources
    pub used: bool,
    /// Bundle and minify reachable ESM modules into a single content-hashed file
    pub bundle: bool,
    /// The cache to read packages from; for tests.
    pub cache: Option<PathBuf>,
}

/// Why the files cannot be vendored.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Neither `<DIR>` nor `[vendor] dir` was provided.
    #[error("no vendor directory given")]
    MissingDir,
    /// A file to copy is gone, or cannot be used.
    #[error(transparent)]
    File(#[from] file::Error),
    /// A package is pinned and there is no cache directory to find it in.
    #[error("there is no cache directory")]
    NoCache,
    /// The name of the library's package.json, which names its vendor
    /// directory, is not a package name.
    #[error("cannot vendor the library at {}", path.display())]
    Library {
        /// The library folder.
        path: PathBuf,
        /// Why the name is not one.
        #[source]
        source: ParseError,
    },
    /// The `version` of a package.json is not a version.
    #[error("{} in {} is not a version", displayed_value(.text), path.display())]
    NotAVersion {
        /// The package.json.
        path: PathBuf,
        /// Its `version`.
        text: String,
    },
    /// An entry lists an asset the package does not have.
    #[error("{name} lists the asset {} and the package has no such file", path.display())]
    NoAsset {
        /// The entry.
        name: PackageName,
        /// The listed path.
        path: PathBuf,
    },
    /// Strict vendoring cannot identify the requested library and version.
    #[error("cannot locate the package or version for bundle {0}")]
    BundlePackage(PackageName),
    /// The package does not contain its configured bundle as a regular file.
    #[error("{name} does not contain the configured bundle {}", path.display())]
    MissingBundle {
        /// The configured dependency.
        name: PackageName,
        /// The package-relative bundle.
        path: PathBuf,
    },
    /// An earlier publication or a user file would remain beside a strict bundle.
    #[error("unexpected existing vendor file {}", path.display())]
    Stale {
        /// The existing file.
        path: PathBuf,
    },
    /// Another package needs the original modules from a bundle-only dependency.
    #[error("{from} needs modules from {bundle}, which is configured to publish only its bundle")]
    BundleRequired {
        /// The ordinary module package.
        from: PackageName,
        /// Its dependency.
        bundle: PackageName,
    },
    /// An ordinary package lacks readable metadata for selecting its dependencies.
    #[error("cannot read dependencies from {}", path.display())]
    DependencyMetadata {
        /// The package manifest.
        path: PathBuf,
        /// The parse error when the manifest exists.
        #[source]
        source: Option<serde_json::Error>,
    },
    /// Two vendored destination paths collide when compared case-insensitively.
    #[error(
        "vendored destinations {} and {} collide on case-insensitive filesystems",
        first.display(),
        second.display()
    )]
    CaseCollision {
        /// The first destination path.
        first: PathBuf,
        /// The colliding destination path.
        second: PathBuf,
    },
}

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::MissingDir => Details::registered("SOFI0800"),
            Self::File(inner) => inner.details(),
            Self::NoCache => Details::registered("SOFI0322"),
            Self::Library { source, .. } => source.details().caused_by(source),
            Self::NotAVersion { .. } => Details::coded("SOFI0801"),
            Self::NoAsset { .. } => Details::coded("SOFI0802"),
            Self::BundlePackage(_) => Details::coded("SOFI0803"),
            Self::MissingBundle { .. } => Details::coded("SOFI0804"),
            Self::Stale { .. } => Details::registered("SOFI0805"),
            Self::BundleRequired { .. } => Details::coded("SOFI0806"),
            Self::DependencyMetadata { .. } => Details::coded("SOFI0807"),
            Self::CaseCollision { .. } => Details::registered("SOFI0808"),
        }
    }
}

/// Key identifying which summary group a copied file belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum GroupKey {
    /// `--manifest`: shared group key for all writes.
    Manifest,
    /// Config mode: group key for one package or unnamed library label.
    Package(String),
}

impl Command for Vendor {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let cli_mode = VendorMode::from((self.used, self.bundle));
        match self.manifest {
            Some(path) => dispatch_vendor(
                fetch::resolve_manifest_dependencies(project, &path)
                    .map(|resolved| fetch::packages_from_resolution(resolved, path)),
                self.dir,
                cli_mode,
            ),
            None => dispatch_vendor(
                fetch::config_packages(
                    project,
                    Fetch { manifest: None, config: self.config, cache: None },
                ),
                self.dir,
                cli_mode,
            ),
        }
    }
}

fn dispatch_vendor<S: Stage<Settled = S> + Settled>(
    packages: Plan<'_, fetch::ProjectPackages, S>,
    out: Option<PathBuf>,
    cli_mode: VendorMode,
) -> Plan<'_, Report> {
    packages
        .try_map(|project| VendorInputs::resolve(project, out))
        .and_then(|sources, rest| plan_sources(sources, rest, cli_mode))
}

fn plan_sources<S: Stage<Settled = S> + Settled>(
    sources: VendorInputs,
    rest: Plan<'_, (), S>,
    cli_mode: VendorMode,
) -> Plan<'_, Report> {
    let vendor = sources.project_packages.vendor.as_ref();
    let config_mode =
        VendorMode::from((vendor.is_some_and(|v| v.used), vendor.is_some_and(|v| v.bundle)));
    match cli_mode.merge(config_mode) {
        VendorMode::Oxc(mode) => plan_vendor_oxc(rest.map(|()| PendingOxcVendor { sources, mode })),
        VendorMode::CopyAll => plan_vendor(rest.map(|()| sources)),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OxcVendorMode {
    UsedOnly,
    BundleOnly,
    UsedAndBundle,
}

impl OxcVendorMode {
    const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::UsedOnly, Self::UsedOnly) => Self::UsedOnly,
            (Self::BundleOnly, Self::BundleOnly) => Self::BundleOnly,
            (Self::UsedOnly | Self::UsedAndBundle, Self::BundleOnly | Self::UsedAndBundle)
            | (Self::BundleOnly | Self::UsedAndBundle, Self::UsedOnly)
            | (Self::BundleOnly, Self::UsedAndBundle) => Self::UsedAndBundle,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VendorMode {
    CopyAll,
    Oxc(OxcVendorMode),
}

impl VendorMode {
    const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::CopyAll, other) => other,
            (this, Self::CopyAll) => this,
            (Self::Oxc(left), Self::Oxc(right)) => Self::Oxc(left.merge(right)),
        }
    }
}

impl From<(bool, bool)> for VendorMode {
    fn from((used, bundle): (bool, bool)) -> Self {
        match (used, bundle) {
            (false, false) => Self::CopyAll,
            (true, false) => Self::Oxc(OxcVendorMode::UsedOnly),
            (false, true) => Self::Oxc(OxcVendorMode::BundleOnly),
            (true, true) => Self::Oxc(OxcVendorMode::UsedAndBundle),
        }
    }
}

struct PendingOxcVendor {
    sources: VendorInputs,
    mode: OxcVendorMode,
}

impl CacheKeys for PendingOxcVendor {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.sources.project_packages.pins.iter().map(|(_, pin)| pin.integrity.clone()).collect()
    }
}

struct VendorLibraries {
    request: VendorRequest,
    outputs: BTreeMap<PackageName, (PathBuf, CodegenSettings)>,
    pins: Pins,
}

impl Paths for VendorLibraries {
    fn paths(&self) -> Vec<PathBuf> {
        self.outputs.values().map(|(dir, _)| dir.join("package.json")).collect()
    }
}

fn prepare_vendor(read: Read<VendorLibraries>) -> ReadyOxcVendor {
    let (VendorLibraries { request, outputs, pins }, files) = read.into_parts();
    let jobs = outputs
        .into_iter()
        .zip(files)
        .filter_map(|((name, (dir, settings)), file)| {
            // Packages without a manifest still contribute their browser entry points.
            let json = parse_package_json(&file).ok()?;
            let custom_elements = json.get("customElements")?.as_str()?.to_owned();
            Some(GenerationJob {
                name: name.to_string(),
                dir,
                custom_elements,
                settings,
                pins: pins.clone(),
            })
        })
        .collect();
    ReadyOxcVendor(VendorRequest { jobs, ..request })
}

struct ReadyOxcVendor(VendorRequest);

impl VendorPlans for ReadyOxcVendor {
    fn vendor_request(&self) -> Option<VendorRequest> {
        Some(self.0.clone())
    }
}

fn plan_vendor_oxc<S: Stage<Settled = S> + Settled>(
    plan: Plan<'_, PendingOxcVendor, S>,
) -> Plan<'_, Report> {
    plan.cached()
        .try_map(|cached| -> Result<VendorLibraries, Error> {
            let (pending, found) = cached.into_parts();
            let VendorInputs { project_packages: project, out } = pending.sources;
            let (config, manifest) = match project.source {
                PackageSource::Config(path) => (path, None),
                PackageSource::Manifest(path) => (PathBuf::from("sofi.toml"), Some(path)),
            };
            let packages = collect_cached_packages(&project.pins, found)?;
            let outputs = vendor_outputs(&config, project.dependencies, &packages);
            let url_prefix = generate::url_prefix(project.vendor.as_ref());
            let scan = project.vendor.map(|v| v.scan).unwrap_or_default();
            let (used, bundle) = match pending.mode {
                OxcVendorMode::UsedOnly => (true, false),
                OxcVendorMode::BundleOnly => (false, true),
                OxcVendorMode::UsedAndBundle => (true, true),
            };
            let request = VendorRequest {
                config,
                manifest,
                dir: out,
                url_prefix,
                used,
                bundle,
                check: false,
                jobs: Vec::new(),
                libraries: project.libraries,
                packages,
                assets: project.assets,
                asset_order: project.dependency_order,
                scan,
                bundles: project.bundles,
            };
            Ok(VendorLibraries { request, outputs, pins: project.pins })
        })
        .read()
        .map(prepare_vendor)
        .vendor()
        .map(|vendored| {
            let (ReadyOxcVendor(req), response) = vendored.into_parts();
            outcome_report(Some(&req.dir), response)
        })
        .report()
}

fn vendor_outputs(
    config: &Path,
    dependencies: BTreeMap<PackageName, Dependency>,
    packages: &[(PackageId, PathBuf)],
) -> BTreeMap<PackageName, (PathBuf, CodegenSettings)> {
    let root = config.parent().unwrap_or_else(|| Path::new(""));
    let cached: BTreeMap<_, _> = packages.iter().map(|(id, path)| (&id.name, path)).collect();
    dependencies
        .into_iter()
        .filter_map(|(name, dependency)| {
            let LibraryGeneration { source, settings } = dependency.into_generation()?;
            let dir = match source {
                Source::Path(path) => root.join(path),
                Source::Registry(_) => (*cached.get(&name)?).clone(),
            };
            let settings = resolve_paths(root, settings);
            Some((name, (dir, settings)))
        })
        .collect()
}

pub(in crate::command) fn collect_cached_packages(
    pins: &Pins,
    found: Vec<InCache>,
) -> Result<Vec<(PackageId, PathBuf)>, Error> {
    pins.iter()
        .zip(found)
        .map(|(pin, cache_entry)| {
            let id = PackageId::from(pin);
            match cache_entry {
                InCache::Dir(path) => Ok((id, path)),
                InCache::Absent => Err(file::Error::Uncached(id).into()),
                InCache::NoCache => Err(Error::NoCache),
            }
        })
        .collect()
}

pub(in crate::command) fn outcome_report(
    vendor_dir: Option<&Path>,
    response: Option<Result<VendorOutcome, Vec<String>>>,
) -> Report {
    let Some(result) = response else {
        return Report::default();
    };
    let outcome = match result {
        Ok(outcome) => outcome,
        Err(lines) => {
            return Report { stderr: lines, status: ExitStatus::Error, ..Report::default() };
        }
    };
    if !outcome.drift.is_empty() {
        let lines =
            outcome.drift.iter().map(|path| format!("drift in {}", path.display())).collect();
        return Report {
            lines: outcome.lines,
            stderr: lines,
            status: ExitStatus::Failure,
            ..Report::default()
        };
    }
    let guard_root = vendor_dir.map(Path::to_path_buf);
    let changes =
        outcome.writes.into_iter().fold(FileChanges::new(), |changes, write| match write.source {
            VendorWriteSource::Copy(from) => changes.with_copy(
                CopyPair { from, to: write.destination },
                guard_root.clone(),
                Some(VENDORED_FILE_MODE),
            ),
            VendorWriteSource::Bytes(bytes) => {
                changes.with_generated_write(write.destination, bytes, guard_root.clone())
            }
        });
    let changes = match guard_root {
        Some(root) => outcome
            .removals
            .into_iter()
            .fold(changes, |changes, remove| changes.with_generated_remove(remove, root.clone())),
        None => changes,
    };
    Report { changes, lines: outcome.lines, ..Report::default() }
}

/// Plans file copies under `out` from the config entries or manifest dependencies.
fn plan_vendor<S: Stage<Settled = S> + Settled>(
    sources: Plan<'_, VendorInputs, S>,
) -> Plan<'_, Report> {
    sources
        .cached()
        .map(VendorInputs::package_directories)
        .read()
        .try_map(select_packages)
        .list()
        .try_map(planned_copies)
        .check_copies()
        .map(CopyPlan::report_changes)
        .report()
}

/// The packages and libraries to vendor, and where to.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct VendorInputs {
    project_packages: fetch::ProjectPackages,
    out: PathBuf,
}

impl CacheKeys for VendorInputs {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.releases().map(|(_, pin)| pin.integrity.clone()).collect()
    }
}

/// Where a folder to vendor comes from before its `package.json` is read.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FolderOrigin {
    /// A local path library folder.
    Library(PathBuf),
    /// A pinned package directory in the cache.
    Cached(PackageId, PathBuf),
}

impl FolderOrigin {
    fn root(&self) -> &Path {
        match self {
            Self::Library(root) | Self::Cached(_, root) => root,
        }
    }
}

/// The folder of a package that is in the cache, or an error when absent.
fn cached_folder((id, found): (PackageId, InCache)) -> Result<FolderOrigin, (PackageName, Error)> {
    match found {
        InCache::Dir(path) => Ok(FolderOrigin::Cached(id, path)),
        InCache::Absent => Err((id.name.clone(), file::Error::Uncached(id).into())),
        InCache::NoCache => Err((id.name, Error::NoCache)),
    }
}

/// Available package folders and pins whose cache entries are missing.
#[derive(Debug)]
struct PackageDirectories {
    folders: Vec<FolderOrigin>,
    unavailable: Vec<(PackageName, Error)>,
    pinned_packages: Vec<PackageId>,
    assets: Assets,
    bundles: Bundles,
    out: PathBuf,
    mode: PackageSource,
}

impl VendorInputs {
    fn resolve(
        project_packages: fetch::ProjectPackages,
        out: Option<PathBuf>,
    ) -> Result<Self, Error> {
        let configured = project_packages.config_dir().zip(project_packages.vendor.as_ref());
        let out = out
            .or_else(|| configured.map(|(dir, vendor)| dir.join(&vendor.dir)))
            .ok_or(Error::MissingDir)?;
        Ok(Self { project_packages, out })
    }

    fn releases(&self) -> impl Iterator<Item = (&PackageName, &Pin)> {
        let bundles = &self.project_packages.bundles;
        let only_bundles = !bundles.files.is_empty() && bundles.files.len() == bundles.roots.len();
        self.project_packages
            .pins
            .iter()
            .filter(move |(name, _)| !only_bundles || bundles.files.contains_key(*name))
    }

    fn package_directories(cached: Cached<Self>) -> PackageDirectories {
        let (sources, found) = cached.into_parts();
        let ids = sources.releases().map(PackageId::from);
        let (available, unavailable): (Vec<_>, Vec<_>) =
            ids.zip(found).map(cached_folder).partition(Result::is_ok);
        let Self { project_packages, out } = sources;
        let libraries = project_packages.libraries.into_iter().map(FolderOrigin::Library);
        PackageDirectories {
            folders: libraries.chain(available.into_iter().filter_map(Result::ok)).collect(),
            unavailable: unavailable.into_iter().filter_map(Result::err).collect(),
            pinned_packages: project_packages.pins.iter().map(PackageId::from).collect(),
            assets: project_packages.assets,
            bundles: project_packages.bundles,
            out,
            mode: project_packages.source,
        }
    }
}

impl Paths for PackageDirectories {
    fn paths(&self) -> Vec<PathBuf> {
        self.folders.iter().map(|origin| origin.root().join("package.json")).collect()
    }
}

/// Whether a vendored package comes from the npm cache or a local library directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackageKind {
    Cached,
    Library,
}

/// Metadata parsed once from a package's `package.json`.
#[derive(Debug)]
enum PackageMetadata {
    Valid { browser: Box<PackageJson>, required_dependencies: BTreeSet<PackageName> },
    Invalid { path: PathBuf, source: Option<serde_json::Error> },
}

impl PackageMetadata {
    fn browser(&self) -> Option<&PackageJson> {
        match self {
            Self::Valid { browser, .. } => Some(browser.as_ref()),
            Self::Invalid { .. } => None,
        }
    }
}

/// A package or local library with a validated `name@version` destination identity.
#[derive(Debug)]
struct IdentifiedPackage {
    kind: PackageKind,
    id: PackageId,
    root: PathBuf,
    metadata: PackageMetadata,
}

/// One resolved package or library directory to process during vendoring.
#[derive(Debug)]
enum VendorSource {
    /// A cached package or named path library with a `name@version` output folder.
    Identified(IdentifiedPackage),
    /// A path library without both `name` and `version`; emits a zero-file summary group.
    UnnamedLibrary { name: Option<PackageName>, root: PathBuf, metadata: PackageMetadata },
}

impl VendorSource {
    fn name(&self) -> Option<&PackageName> {
        match self {
            Self::Identified(pkg) => Some(&pkg.id.name),
            Self::UnnamedLibrary { name, .. } => name.as_ref(),
        }
    }

    fn identified(&self) -> Option<&IdentifiedPackage> {
        match self {
            Self::Identified(pkg) => Some(pkg),
            Self::UnnamedLibrary { .. } => None,
        }
    }

    fn root(&self) -> &Path {
        match self {
            Self::Identified(pkg) => &pkg.root,
            Self::UnnamedLibrary { root, .. } => root,
        }
    }

    fn metadata_mut(&mut self) -> &mut PackageMetadata {
        match self {
            Self::Identified(pkg) => &mut pkg.metadata,
            Self::UnnamedLibrary { metadata, .. } => metadata,
        }
    }
}

fn read_vendor_package(origin: FolderOrigin, metadata_file: &File) -> Result<VendorSource, Error> {
    let parsed = parse_package_json(metadata_file);
    let library_identity = match (&origin, &parsed) {
        (FolderOrigin::Library(root), Ok(json)) => (
            library_id(Some(json), root)?,
            json.get("name").and_then(serde_json::Value::as_str).and_then(|raw| raw.parse().ok()),
        ),
        (FolderOrigin::Library(_), Err(_)) | (FolderOrigin::Cached(..), _) => (None, None),
    };
    let metadata = match parsed {
        Ok(json) => {
            let required_dependencies = registry::required_dependencies(&json)
                .into_keys()
                .filter_map(|dep| dep.parse::<PackageName>().ok())
                .collect();
            let browser = Box::new(browser_package_json(json));
            PackageMetadata::Valid { browser, required_dependencies }
        }
        Err((path, source)) => PackageMetadata::Invalid { path, source },
    };
    Ok(match origin {
        FolderOrigin::Cached(id, root) => VendorSource::Identified(IdentifiedPackage {
            kind: PackageKind::Cached,
            id,
            root,
            metadata,
        }),
        FolderOrigin::Library(root) => match library_identity {
            (Some(id), _) => VendorSource::Identified(IdentifiedPackage {
                kind: PackageKind::Library,
                id,
                root,
                metadata,
            }),
            (None, name) => VendorSource::UnnamedLibrary { name, root, metadata },
        },
    })
}

fn browser_package_json(value: serde_json::Value) -> PackageJson {
    match value {
        serde_json::Value::Object(mut obj) => {
            let module = obj.get("module").and_then(serde_json::Value::as_str).map(str::to_owned);
            let main = obj.get("main").and_then(serde_json::Value::as_str).map(str::to_owned);
            let exports = obj.remove("exports");
            PackageJson { exports, module, main, ..PackageJson::default() }
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_)
        | serde_json::Value::Array(_) => PackageJson::default(),
    }
}

fn dependencies(
    package: &mut VendorSource,
    from: &PackageName,
    bundles: &Bundles,
) -> Result<BTreeSet<PackageName>, Error> {
    let dependencies = match package.metadata_mut() {
        PackageMetadata::Valid { required_dependencies, .. } => required_dependencies.clone(),
        PackageMetadata::Invalid { path, source } => {
            return Err(Error::DependencyMetadata { path: path.clone(), source: source.take() });
        }
    };
    if let Some(bundle) = dependencies.iter().find(|name| bundles.files.contains_key(*name)) {
        return Err(Error::BundleRequired { from: from.clone(), bundle: bundle.clone() });
    }
    Ok(dependencies)
}

fn schedule_fresh_dependencies(
    deps: &BTreeSet<PackageName>,
    seen: &mut BTreeSet<PackageName>,
    pending: &mut BTreeSet<PackageName>,
) {
    let mut fresh = deps.difference(seen).cloned().collect(); // mut: drained into the work list.
    seen.append(&mut BTreeSet::clone(&fresh));
    pending.append(&mut fresh);
}

fn visit_required(
    ordinary: &mut BTreeMap<PackageName, &mut VendorSource>,
    bundles: &Bundles,
    seen: &mut BTreeSet<PackageName>,
    pending: &mut BTreeSet<PackageName>,
) -> Option<Result<(), Error>> {
    let name = pending.pop_first()?;
    let result =
        ordinary.get_mut(&name).map(|package| dependencies(package, &name, bundles)).transpose();
    if let Ok(Some(deps)) = &result {
        schedule_fresh_dependencies(deps, seen, pending);
    }
    Some(result.map(drop))
}

/// Ordinary roots need their transitive modules. A standalone bundle needs only itself.
fn required_packages(
    packages: &mut [VendorSource],
    bundles: &Bundles,
) -> Result<BTreeSet<PackageName>, Error> {
    let mut ordinary: BTreeMap<_, _> = packages
        .iter_mut()
        .filter_map(|p| Some((p.name()?.clone(), p)))
        .filter(|(name, _)| !bundles.files.contains_key(name))
        .collect();
    let mut seen = bundles.roots.clone(); // mut: accumulates already scheduled names, including cycles.
    let mut pending = seen.clone(); // mut: drives the work list until every reachable name is visited.
    core::iter::from_fn(|| visit_required(&mut ordinary, bundles, &mut seen, &mut pending))
        .collect::<Result<(), Error>>()?;
    Ok(seen)
}

#[derive(Debug)]
struct VendorSelection {
    packages: Vec<VendorSource>,
    assets: Assets,
    destinations: BTreeMap<PathBuf, Vec<PathBuf>>,
    out: PathBuf,
    mode: PackageSource,
}

fn select_packages(read: Read<PackageDirectories>) -> Result<VendorSelection, Error> {
    let (
        PackageDirectories { folders, unavailable, pinned_packages, assets, bundles, out, mode },
        metadata_files,
    ) = read.into_parts();
    let mut packages = folders
        .into_iter()
        .zip(metadata_files)
        .map(|(folder, json)| read_vendor_package(folder, &json))
        .collect::<Result<Vec<_>, _>>()?;
    let has_bundles = !bundles.files.is_empty();
    let reachable_packages =
        if has_bundles { required_packages(&mut packages, &bundles)? } else { BTreeSet::new() };
    let is_required = |name: &PackageName| !has_bundles || reachable_packages.contains(name);
    if let Some((_, error)) = unavailable.into_iter().find(|(name, _)| is_required(name)) {
        return Err(error);
    }
    if let Some(name) = bundles.files.keys().find(|name| {
        !packages.iter().any(|p| p.identified().is_some_and(|id| id.id.name == **name))
    }) {
        return Err(Error::BundlePackage(name.clone()));
    }
    let packages: Vec<_> =
        packages.into_iter().filter(|p| p.name().is_none_or(&is_required)).collect();
    let bundled = packages.iter().filter_map(|source| {
        let pkg = source.identified()?;
        let bundle = bundles.files.get(&pkg.id.name)?;
        let paths: BTreeSet<PathBuf> = core::iter::once(bundle)
            .chain(assets.get(&pkg.id.name).into_iter().flatten())
            .map(|file| file.as_path().to_owned())
            .collect();
        Some((out.join(pkg.id.to_string()), paths.into_iter().collect()))
    });
    let unused = pinned_packages
        .into_iter()
        .filter(|id| !is_required(&id.name))
        .map(|id| (out.join(id.to_string()), Vec::new()));
    let destinations = bundled.chain(unused).collect();
    Ok(VendorSelection { packages, assets, destinations, out, mode })
}

fn source_dir(selection: &VendorSelection, package: &VendorSource) -> Dir {
    let paths = package
        .identified()
        .and_then(|pkg| selection.destinations.get(&selection.out.join(pkg.id.to_string())));
    Dir::VendorSource {
        root: package.root().to_owned(),
        out: selection.out.clone(),
        files: paths.cloned(),
    }
}

fn destination_dir(selection: &VendorSelection, root: &Path) -> Dir {
    Dir::VendorDestination { root: root.to_owned(), out: selection.out.clone() }
}

impl Dirs for VendorSelection {
    fn dirs(&self) -> Vec<Dir> {
        self.packages
            .iter()
            .map(|package| source_dir(self, package))
            .chain(self.destinations.keys().map(|dest| destination_dir(self, dest)))
            .collect()
    }
}

fn parse_package_json(
    file: &File,
) -> Result<serde_json::Value, (PathBuf, Option<serde_json::Error>)> {
    match file {
        File::Found { bytes, path, .. } => {
            serde_json::from_slice(bytes).map_err(|source| (path.clone(), Some(source)))
        }
        File::Missing { path } => Err((path.clone(), None)),
    }
}

/// The `name@version` a library is vendored under, from its package.json;
/// none when it has no name and version. Both become a path, so a name or a
/// version that is not one is an error.
fn library_id(json: Option<&serde_json::Value>, root: &Path) -> Result<Option<PackageId>, Error> {
    let field = |key| json.and_then(|json| json.get(key)?.as_str());
    let (Some(name), Some(version)) = (field("name"), field("version")) else {
        return Ok(None);
    };
    let name = name
        .parse::<PackageName>()
        .map_err(|source| Error::Library { path: root.to_owned(), source })?;
    // The semver error says only that it failed, which the head already says.
    let version = Version::parse(version).map_err(|_| Error::NotAVersion {
        path: root.join("package.json"),
        text: version.to_owned(),
    })?;
    Ok(Some(PackageId { name, version }))
}

#[cfg(test)]
fn library_label(json: Option<&serde_json::Value>, root: &Path) -> Result<Option<String>, Error> {
    library_id(json, root).map(|id| id.map(|id| id.to_string()))
}

/// The files to copy of one source, and what is said of them.
#[derive(Debug)]
struct CopyGroup {
    label: String,
    pairs: Vec<(PathBuf, PathBuf)>,
}

fn bundle_group(
    pkg: &IdentifiedPackage,
    to: &Path,
    expected: &[PathBuf],
    files: &[PathBuf],
) -> Result<CopyGroup, Error> {
    if let Some(path) = expected.iter().find(|path| !files.contains(path)) {
        return Err(Error::MissingBundle { name: pkg.id.name.clone(), path: path.clone() });
    }
    let pairs = expected.iter().map(|path| (pkg.root.join(path), to.join(path))).collect();
    Ok(CopyGroup { label: pkg.id.to_string(), pairs })
}

fn group(
    package: &VendorSource,
    files: &[PathBuf],
    selection: &VendorSelection,
) -> Result<Option<CopyGroup>, Error> {
    let VendorSource::Identified(pkg) = package else {
        return Ok(Some(CopyGroup {
            label: package.root().display().to_string(),
            pairs: Vec::new(),
        }));
    };
    let label = pkg.id.to_string();
    let to = selection.out.join(&label);
    if let Some(expected) = selection.destinations.get(&to) {
        return bundle_group(pkg, &to, expected, files).map(Some);
    }
    let listed = selection.assets.get(&pkg.id.name).map(Vec::as_slice).unwrap_or_default();
    let ordinary = || files.iter().filter(|file| ordinary_package_file(file));
    if let Some(asset) =
        listed.iter().find(|asset| !ordinary().any(|p| paths::inside(p, asset.as_path())))
    {
        return Err(Error::NoAsset { name: pkg.id.name.clone(), path: asset.as_path().to_owned() });
    }
    let asset_paths: Vec<PathBuf> =
        listed.iter().map(|asset| asset.as_path().to_path_buf()).collect();
    let fallback = PackageJson::default();
    let browser = pkg.metadata.browser().unwrap_or(&fallback);
    let plan = shipped_browser_plan(browser, files, &asset_paths);
    if pkg.kind == PackageKind::Cached && plan.shipped_files.is_empty() {
        return Ok(None);
    }
    let pairs = plan
        .shipped_files
        .iter()
        .map(|target| (target.join_under(&pkg.root), target.join_under(&to)))
        .collect();
    Ok(Some(CopyGroup { label, pairs }))
}

/// A file to copy, and the group that says how many of its kind were written.
#[derive(Debug, PartialEq, Eq)]
struct CopyPaths {
    group: GroupKey,
    from: PathBuf,
    to: PathBuf,
}

/// Each file to copy, from where it is to its target, and what is said of
/// each group of them, and the count of packages left out.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct CopyPlan {
    group_entries: Vec<(GroupKey, String)>,
    pairs: BTreeMap<DestinationKey, CopyPaths>,
    skipped: usize,
    out: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum DestinationKey {
    Folded(CaseFoldedPath),
    Raw(PathBuf),
}

impl DestinationKey {
    fn of(path: &Path) -> Self {
        CaseFoldedPath::from_path(path)
            .map(Self::Folded)
            .unwrap_or_else(|| Self::Raw(path.to_owned()))
    }
}

fn verified_destinations<T: Eq>(
    pairs: impl IntoIterator<Item = T>,
    destination: impl Fn(&T) -> &Path,
) -> Result<BTreeMap<DestinationKey, T>, Error> {
    pairs
        .into_iter()
        .try_fold(BTreeMap::new(), |seen, pair| record_destination(seen, pair, &destination))
}

fn record_destination<T: Eq>(
    mut seen: BTreeMap<DestinationKey, T>,
    pair: T,
    destination: impl Fn(&T) -> &Path,
) -> Result<BTreeMap<DestinationKey, T>, Error> {
    let to = destination(&pair);
    match seen.entry(DestinationKey::of(to)) {
        Entry::Vacant(slot) => {
            slot.insert(pair);
            Ok(seen)
        }
        Entry::Occupied(slot) if slot.get() == &pair => Ok(seen),
        Entry::Occupied(slot) => Err(Error::CaseCollision {
            first: destination(slot.get()).to_owned(),
            second: to.to_owned(),
        }),
    }
}

impl CopyPair {
    /// Coalesces identical vendor copies selected both as modules and as assets.
    ///
    /// # Errors
    ///
    /// Returns [`crate::command::VendorError::CaseCollision`] when distinct copies
    /// share a destination on a case-insensitive filesystem.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_core::file::CopyPair;
    /// let pair = CopyPair { from: "kit/ui.js".into(), to: "vendor/kit/ui.js".into() };
    /// let copies = CopyPair::vendor_copies([pair.clone(), pair.clone()])?;
    /// assert_eq!(copies, [pair]);
    /// # Ok::<(), sofi_core::command::VendorError>(())
    /// ```
    pub fn vendor_copies(pairs: impl IntoIterator<Item = Self>) -> Result<Vec<Self>, Error> {
        Ok(verified_destinations(pairs, |pair| &pair.to)?.into_values().collect())
    }
}

/// The files to copy. A manifest given as a flag names one group of
/// everything; the config file names one group for each library and pin.
fn planned_copies(listed: Listed<VendorSelection>) -> Result<CopyPlan, Error> {
    let (selection, dirs) = listed.into_parts();
    let listings: BTreeMap<Dir, (PathBuf, Vec<PathBuf>)> =
        dirs.into_iter().map(|(dir, root, files)| (dir, (root, files))).collect();
    if let Some(path) = selection.destinations.iter().find_map(|(dest, expected)| {
        let (root, files) = listings.get(&destination_dir(&selection, dest))?;
        files.iter().find(|path| !expected.contains(path)).map(|path| root.join(path))
    }) {
        return Err(Error::Stale { path });
    }
    let planned = selection
        .packages
        .iter()
        .map(|package| {
            let dir = source_dir(&selection, package);
            let files = listings.get(&dir).map(|(_, files)| files.as_slice()).unwrap_or_default();
            group(package, files, &selection)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let VendorSelection { mode, out, .. } = selection;
    let skipped = planned.iter().filter(|group| group.is_none()).count();
    let groups: Vec<CopyGroup> = planned.into_iter().flatten().collect();
    let group_entries = match &mode {
        PackageSource::Manifest(manifest) => {
            vec![(GroupKey::Manifest, manifest.display().to_string())]
        }
        PackageSource::Config(_) => groups
            .iter()
            .map(|group| (GroupKey::Package(group.label.clone()), group.label.clone()))
            .collect(),
    };
    let copies = groups.into_iter().flat_map(|group| {
        let group_key = match &mode {
            PackageSource::Manifest(_) => GroupKey::Manifest,
            PackageSource::Config(_) => GroupKey::Package(group.label),
        };
        group.pairs.into_iter().map(move |(from, to)| CopyPaths {
            group: group_key.clone(),
            from,
            to,
        })
    });
    let pairs = verified_destinations(copies, |pair| &pair.to)?;
    Ok(CopyPlan { group_entries, pairs, skipped, out })
}

/// Each `(source, destination)` pair compared without loading contents into memory.
impl CopyPairs for CopyPlan {
    fn pairs(&self) -> Vec<CopyPair> {
        self.pairs
            .values()
            .map(|pair| CopyPair { from: pair.from.clone(), to: pair.to.clone() })
            .collect()
    }
}

/// A file to copy into `to` from `from` with optional sanitized Unix `mode`.
struct PlannedCopy {
    group: GroupKey,
    from: PathBuf,
    to: PathBuf,
    mode: Option<u32>,
}

fn planned_copy(pair: CopyPaths, status: CopyStatus) -> Option<PlannedCopy> {
    match status {
        CopyStatus::Unchanged => None,
        CopyStatus::Copy { source_mode } => {
            // Never the write bits of group and others, nor setuid, setgid or sticky.
            let mode = source_mode.map(|mode| mode & 0o755);
            Some(PlannedCopy { group: pair.group, from: pair.from, to: pair.to, mode })
        }
    }
}

fn count_by_group(file_copies: &[PlannedCopy]) -> BTreeMap<&GroupKey, usize> {
    file_copies.iter().fold(BTreeMap::new(), |mut counts, copy| {
        *counts.entry(&copy.group).or_insert(0) += 1;
        counts
    })
}

fn group_summary(
    key: &GroupKey,
    label: &str,
    counts: &BTreeMap<&GroupKey, usize>,
    out: &Path,
) -> String {
    let count = counts.get(key).copied().unwrap_or(0);
    format!("{label}: {count} files written to {}", out.display())
}

fn add_copy_change(changes: FileChanges, out: &Path, copy: PlannedCopy) -> FileChanges {
    changes.with_copy(CopyPair { from: copy.from, to: copy.to }, Some(out.to_path_buf()), copy.mode)
}

impl CopyPlan {
    /// Each file whose destination differs, planned as a copy with its sanitized mode,
    /// and a summary line per group.
    fn report_changes(checked: CheckedCopies<Self>) -> Report {
        let (plan, statuses) = checked.into_parts();
        let Self { group_entries, pairs, skipped, out } = plan;
        let file_copies: Vec<PlannedCopy> = pairs
            .into_values()
            .zip(statuses)
            .filter_map(|(pair, status)| planned_copy(pair, status))
            .collect();
        let counts = count_by_group(&file_copies);
        let group_summaries =
            group_entries.iter().map(|(key, label)| group_summary(key, label, &counts, &out));
        let plural = "s".repeat(usize::from(skipped != 1));
        let skipped_summary =
            (skipped > 0).then(|| format!("skipped {skipped} type-only package{plural}"));
        let lines = group_summaries.chain(skipped_summary).collect();
        let changes = file_copies
            .into_iter()
            .fold(FileChanges::new(), |changes, copy| add_copy_change(changes, &out, copy));
        Report { changes, lines, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};

    use rstest::{fixture, rstest};
    use sofi_types::{
        integrity::Integrity,
        package_json::{PackageJson, shipped_browser_plan},
        package_name::{PackageId, PackageName},
        range::Version,
        registry_url::RegistryUrl,
    };

    use crate::{
        cli::{Round, pending_requests, round_error, round_report, run, sofi_toml_only},
        command::vendor::{
            FolderOrigin, Vendor, library_label, parse_package_json, read_vendor_package,
            required_packages,
        },
        config::Bundles,
        event::Verbosity,
        exchange::{InCache, Request, Requests, Responses},
        file::{self, CopyPair, CopyStatus, Dir, File},
        npmrc::{Registry, Tokens},
        report::{FileOp, Report},
        secret::Text,
    };

    const CONFIG: &str = "[dependencies]\n\n[pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
    const ASSET_CONFIG: &str = "[dependencies]\nkit = { version = \"^1\", assets = [\"dist/assets\"] }\n\n[pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
    const CACHED: &str = "cache/kit@1.0.0";

    #[fixture]
    fn default_vendor() -> Vendor {
        Vendor {
            dir: Some("static".into()),
            manifest: None,
            config: "sofi.toml".into(),
            used: false,
            bundle: false,
            cache: None,
        }
    }

    #[fixture]
    fn kit_cache_key() -> Integrity {
        "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
            .parse()
            .unwrap()
    }

    fn found(path: &str, text: &str, mode: Option<u32>) -> (PathBuf, Result<File, file::Error>) {
        (path.into(), Ok(File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode }))
    }

    fn copy_pair(
        from: &str,
        to: &str,
        status: CopyStatus,
    ) -> (CopyPair, Result<CopyStatus, file::Error>) {
        (CopyPair { from: from.into(), to: to.into() }, Ok(status))
    }

    fn source(root: &str, files: Option<Vec<PathBuf>>) -> Dir {
        Dir::VendorSource { root: root.into(), out: "static".into(), files }
    }

    /// The answers of a run whose pinned `kit` is in the cache with these files.
    fn responses_with(
        config: &str,
        package_json: &str,
        files: &[&str],
        copy_checks: &[(&str, &str, CopyStatus)],
    ) -> Responses {
        let listed = (CACHED.into(), files.iter().map(PathBuf::from).collect());
        let checks = copy_checks.iter().map(|&(from, to, status)| copy_pair(from, to, status));
        Responses {
            read: sofi_toml_only([
                found("sofi.toml", config, None),
                found("cache/kit@1.0.0/package.json", package_json, None),
            ]),
            copy_check: checks.collect(),
            cached: [(kit_cache_key(), InCache::Dir(CACHED.into()))].into_iter().collect(),
            list: [(source(CACHED, None), Ok(listed))].into_iter().collect(),
            ..Responses::default()
        }
    }

    fn vendor_report_snapshot(report: &Report) -> String {
        let ops = report
            .changes
            .ops()
            .iter()
            .map(|(path, op)| format!("{path:?} => {op:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n---\n{ops}", report.lines.join("\n"))
    }

    fn report_change_count<E: core::fmt::Display>(
        result: Result<Report, E>,
    ) -> Result<usize, String> {
        result.map(|report| report.changes.len()).map_err(|err| err.to_string())
    }

    fn done_changes(round: Round) -> Option<Result<usize, String>> {
        match round {
            Round::Done { result, .. } => Some(report_change_count(result)),
            Round::Requests { .. } => None,
        }
    }

    #[rstest]
    #[case::fresh(Vec::new(), CopyStatus::Copy { source_mode: Some(0o755) }, Ok(1))]
    #[case::already_vendored(vec!["dist/kit.min.js".into()], CopyStatus::Unchanged, Ok(0))]
    #[case::stale(
        vec!["kit.js".into()],
        CopyStatus::Copy { source_mode: Some(0o755) },
        Err("unexpected existing vendor file static/kit@1.0.0/kit.js")
    )]
    fn bundle_vendoring_checks_the_destination_before_writing(
        default_vendor: Vendor,
        #[case] existing: Vec<PathBuf>,
        #[case] status: CopyStatus,
        #[case] expected: Result<usize, &str>,
    ) {
        let package = PathBuf::from("static/kit@1.0.0");
        let config = CONFIG.replace(
            "[dependencies]",
            "[dependencies]\nkit = { version = \"^1\", loader = \"bundle\", bundle = \"dist/kit.min.js\" }",
        );
        let relative = PathBuf::from("dist/kit.min.js");
        let base = responses_with(
            &config,
            "{}",
            &["dist/kit.min.js", "kit.js", "dist/kit.min.js.map"],
            &[("cache/kit@1.0.0/dist/kit.min.js", "static/kit@1.0.0/dist/kit.min.js", status)],
        );
        let answers = Responses {
            list: base
                .list
                .into_iter()
                .chain([
                    (
                        source(CACHED, Some(vec![relative.clone()])),
                        Ok((CACHED.into(), vec![relative])),
                    ),
                    (
                        Dir::VendorDestination { root: package.clone(), out: "static".into() },
                        Ok((package, existing)),
                    ),
                ])
                .collect(),
            ..base
        };
        assert_eq!(
            done_changes(run(default_vendor, &answers, Verbosity::Normal)),
            Some(expected.map_err(str::to_owned))
        );
    }

    #[test]
    fn mixed_bundle_vendoring_keeps_the_json_error_from_a_required_package() {
        let name = "kit".parse::<PackageName>().unwrap();
        let package = read_vendor_package(
            FolderOrigin::Cached(
                PackageId { name: name.clone(), version: Version::parse("1.0.0").unwrap() },
                CACHED.into(),
            ),
            &found("kit/package.json", "{", None).1.unwrap(),
        )
        .unwrap();
        let bundles = Bundles { roots: BTreeSet::from([name]), ..Bundles::default() };
        let error = required_packages(&mut [package], &bundles).unwrap_err();
        assert_eq!(crate::diagnostics::Diagnostic::code(&error).unwrap(), "SOFI0807");
        let source = core::error::Error::source(&error).unwrap();
        assert!(source.downcast_ref::<serde_json::Error>().unwrap().is_eof());
    }

    #[rstest]
    #[case::listed_assets(
        (
            ASSET_CONFIG,
            r#"{"main": "a.js"}"#,
            &["a.js", "dist/assets/icons/x.svg", "dist/assets/b.js", "other/y.svg"][..],
            &[
                ("cache/kit@1.0.0/a.js", "static/kit@1.0.0/a.js"),
                (
                    "cache/kit@1.0.0/dist/assets/icons/x.svg",
                    "static/kit@1.0.0/dist/assets/icons/x.svg",
                ),
                ("cache/kit@1.0.0/dist/assets/b.js", "static/kit@1.0.0/dist/assets/b.js"),
            ][..],
        ),
        "vendor_listed_assets"
    )]
    #[case::declarations_only(
        (CONFIG, r#"{"types": "index.d.ts"}"#, &["index.d.ts"][..], &[][..]),
        "vendor_declarations_only"
    )]
    #[case::subpath_without_entry(
        (
            CONFIG,
            r#"{"name": "kit", "version": "1.0.0"}"#,
            &["button/filled-button.js", "button/filled-button.d.ts"][..],
            &[(
                "cache/kit@1.0.0/button/filled-button.js",
                "static/kit@1.0.0/button/filled-button.js",
            )][..],
        ),
        "vendor_subpath_without_entry"
    )]
    fn vendor_copies_expected_files_and_summaries(
        default_vendor: Vendor,
        #[case] input: (&str, &str, &[&str], &[(&str, &str)]),
        #[case] snap: &str,
    ) {
        let (config, package_json, files, pairs) = input;
        let checks: Vec<_> = pairs
            .iter()
            .map(|&(from, to)| (from, to, CopyStatus::Copy { source_mode: Some(0o755) }))
            .collect();
        let answers = responses_with(config, package_json, files, &checks);
        let report = round_report(run(default_vendor, &answers, Verbosity::Normal)).unwrap();
        insta::assert_snapshot!(snap, vendor_report_snapshot(&report));
    }

    #[rstest]
    #[case::missing_asset(
        (ASSET_CONFIG, InCache::Dir(CACHED.into()), r#"{"main": "a.js"}"#, &["a.js", "other/y.svg"][..]),
        ("kit lists the asset dist/assets and the package has no such file", None)
    )]
    #[case::uncached_pin(
        (CONFIG, InCache::Absent, "{}", &[][..]),
        ("kit@1.0.0 is not in the cache", Some("run sofi fetch"))
    )]
    #[case::case_collision(
        (
            CONFIG,
            InCache::Dir(CACHED.into()),
            r#"{"main": "dist/Button.js"}"#,
            &["dist/Button.js", "dist/button.js"][..],
        ),
        (
            "vendored destinations static/kit@1.0.0/dist/Button.js and static/kit@1.0.0/dist/button.js collide on case-insensitive filesystems",
            Some("remove or rename one of the colliding files before vendoring"),
        )
    )]
    fn vendor_reports_errors_and_help(
        default_vendor: Vendor,
        #[case] input: (&str, InCache, &str, &[&str]),
        #[case] expected: (&str, Option<&str>),
    ) {
        let (config, cache, package_json, files) = input;
        let (message, help) = expected;
        let answers = Responses {
            cached: [(kit_cache_key(), cache)].into_iter().collect(),
            ..responses_with(config, package_json, files, &[])
        };
        let error = round_error(run(default_vendor, &answers, Verbosity::Normal)).unwrap();
        assert_eq!(error.to_string(), message);
        assert_eq!(
            crate::diagnostics::Diagnostic::help(&error).map(|h| h.to_string()).as_deref(),
            help
        );
    }

    #[rstest]
    fn served_files_that_differ_are_copied_with_their_mode(default_vendor: Vendor) {
        let answers = responses_with(
            CONFIG,
            r#"{"main": "a.js"}"#,
            &["a.js", "b.js", "a.d.ts", "README.md"],
            &[
                (
                    "cache/kit@1.0.0/a.js",
                    "static/kit@1.0.0/a.js",
                    CopyStatus::Copy { source_mode: Some(0o755) },
                ),
                ("cache/kit@1.0.0/b.js", "static/kit@1.0.0/b.js", CopyStatus::Unchanged),
            ],
        );

        let report = round_report(run(default_vendor, &answers, Verbosity::Normal)).unwrap();

        insta::assert_snapshot!(
            "vendor_differing_files_copied_with_mode",
            vendor_report_snapshot(&report)
        );
    }

    #[rstest]
    #[case::everyone_writes(0o777, 0o755)]
    #[case::group_writes(0o664, 0o644)]
    #[case::setuid(0o4750, 0o750)]
    fn a_copied_file_never_has_a_write_bit_of_group_or_others(
        default_vendor: Vendor,
        #[case] cached: u32,
        #[case] copied: u32,
    ) {
        let answers = responses_with(
            CONFIG,
            r#"{"main": "a.js"}"#,
            &["a.js"],
            &[(
                "cache/kit@1.0.0/a.js",
                "static/kit@1.0.0/a.js",
                CopyStatus::Copy { source_mode: Some(cached) },
            )],
        );

        let report = round_report(run(default_vendor, &answers, Verbosity::Normal)).unwrap();

        let expected = (
            PathBuf::from("static/kit@1.0.0/a.js"),
            FileOp::Copy {
                from: "cache/kit@1.0.0/a.js".into(),
                guard_root: Some("static".into()),
                mode: Some(copied),
            },
        );
        assert_eq!(report.changes.ops(), &BTreeMap::from([expected]));
    }

    fn kit_copy_request(name: &str) -> Request {
        Request::CopyCheck(CopyPair {
            from: format!("cache/kit@1.0.0/{name}").into(),
            to: format!("static/kit@1.0.0/{name}").into(),
        })
    }

    #[rstest]
    fn every_file_to_copy_and_its_target_is_asked_in_one_request(default_vendor: Vendor) {
        let answers = responses_with(CONFIG, r#"{"main": "a.js"}"#, &["a.js", "b.js"], &[]);

        let round = pending_requests(run(default_vendor, &answers, Verbosity::Normal));

        let asked: Requests = ["a.js", "b.js"].map(kit_copy_request).into_iter().collect();
        assert_eq!(round.map(|(requests, _)| requests), Some(asked));
    }

    #[rstest]
    #[case::version_not_one(
        r#"{"name": "ui", "version": "one"}"#,
        "one in ui/package.json is not a version",
        "SOFI0801"
    )]
    #[case::version_with_credentials(
        r#"{"name":"ui","version":"https://user:private@example.com/kit?token=private"}"#,
        "https://example.com/kit in ui/package.json is not a version",
        "SOFI0801"
    )]
    #[case::name_not_one(
        r#"{"name": "a/b/c", "version": "1.0.0"}"#,
        "cannot vendor the library at ui",
        "SOFI0250"
    )]
    fn a_library_that_is_not_one_is_not_vendored(
        #[case] text: &str,
        #[case] expected: &str,
        #[case] code: &str,
    ) {
        let json = found("ui/package.json", text, None).1.unwrap();

        let error =
            library_label(parse_package_json(&json).ok().as_ref(), Path::new("ui")).unwrap_err();

        assert_eq!(error.to_string(), expected);
        assert_eq!(crate::diagnostics::Diagnostic::code(&error).unwrap(), code);
    }

    #[test]
    fn a_library_without_name_and_version_has_no_label() {
        let json = found("ui/package.json", "{}", None).1.unwrap();

        assert_eq!(
            library_label(parse_package_json(&json).ok().as_ref(), Path::new("ui")).unwrap(),
            None
        );
    }

    fn kit_default_check(rel: &str) -> (String, String, CopyStatus) {
        (
            format!("cache/kit@1.0.0/{rel}"),
            format!("static/kit@1.0.0/{rel}"),
            CopyStatus::Copy { source_mode: Some(0o644) },
        )
    }

    #[rstest]
    fn zero_404_coherence_between_shipped_browser_plan_and_vendor_copy_set(default_vendor: Vendor) {
        let raw_package_json = r#"{
            "name": "kit",
            "version": "1.0.0",
            "exports": {
                ".": { "browser": "./dist/index.mjs" },
                "./button": "./dist/button.js",
                "./ui/*": "./dist/ui/*.js",
                "./cli": "./dist/cli",
                "./doc": "./docs/guide.js",
                "./spec": "./test/helper.js",
                "./dot": "./.secret.json"
            }
        }"#;
        let files = [
            "package.json",
            "dist/index.mjs",
            "dist/button.js",
            "dist/button.d.ts",
            "dist/ui/card.js",
            "dist/cli",
            "docs/guide.js",
            "test/helper.js",
            ".secret.json",
        ];
        let pkg: PackageJson = raw_package_json.parse().unwrap();
        let file_paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        let plan = shipped_browser_plan(&pkg, &file_paths, &[]);

        let checks: Vec<_> =
            ["package.json", "dist/index.mjs", "dist/button.js", "dist/ui/card.js", "dist/cli"]
                .into_iter()
                .map(kit_default_check)
                .collect();
        let check_refs: Vec<_> =
            checks.iter().map(|(from, to, status)| (from.as_str(), to.as_str(), *status)).collect();
        let answers = responses_with(CONFIG, raw_package_json, &files, &check_refs);
        let report = round_report(run(default_vendor, &answers, Verbosity::Normal)).unwrap();

        let missing: Vec<String> = plan
            .entry
            .iter()
            .chain(plan.subpath_exports.iter().map(|(_, target)| target))
            .map(|target| target.join_under(Path::new("static/kit@1.0.0")))
            .filter(|dest| report.changes.copied_from(dest).is_none())
            .map(|dest| dest.display().to_string())
            .collect();
        assert!(missing.is_empty(), "missing vendored targets: {missing:?}");
        assert_eq!(plan.entry.as_deref(), Some("dist/index.mjs"));
        insta::assert_snapshot!("vendor_browser_plan_copy_set", vendor_report_snapshot(&report));
    }

    #[rstest]
    fn single_manifest_mode_groups_all_writes_under_manifest_label(
        default_vendor: Vendor,
        kit_cache_key: Integrity,
    ) {
        let registry = Registry::new(RegistryUrl::npmjs(), Tokens::default());
        let kit_name: PackageName = "kit".parse().unwrap();
        let packument = serde_json::json!({
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": "https://registry.npmjs.org/kit/-/kit-1.0.0.tgz",
                        "integrity": kit_cache_key.to_string()
                    }
                }
            }
        })
        .to_string();
        let answers = Responses {
            read: [
                ("package.json".into(), Ok(File::Missing { path: "package.json".into() })),
                found(
                    "ui/package.json",
                    r#"{"name":"ui","version":"1.0.0","dependencies":{"kit":"^1.0.0"}}"#,
                    None,
                ),
                found("cache/kit@1.0.0/package.json", r#"{"main":"kit.js"}"#, None),
            ]
            .into_iter()
            .collect(),
            copy_check: [
                copy_pair(
                    "ui/index.js",
                    "static/ui@1.0.0/index.js",
                    CopyStatus::Copy { source_mode: Some(0o644) },
                ),
                copy_pair(
                    "cache/kit@1.0.0/kit.js",
                    "static/kit@1.0.0/kit.js",
                    CopyStatus::Copy { source_mode: Some(0o644) },
                ),
            ]
            .into_iter()
            .collect(),
            npmrc: [("ui".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument: [((kit_name, registry), Ok(packument.as_str().into()))]
                .into_iter()
                .collect(),
            cached: [(kit_cache_key, InCache::Dir(CACHED.into()))].into_iter().collect(),
            list: [
                (source("ui", None), Ok(("ui".into(), vec!["index.js".into()]))),
                (source(CACHED, None), Ok((CACHED.into(), vec!["kit.js".into()]))),
            ]
            .into_iter()
            .collect(),
            ..Responses::default()
        };
        let command = Vendor { manifest: Some("ui/custom-elements.json".into()), ..default_vendor };

        let report = round_report(run(command, &answers, Verbosity::Normal)).unwrap();

        assert_eq!(report.changes.len(), 2);
        assert_eq!(report.lines, vec!["ui/custom-elements.json: 2 files written to static"]);
    }

    #[rstest]
    #[case::cli_used_merges_config_bundle(true, false, "bundle")]
    #[case::cli_bundle_merges_config_used(false, true, "used")]
    fn vendor_merges_cli_and_config_oxc_modes_into_request(
        default_vendor: Vendor,
        #[case] used: bool,
        #[case] bundle: bool,
        #[case] config_flag: &str,
    ) {
        let config = format!("{CONFIG}\n[vendor]\ndir = \"static\"\n{config_flag} = true\n");
        let answers = responses_with(&config, "{}", &[], &[]);
        let command = Vendor { used, bundle, ..default_vendor };

        let (requests, _) = pending_requests(run(command, &answers, Verbosity::Normal)).unwrap();
        let vendor_request = requests
            .into_iter()
            .find_map(|req| match req {
                Request::Vendor(request) => Some(request),
                Request::SofiVersion
                | Request::Read(_)
                | Request::CopyCheck(_)
                | Request::List(_)
                | Request::Npmrc(_)
                | Request::Packument { .. }
                | Request::Advisories { .. }
                | Request::Fetch { .. }
                | Request::Cached(_)
                | Request::CompareManifests(_)
                | Request::Lint(_)
                | Request::Generate(_) => None,
            })
            .unwrap();
        assert!(vendor_request.used && vendor_request.bundle);
    }
}
