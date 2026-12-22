//! The `[dependencies]` of the config file as [`GenerationJob`]s: a registry
//! dependency's library is read from the cache, a path dependency's from its
//! folder. Every step is pure; what the world knows (the config file, the
//! package.json of each library, what the cache holds) comes back as answers.

use alloc::collections::{BTreeMap, BTreeSet};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use sofi_types::{
    codegen::{CodegenSettings, DataAttributeName, Layout},
    integrity::Integrity,
    package_name::{PackageId, PackageName},
    pin::Pins,
    range::{Range, Version},
    validated::{self, NonEmptyVec},
};

#[cfg(test)]
use crate::{command::Command, report::Report};
use crate::{
    command::generate::Generate,
    config::{
        self, Assets, Bundles, Dependency, LibraryGeneration, Section, Source, VendorConfig,
        read_file,
    },
    diagnostics, error,
    exchange::{CacheKeys, InCache},
    file::{self, Cause, File, Paths},
    plan::{
        Plan, Project,
        answer::{Cached, Read},
        stage,
    },
    registry,
};

/// One library to generate from, as the config file and the libraries'
/// package.json files give it: what the generator is built from.
///
/// The library's `customElements` field is kept as written: whether it stays
/// inside the library is for the generator (`sofi::PackagePath::join_under`) to say.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GenerationJob {
    /// The key of the entry: the package name.
    pub name: String,
    /// The library folder: the path of a path dependency, or the cached package.
    pub dir: PathBuf,
    /// The `customElements` field of the library's package.json.
    pub custom_elements: String,
    /// What it generates, with `output` and `types` relative to the working
    /// directory.
    pub settings: CodegenSettings,
    /// Every pin of the config file.
    pub pins: Pins,
}

/// Why an entry of the config file gives no job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Problem {
    /// A registry dependency, or a dependency of a path library, has no entry
    /// in `[pins]`.
    #[error("{name} has no pin in {}", Section::Pins.in_file(config))]
    #[diagnostic(code(SOFI0522), help("{}", diagnostics::native_help(self)))]
    NotPinned {
        /// The package.
        name: String,
        /// The config file.
        config: PathBuf,
    },
    /// The pinned version is not in the dependency's range.
    #[error("the pin {version} does not satisfy {range}")]
    #[diagnostic(code(SOFI0523), help("{}", diagnostics::native_help(self)))]
    PinOutsideRange {
        /// The pinned version.
        version: Version,
        /// The range of the dependency.
        range: Range,
    },
    /// A registry dependency needs the cache, which has no place to be.
    #[error("there is no cache directory")]
    #[diagnostic(code(SOFI0524), help("{}", diagnostics::native_help(self)))]
    NoCache,
    /// The pinned package is not in the cache.
    #[error("{0} is not in the cache")]
    #[diagnostic(code(SOFI0525), help("{}", diagnostics::native_help(self)))]
    NotCached(PackageId),
    /// The library's package.json cannot be read.
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(#[from] file::Error),
    /// The package.json is malformed.
    #[error("{} is not JSON at line {line} column {column}", path.display())]
    #[diagnostic(code(SOFI0526))]
    NotJson {
        /// The package.json.
        path: PathBuf,
        /// The line where the JSON breaks.
        line: usize,
        /// The column where the JSON breaks.
        column: usize,
    },
    /// The dependency key is not the package.json `name`.
    #[error("{} names {found}, not {name}", path.display())]
    #[diagnostic(code(SOFI0527))]
    NameMismatch {
        /// The dependency key.
        name: String,
        /// The package.json.
        path: PathBuf,
        /// Its `name`, empty when it has none.
        found: String,
    },
    /// The package.json has no `customElements` field.
    #[error("{} has no customElements field inside the package", path.display())]
    #[diagnostic(code(SOFI0528))]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// Printing the features table needs the `features` layout.
    #[error("print-features needs the features layout, not {layout}")]
    #[diagnostic(code(SOFI0529))]
    PrintFeatures {
        /// The layout.
        layout: &'static str,
    },
    /// A module layout needs a directory, not a `.rs` file.
    #[error("the layout {layout} writes a directory, not the file {}", output.display())]
    #[diagnostic(code(SOFI0530))]
    LayoutForFile {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
    },
    /// The output has no last component to name the module directory.
    #[error("{} has no directory name", output.display())]
    #[diagnostic(code(SOFI0531))]
    NoDirName {
        /// The output.
        output: PathBuf,
    },
}

/// A [`Problem`] of one `[dependencies]` entry of the config file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
#[error("cannot use the entry {name} of {}", path.display())]
pub struct EntryError {
    /// The config file.
    pub path: PathBuf,
    /// The dependency key.
    pub name: String,
    /// What is wrong with it.
    #[source]
    #[diagnostic_source]
    pub problem: Problem,
}

/// Why the entries of the config file give no jobs. The shell draws the
/// problems one after the other, each as a report of its own.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The config file cannot be read as one.
    #[error("cannot use the config file")]
    #[diagnostic(code(SOFI0532))]
    Config {
        /// Everything wrong with the text.
        #[related]
        problems: Vec<config::Problem>,
    },
    /// Every entry that cannot be used.
    #[error("some entries of the config file cannot be used")]
    #[diagnostic(code(SOFI0533))]
    Entries {
        /// One per problem.
        #[related]
        problems: Vec<EntryError>,
    },
}

impl Error {
    /// Each problem as a report of its own.
    pub(crate) fn separately(self) -> Vec<Box<dyn miette::Diagnostic + Send + Sync>> {
        match self {
            Self::Config { problems } => problems.into_iter().map(Into::into).collect(),
            Self::Entries { problems } => problems.into_iter().map(Into::into).collect(),
        }
    }
}

impl Paths for Generate {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

impl Generate {
    /// Whether the run is every entry of the config file, with no flag that
    /// describes a job of its own: the plan of this module runs it; the rest
    /// is the binary's.
    ///
    /// # Examples
    ///
    /// ```
    /// # use clap::Parser;
    /// # use sofi_core::{Cli, Subcommand};
    /// # fn main() -> Result<(), clap::Error> {
    /// let alone = Cli::try_parse_from(["sofi", "gen", "--check"])?;
    /// let flagged = Cli::try_parse_from(["sofi", "gen", "--backend", "maud"])?;
    /// assert!(matches!(alone.command, Subcommand::Generate(ref args) if args.uses_config_jobs()));
    /// assert!(matches!(flagged.command, Subcommand::Generate(ref args) if !args.uses_config_jobs()));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn uses_config_jobs(&self) -> bool {
        self.manifests.is_empty()
            && self.output.is_none()
            && self.types.is_none()
            && self.only.is_empty()
            && self.except.is_empty()
            && self.rename.is_empty()
            && self.strip_prefix.is_none()
            && self.loader.is_none()
            && self.layout.is_none()
            && self.backend.is_none()
            && !self.bindings.meta
            && !self.bindings.serde
            && self.tokens.is_empty()
    }

    /// The plan of the jobs of the config file: its `[dependencies]` with the
    /// libraries' package.json files read, and each pin checked against the
    /// cache.
    pub fn generation_jobs(self, project: Project<'_>) -> Plan<'_, PlannedJobs, stage::Loaded> {
        generation_jobs_at(
            project.ready(JobRequest { config: self.config, print_features: self.print_features }),
        )
    }
}

/// Only these flags affect which jobs the config describes.
pub(in crate::command) struct JobRequest {
    pub(in crate::command) config: PathBuf,
    pub(in crate::command) print_features: bool,
}

impl Paths for JobRequest {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

pub(in crate::command) fn generation_jobs_at<S: stage::Settled + stage::Stage<Settled = S>>(
    plan: Plan<'_, JobRequest, S>,
) -> Plan<'_, PlannedJobs, S> {
    plan.read() //                             effect: sofi.toml
        .try_map(LibraryJobs::from_config) //  pure:   the entries; each pin and range is checked
        .cached() //                           effect: the pins of the registry dependencies
        .map(LibraryJobs::locate_libraries) // pure:   the library folder of every entry
        .read() //                             effect: the package.json of every library
        .map(LibraryJobs::read_metadata) //    pure:   names and manifests; a path library's dependencies
        .cached() //                           effect: the dependencies of the path libraries
        .try_map(LibraryJobs::into_jobs) //    pure:   the jobs, or every problem
}

/// Planned jobs of a config file along with `[vendor]` settings needed for scanning and sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedJobs {
    /// Generation jobs for each entry with an `output`.
    pub jobs: Vec<GenerationJob>,
    /// Directory containing `sofi.toml`.
    pub config_dir: PathBuf,
    /// Pinned packages from `sofi.toml`.
    pub pins: Pins,
    /// Local path library roots from `[dependencies]`.
    pub libraries: Vec<PathBuf>,
    /// Configured static package assets.
    pub assets: Assets,
    /// Package names in TOML `[dependencies]` declaration order.
    pub asset_order: Vec<PackageName>,
    /// Configured package bundle settings.
    pub(crate) bundles: Bundles,
    /// Parsed `[vendor]` config, if present.
    pub vendor: Option<VendorConfig>,
    /// Whether `[vendor].used` is enabled.
    pub vendor_used: bool,
    /// Resolved `[vendor].dir` (joined with config dir) to skip during source scanning.
    pub vendor_dir: Option<PathBuf>,
    /// Optional relative directories or globs from `[vendor].scan`.
    pub vendor_scan: Vec<String>,
    /// Configured `[build].data-attributes` names for typed Maud templates.
    pub data_attributes: Option<BTreeSet<DataAttributeName>>,
}

/// What every entry shares.
#[derive(Debug)]
pub(in crate::command) struct LibraryConfig {
    pub(in crate::command) path: PathBuf,
    pub(in crate::command) dir: PathBuf,
    pub(in crate::command) pins: Pins,
}

#[derive(Debug)]
pub(in crate::command) struct GenerationProject {
    config: LibraryConfig,
    libraries: Vec<PathBuf>,
    assets: Assets,
    asset_order: Vec<PackageName>,
    bundles: Bundles,
    vendor: Option<VendorConfig>,
    data_attributes: Option<BTreeSet<DataAttributeName>>,
}

/// The entries of the config file, each at the same step `P`.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub(in crate::command) struct LibraryJobs<P, C = GenerationProject, L = CodegenSettings> {
    pub(in crate::command) project: C,
    pub(in crate::command) entries: Vec<LibraryEntry<P, L>>,
}

/// An entry at step `P`, or the problem that stopped it.
#[derive(Debug)]
pub(in crate::command) struct LibraryEntry<P, L = CodegenSettings> {
    pub(in crate::command) name: String,
    pub(in crate::command) settings: L,
    pub(in crate::command) state: Result<P, Problem>,
}

impl<P, L> LibraryEntry<P, L> {
    /// The entry after `step`, unless it was stopped before.
    fn then<Q>(self, step: impl FnOnce(&str, P) -> Result<Q, Problem>) -> LibraryEntry<Q, L> {
        let Self { name, settings, state } = self;
        let state = state.and_then(|reached| step(&name, reached));
        LibraryEntry { name, settings, state }
    }
}

/// A release of a package and the digest its cache directory is named by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::command) struct PinnedRelease {
    id: PackageId,
    integrity: Integrity,
}

/// Where the library of an entry is to be found.
#[derive(Debug)]
pub(in crate::command) enum LibrarySource {
    /// A registry dependency: the cache holds it with its pin's digest.
    Registry(PinnedRelease),
    /// A path dependency: its folder.
    Directory(PathBuf),
}

/// Where the library of an entry came from.
#[derive(Debug)]
enum Origin {
    /// A path dependency, whose own dependencies must be pinned.
    Path,
    /// This release of the cache.
    Cache(PinnedRelease),
}

/// A library folder, whose package.json is next.
#[derive(Debug)]
pub(in crate::command) struct LibraryDirectory {
    pub(in crate::command) dir: PathBuf,
    origin: Origin,
}

/// A library folder and its manifest field.
#[derive(Debug)]
struct LibraryManifest {
    library: PathBuf,
    custom_elements: String,
}

/// A library whose package.json is read, and the dependencies that must be
/// pinned and, where the cache is known, fetched.
#[derive(Debug)]
struct LibraryDependencies {
    manifest: LibraryManifest,
    dependencies: Vec<Result<PinnedRelease, Problem>>,
}

/// What is wrong with writing `layout` to `output`: a module layout needs a
/// directory with a name, and a `.rs` output is one file.
fn layout_problem(output: &Path, layout: Layout) -> Option<Problem> {
    let is_file = output.extension().is_some_and(|ext| ext == "rs");
    let named = output.file_name().is_some();
    let (layout_name, output) = (layout.name(), output.to_path_buf());
    match (is_file, layout, named) {
        (true, Layout::Modules | Layout::Features, _) => {
            Some(Problem::LayoutForFile { layout: layout_name, output })
        }
        (false, Layout::Modules | Layout::Features, false) => Some(Problem::NoDirName { output }),
        (true, Layout::File, _) | (false, _, true) | (false, Layout::File, false) => None,
    }
}

/// Looks up the version and integrity pinned for `name`.
fn pinned_release(name: &str, config_path: &Path, pins: &Pins) -> Result<PinnedRelease, Problem> {
    pins.get_key_value(name)
        .map(|(name, pin)| PinnedRelease {
            id: PackageId::from((name, pin)),
            integrity: pin.integrity.clone(),
        })
        .ok_or_else(|| Problem::NotPinned {
            name: name.to_owned(),
            config: config_path.to_path_buf(),
        })
}

/// The pinned release of the registry dependency `name`, which must satisfy `range`.
fn pin_in_range(
    config: &LibraryConfig,
    name: &str,
    range: Range,
) -> Result<LibrarySource, Problem> {
    let release = pinned_release(name, &config.path, &config.pins)?;
    if range.allows(&release.id.version) {
        Ok(LibrarySource::Registry(release))
    } else {
        Err(Problem::PinOutsideRange { version: release.id.version, range })
    }
}

/// `release` is not in the cache.
fn uncached(release: &PinnedRelease) -> Problem {
    Problem::NotCached(release.id.clone())
}

impl LibrarySource {
    /// Where the entry's library is, once the cache has answered.
    fn locate(
        self,
        cache_entries: &BTreeMap<Integrity, InCache>,
    ) -> Result<LibraryDirectory, Problem> {
        match self {
            Self::Directory(dir) => Ok(LibraryDirectory { dir, origin: Origin::Path }),
            Self::Registry(release) => cached_library(release, cache_entries),
        }
    }
}

/// The directory of a pinned release in the cache.
fn cached_library(
    release: PinnedRelease,
    cache_entries: &BTreeMap<Integrity, InCache>,
) -> Result<LibraryDirectory, Problem> {
    match cache_entries.get(&release.integrity) {
        Some(InCache::Dir(dir)) => {
            Ok(LibraryDirectory { dir: dir.clone(), origin: Origin::Cache(release) })
        }
        Some(InCache::NoCache) => Err(Problem::NoCache),
        Some(InCache::Absent) | None => Err(uncached(&release)),
    }
}

impl LibraryDirectory {
    pub(in crate::command) fn package_json(
        &self,
        name: &str,
        files: &BTreeMap<PathBuf, File>,
    ) -> Result<serde_json::Value, Problem> {
        let path = self.dir.join("package.json");
        let json = parse_package_json(&path, &self.origin, files.get(&path))?;
        let found = json.get("name").and_then(serde_json::Value::as_str);
        let mismatch = || Problem::NameMismatch {
            name: name.to_owned(),
            path,
            found: found.unwrap_or_default().to_owned(),
        };
        (found == Some(name)).then_some(()).ok_or_else(mismatch)?;
        Ok(json)
    }

    /// The manifest and the dependencies a path library needs pinned.
    fn read_metadata(
        self,
        name: &str,
        files: &BTreeMap<PathBuf, File>,
        project: &GenerationProject,
    ) -> Result<LibraryDependencies, Problem> {
        let json = self.package_json(name, files)?;
        let custom_elements = json
            .get("customElements")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| Problem::NoCustomElements { path: self.dir.join("package.json") })?
            .to_owned();
        let dependencies = match self.origin {
            Origin::Cache(_) => Vec::new(),
            Origin::Path => dependency_pins(&json, project),
        };
        Ok(LibraryDependencies {
            manifest: LibraryManifest { library: self.dir, custom_elements },
            dependencies,
        })
    }
}

/// The package.json of a library, with syntax errors located in the original file.
fn parse_package_json(
    path: &Path,
    origin: &Origin,
    file: Option<&File>,
) -> Result<serde_json::Value, Problem> {
    let unreadable = |cause| Problem::File(file::Error::Read { path: path.to_owned(), cause });
    match (file, origin) {
        (Some(File::Found { bytes, .. }), _) => core::str::from_utf8(bytes)
            .map_err(|_| unreadable(Cause::from(ErrorKind::InvalidData)))
            .and_then(|text| {
                serde_json::from_str(text).map_err(|error| Problem::NotJson {
                    path: path.to_owned(),
                    line: error.line(),
                    column: error.column(),
                })
            }),
        (Some(File::Missing { .. }) | None, Origin::Cache(release)) => Err(uncached(release)),
        (Some(File::Missing { .. }) | None, Origin::Path) => Err(unreadable(Cause::NOT_FOUND)),
    }
}

/// The packages the library needs at run time, `dependencies` and
/// `peerDependencies`, each as its pinned release.
fn dependency_pins(
    json: &serde_json::Value,
    project: &GenerationProject,
) -> Vec<Result<PinnedRelease, Problem>> {
    registry::required_dependencies(json)
        .into_keys()
        .map(|name| pinned_release(name, &project.config.path, &project.config.pins))
        .collect()
}

impl LibraryDependencies {
    /// The dependencies fetched, when the cache is known; the first one that
    /// is not is the problem.
    fn into_checked_manifest(
        self,
        cache_entries: &BTreeMap<Integrity, InCache>,
    ) -> Result<LibraryManifest, Problem> {
        let check = |release| check_cached_dependency(&release, cache_entries);
        self.dependencies.into_iter().try_for_each(|dependency| dependency.and_then(check))?;
        Ok(self.manifest)
    }

    /// The pinned dependencies that are to be looked up in the cache.
    fn pinned_dependencies(&self) -> impl Iterator<Item = &PinnedRelease> {
        self.dependencies.iter().filter_map(|release| release.as_ref().ok())
    }
}

/// A path library can use a missing cache directory. A known cache must contain this dependency.
fn check_cached_dependency(
    release: &PinnedRelease,
    cache_entries: &BTreeMap<Integrity, InCache>,
) -> Result<(), Problem> {
    match cache_entries.get(&release.integrity) {
        Some(InCache::Absent) => Err(uncached(release)),
        Some(InCache::Dir(_) | InCache::NoCache) | None => Ok(()),
    }
}

impl LibraryJobs<LibrarySource> {
    /// The config file read: each entry's library, and the pin of a
    /// registry dependency within its range.
    fn from_config(read: Read<JobRequest>) -> Result<Self, error::Error> {
        let (JobRequest { config: asked, print_features }, config, _, _) = read.into_config_parts();
        let (path, text) = config.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let (dir, file) = read_file(&path, &text)
            .map_err(|problems| error::Error::from(Error::Config { problems }))?;
        let libraries = file
            .dependencies
            .values()
            .filter_map(|dep| match dep {
                Dependency::WithOutput(lib) => lib.source.path_in(&dir),
                Dependency::WithoutOutput(source, _) => source.path_in(&dir),
            })
            .collect();
        let project = GenerationProject {
            config: LibraryConfig { path, dir, pins: file.pins },
            libraries,
            assets: file.assets,
            asset_order: file.dependency_order,
            bundles: file.bundles,
            vendor: file.vendor,
            data_attributes: file.build.data_attributes,
        };
        let entry_results = file
            .dependencies
            .into_iter()
            .filter_map(|(name, entry)| Some((name.to_string(), entry.into_generation()?)))
            .map(|(name, library)| library_entry(name, library, &project, print_features));
        let entries = validated::collect(entry_results)
            .map_err(|problems| Error::Entries { problems: problems.into_vec() })?;
        Ok(Self { project, entries })
    }
}

impl<C, L> LibraryJobs<LibrarySource, C, L> {
    /// The library folders of the entries, once the cache has answered.
    pub(in crate::command) fn locate_libraries(
        cached: Cached<Self>,
    ) -> LibraryJobs<LibraryDirectory, C, L> {
        let (pending, found) = cached.into_parts();
        let cache_entries: BTreeMap<Integrity, InCache> =
            pending.cache_keys().into_iter().zip(found).collect();
        let entries = pending
            .entries
            .into_iter()
            .map(|entry| entry.then(|_, source| source.locate(&cache_entries)))
            .collect();
        LibraryJobs { project: pending.project, entries }
    }
}

/// The entry `name`: a path dependency's folder, or a registry
/// dependency's pin; `print_features` asks for the `features` layout.
fn library_entry(
    name: String,
    library: LibraryGeneration,
    project: &GenerationProject,
    print_features: bool,
) -> Result<LibraryEntry<LibrarySource>, NonEmptyVec<EntryError>> {
    let layout = library.settings.layout;
    if print_features && layout != Layout::Features {
        return Err(NonEmptyVec::from(EntryError {
            path: project.config.path.clone(),
            name,
            problem: Problem::PrintFeatures { layout: layout.name() },
        }));
    }
    Ok(project.config.entry(name, library.source, library.settings))
}

impl LibraryConfig {
    pub(in crate::command) fn entry<L>(
        &self,
        name: String,
        source: Source,
        settings: L,
    ) -> LibraryEntry<LibrarySource, L> {
        let state = match source {
            Source::Path(path) => Ok(LibrarySource::Directory(self.dir.join(path))),
            Source::Registry(range) => pin_in_range(self, &name, range),
        };
        LibraryEntry { name, settings, state }
    }
}

impl<C, L> CacheKeys for LibraryJobs<LibrarySource, C, L> {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.entries
            .iter()
            .filter_map(|entry| match entry.state.as_ref() {
                Ok(LibrarySource::Registry(release)) => Some(release.integrity.clone()),
                Ok(LibrarySource::Directory(_)) | Err(_) => None,
            })
            .collect()
    }
}

impl<C, L> Paths for LibraryJobs<LibraryDirectory, C, L> {
    fn paths(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter_map(|entry| entry.state.as_ref().ok())
            .map(|folder| folder.dir.join("package.json"))
            .collect()
    }
}

impl LibraryJobs<LibraryDirectory> {
    /// The package.json files read: what each library says it is.
    fn read_metadata(read: Read<Self>) -> LibraryJobs<LibraryDependencies> {
        let (pending, files) = read.into_parts();
        let found: BTreeMap<PathBuf, File> = pending.paths().into_iter().zip(files).collect();
        let project = &pending.project;
        let entries = pending
            .entries
            .into_iter()
            .map(|entry| entry.then(|name, folder| folder.read_metadata(name, &found, project)))
            .collect();
        LibraryJobs { project: pending.project, entries }
    }
}

impl CacheKeys for LibraryJobs<LibraryDependencies> {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.entries
            .iter()
            .filter_map(|entry| entry.state.as_ref().ok())
            .flat_map(LibraryDependencies::pinned_dependencies)
            .map(|release| release.integrity.clone())
            .collect()
    }
}

impl LibraryJobs<LibraryDependencies> {
    /// The jobs, or every problem of every entry.
    fn into_jobs(cached: Cached<Self>) -> Result<PlannedJobs, Error> {
        let (pending, found) = cached.into_parts();
        let cache_entries: BTreeMap<Integrity, InCache> =
            pending.cache_keys().into_iter().zip(found).collect();
        let LibraryJobs { project, entries } = pending;
        let jobs = validated::collect(
            entries.into_iter().map(|entry| entry.job(&project, &cache_entries)),
        )
        .map_err(|problems| Error::Entries { problems: problems.into_vec() })?;
        let vendor = project.vendor.as_ref();
        let vendor_used = vendor.is_some_and(|v| v.used);
        let vendor_dir = vendor.map(|v| project.config.dir.join(&v.dir));
        let vendor_scan = vendor.map(|v| v.scan.clone()).unwrap_or_default();
        Ok(PlannedJobs {
            jobs,
            config_dir: project.config.dir,
            pins: project.config.pins,
            libraries: project.libraries,
            assets: project.assets,
            asset_order: project.asset_order,
            bundles: project.bundles,
            vendor: project.vendor,
            vendor_used,
            vendor_dir,
            vendor_scan,
            data_attributes: project.data_attributes,
        })
    }
}

impl LibraryEntry<LibraryDependencies> {
    /// The job of the entry once its package and output have been checked.
    fn job(
        self,
        project: &GenerationProject,
        cache_entries: &BTreeMap<Integrity, InCache>,
    ) -> Result<GenerationJob, NonEmptyVec<EntryError>> {
        let Self { name, settings, state } = self;
        let output = project.config.dir.join(&settings.output);
        let placed = |manifest| match layout_problem(&output, settings.layout) {
            Some(layout_problem) => Err(layout_problem),
            None => Ok(manifest),
        };
        let make_entry =
            |problem| EntryError { path: project.config.path.clone(), name: name.clone(), problem };
        let manifest = state
            .and_then(|dependencies| dependencies.into_checked_manifest(cache_entries))
            .and_then(placed)
            .map_err(|problem| NonEmptyVec::from(make_entry(problem)))?;
        Ok(GenerationJob {
            name,
            dir: manifest.library,
            custom_elements: manifest.custom_elements,
            settings: CodegenSettings {
                output,
                types: settings.types.map(|types| project.config.dir.join(types)),
                tokens: settings
                    .tokens
                    .into_iter()
                    .map(|path| project.config.dir.join(path))
                    .collect(),
                import_base: settings
                    .import_base
                    .or_else(|| project.vendor.as_ref()?.url_prefix.clone()),
                ..settings
            },
            pins: project.config.pins.clone(),
        })
    }
}

/// A command that plans the jobs and reports each one as its `Debug` text, so
/// a test sees the jobs through the whole run.
#[cfg(test)]
struct ListJobs(Generate);

#[cfg(test)]
impl Command for ListJobs {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        self.0.generation_jobs(project).map(|planned| listed(planned.jobs)).report()
    }
}

/// `jobs` as a report that says one line per job.
#[cfg(test)]
fn listed(jobs: Vec<GenerationJob>) -> Report {
    Report { lines: jobs.into_iter().map(|job| format!("{job:?}")).collect(), ..Report::default() }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use miette::Diagnostic as _;
    use rstest::rstest;
    use sofi_types::{
        codegen::{Backend, CodegenSettings, Diagnostic, Layout, Loader},
        integrity::Integrity,
        package_name::PackageName,
        pin::{Pin, Pins},
        range::Version,
    };

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::generate::{
            BindingOptions, Generate,
            libraries::{EntryError, Error, GenerationJob, ListJobs, Problem},
            work::{CodegenChanges, CodegenRequest, CodegenResponse, CustomDataOutputs},
        },
        event::Verbosity,
        exchange::{InCache, Request, Requests, Responses},
        file::{self, File},
        report::{ExitStatus, Format, Report},
    };

    const LIT_DIR: &str = "/cache/lit/3.3.1";

    /// The flags of `sofi gen` for the config file `app/sofi.toml`.
    fn flags(print_features: bool) -> Generate {
        Generate {
            manifests: Vec::new(),
            output: None,
            backend: None,
            layout: None,
            loader: None,
            print_features,
            types: None,
            only: Vec::new(),
            except: Vec::new(),
            rename: Vec::new(),
            strip_prefix: None,
            config: "app/sofi.toml".into(),
            check: false,
            format: Format::Text,
            vscode_data: None,
            css_data: None,
            cache: None,
            bindings: BindingOptions::default(),
            tokens: Vec::new(),
            used: false,
        }
    }

    /// What an entry that cannot be used says: the lines of its cause chain,
    /// and the help of the last cause.
    type DiagnosticDetails = (Vec<String>, Option<String>);

    /// The job of the entry `name` whose library is `library`, with the pin of lit.
    fn job(name: &str, library: &str, manifest: &str, output: &str) -> TestResult<GenerationJob> {
        let pin = Pin {
            version: Version::parse("3.3.1")?,
            integrity: "sha512-bGl0AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?,
        };
        Ok(GenerationJob {
            name: name.into(),
            dir: library.into(),
            custom_elements: manifest.into(),
            settings: CodegenSettings {
                output: output.into(),
                types: None,
                backend: Backend::Html,
                layout: Layout::File,
                loader: Loader::ImportMap,
                only: Vec::new(),
                except: Vec::new(),
                rename: Vec::new(),
                strip_prefix: None,
                meta: false,
                serde: false,
                tokens: Vec::new(),
                used: false,
                import_base: None,
            },
            pins: Pins::from_iter([("lit".parse::<PackageName>()?, pin)]),
        })
    }

    fn lit_integrity() -> TestResult<Integrity> {
        Ok("sha512-bGl0AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?)
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose config file is `config` and which holds
    /// the other `files`.
    fn responses(config: &str, files: &[(&str, &str)]) -> Responses {
        let read = [("app/sofi.toml", config)]
            .iter()
            .chain(files)
            .map(|(path, text)| found(path, text))
            .collect::<Vec<_>>();
        Responses { read: sofi_toml_only(read), ..Responses::default() }
    }

    fn cache_holds(responses: Responses, cache_entries: InCache) -> TestResult<Responses> {
        Ok(Responses { cached: [(lit_integrity()?, cache_entries)].into(), ..responses })
    }

    const REGISTRY: &str = "[dependencies]
lit = { version = \"^3\", output = \"lit.rs\", backend = \"maud\", loader = \"bundle\" }

[pins]
lit = { version = \"3.3.1\", integrity = \"sha512-bGl0AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const PATH: &str = "[dependencies]
a = { path = \"a\", output = \"out\", types = \"t\" }

[pins]
lit = { version = \"3.3.1\", integrity = \"sha512-bGl0AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const LIT_JSON: &str = r#"{ "name": "lit", "customElements": "./cem.json" }"#;
    const A_JSON: &str =
        r#"{ "name": "a", "customElements": "./dist/cem.json", "dependencies": { "lit": "^3" } }"#;

    /// The jobs of the run, one `Debug` text each.
    fn jobs(responses: &Responses) -> TestResult<Vec<String>> {
        let round = run(ListJobs(flags(false)), responses, Verbosity::Normal);
        Ok(round_report(round).ok_or("not done")?.lines)
    }

    /// What the run says of each entry that cannot be used.
    fn problems(responses: &Responses, print_features: bool) -> TestResult<Vec<DiagnosticDetails>> {
        let round = run(ListJobs(flags(print_features)), responses, Verbosity::Normal);
        let error = round_error(round).ok_or("did not fail")?;
        let top: &dyn miette::Diagnostic = &error;
        let related = core::iter::successors(Some(top), |d| d.diagnostic_source())
            .filter_map(miette::Diagnostic::related)
            .flatten();
        Ok(related.map(diagnostic_details).collect())
    }

    /// What `entry` says: the lines of its cause chain, and the help of the last cause.
    fn diagnostic_details(entry: &dyn miette::Diagnostic) -> DiagnosticDetails {
        let head: &dyn core::error::Error = entry;
        let lines =
            core::iter::successors(Some(head), |e| e.source()).map(ToString::to_string).collect();
        let causes = core::iter::successors(Some(entry), |d| d.diagnostic_source());
        let help = causes.last().and_then(miette::Diagnostic::help);
        (lines, help.map(|help| help.to_string()))
    }

    /// An entry that cannot be used, for the cause `lines`.
    fn expected_diagnostic(entry: &str, causes: &[&str], help: Option<&str>) -> DiagnosticDetails {
        let head = format!("cannot use the entry {entry} of app/sofi.toml");
        let lines = [head].into_iter().chain(causes.iter().map(|&cause| cause.to_owned()));
        (lines.collect(), help.map(str::to_owned))
    }

    fn cause_code(diagnostic: &dyn miette::Diagnostic) -> String {
        diagnostic.diagnostic_source().unwrap().code().unwrap().to_string()
    }

    #[test]
    fn related_entries_keep_their_own_codes_when_reported_separately() {
        let entry = |name: &str, problem| EntryError {
            path: "sofi.toml".into(),
            name: name.to_owned(),
            problem,
        };
        let error = Error::Entries {
            problems: vec![
                entry("ui", Problem::NoCache),
                entry(
                    "kit",
                    Problem::NameMismatch {
                        name: "kit".to_owned(),
                        found: "ui".to_owned(),
                        path: "kit/package.json".into(),
                    },
                ),
            ],
        };
        let related = error.related().unwrap().map(cause_code).collect::<Vec<_>>();
        assert_eq!(related, ["SOFI0524", "SOFI0527"]);
        let separate = error.separately().into_iter().map(|d| cause_code(&*d)).collect::<Vec<_>>();
        assert_eq!(separate, related);
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(ListJobs(flags(false)), &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("app/Cargo.toml".into()),
                    Request::Read("app/sofi.toml".into()),
                ]),
                0
            ))
        );
    }

    #[test]
    fn a_registry_dependency_asks_the_cache_for_its_pin_next() -> TestResult {
        let round = run(ListJobs(flags(false)), &responses(REGISTRY, &[]), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((Requests::from([Request::Cached(lit_integrity()?)]), 0))
        );
        Ok(())
    }

    #[test]
    fn a_registry_dependency_is_read_from_the_cache_by_its_pin() -> TestResult {
        let answers = responses(REGISTRY, &[("/cache/lit/3.3.1/package.json", LIT_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        let lit_job = job("lit", LIT_DIR, "./cem.json", "app/lit.rs")?;
        let expected = GenerationJob {
            settings: CodegenSettings {
                backend: Backend::Maud,
                loader: Loader::Bundle,
                ..lit_job.settings
            },
            ..lit_job
        };
        assert_eq!(jobs(&answers)?, [format!("{expected:?}")]);
        Ok(())
    }

    #[test]
    fn a_path_library_is_its_folder_and_its_dependencies_must_be_fetched() -> TestResult {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        assert_eq!(jobs(&answers)?, [format!("{:?}", path_job()?)]);
        Ok(())
    }

    #[rstest]
    #[case::malformed_json(
        responses(PATH, &[("app/a/package.json", "{\n!")]),
        InCache::Absent,
        false,
        expected_diagnostic("a", &["app/a/package.json is not JSON at line 2 column 1"], None)
    )]
    #[case::path_dependency_unfetched(
        responses(PATH, &[("app/a/package.json", A_JSON)]),
        InCache::Absent,
        false,
        expected_diagnostic("a", &["lit@3.3.1 is not in the cache"], Some("run sofi fetch"))
    )]
    #[case::pin_unfetched(
        responses(REGISTRY, &[]),
        InCache::Absent,
        false,
        expected_diagnostic("lit", &["lit@3.3.1 is not in the cache"], Some("run sofi fetch"))
    )]
    #[case::no_cache_for_registry(
        responses(REGISTRY, &[]),
        InCache::NoCache,
        false,
        expected_diagnostic("lit", &["there is no cache directory"], Some("set XDG_CACHE_HOME or HOME"))
    )]
    #[case::other_package(
        responses(PATH, &[("app/a/package.json", r#"{ "name": "b", "customElements": "./c.json" }"#)]),
        InCache::Absent,
        false,
        expected_diagnostic("a", &["app/a/package.json names b, not a"], None)
    )]
    #[case::pin_outside_range(
        responses(&REGISTRY.replace("^3", "^4"), &[]),
        InCache::Absent,
        false,
        expected_diagnostic("lit", &["the pin 3.3.1 does not satisfy ^4"], Some("run sofi update"))
    )]
    #[case::no_pin(
        responses(
            &REGISTRY.replace("lit = { version = \"3.3.1\", integrity = \"sha512-bGl0AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n", ""),
            &[]
        ),
        InCache::Absent,
        false,
        expected_diagnostic("lit", &["lit has no pin in [pins]"], Some("run sofi update"))
    )]
    #[case::print_features_needs_features_layout(
        responses(PATH, &[]),
        InCache::Dir(LIT_DIR.into()),
        true,
        expected_diagnostic("a", &["print-features needs the features layout, not file"], None)
    )]
    fn an_entry_that_cannot_be_used_is_a_problem_with_its_help(
        #[case] answers: Responses,
        #[case] cache_entries: InCache,
        #[case] print_features: bool,
        #[case] expected: DiagnosticDetails,
    ) -> TestResult {
        assert_eq!(problems(&cache_holds(answers, cache_entries)?, print_features)?, [expected]);
        Ok(())
    }

    #[test]
    fn print_features_reports_all_incompatible_layouts_before_reading_libraries() -> TestResult {
        let entries = r#"[dependencies]
a = { path = "a", output = "a.rs" }
b = { path = "b", output = "b", layout = "modules" }"#;
        let config = REGISTRY
            .replace("[dependencies]", entries)
            .replace(r#"output = "lit.rs""#, r#"output = "lit", layout = "features""#);
        assert_eq!(
            problems(&responses(&config, &[]), true)?,
            [
                expected_diagnostic(
                    "a",
                    &["print-features needs the features layout, not file"],
                    None
                ),
                expected_diagnostic(
                    "b",
                    &["print-features needs the features layout, not modules"],
                    None
                ),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_cache_that_is_nowhere_does_not_stop_a_path_library() -> TestResult {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);

        assert_eq!(jobs(&cache_holds(answers, InCache::NoCache)?)?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_missing_package_json_names_the_file_then_the_kind() -> TestResult {
        let answers = Responses {
            read: sofi_toml_only([
                found("app/sofi.toml", PATH),
                (
                    "app/a/package.json".into(),
                    Ok(File::Missing { path: "app/a/package.json".into() }),
                ),
            ]),
            ..Responses::default()
        };

        let missing = expected_diagnostic(
            "a",
            &["cannot read app/a/package.json", "No such file or directory (os error 2)"],
            None,
        );
        assert_eq!(problems(&answers, false)?, [missing]);
        Ok(())
    }

    /// The one job of `PATH`.
    fn path_job() -> TestResult<GenerationJob> {
        let a = job("a", "app/a", "./dist/cem.json", "app/out")?;
        Ok(GenerationJob {
            settings: CodegenSettings { types: Some("app/t".into()), ..a.settings },
            ..a
        })
    }

    /// The generator asked for the job of `PATH`.
    fn requested_jobs() -> TestResult<CodegenRequest> {
        let (config, custom_data, format) =
            ("app/sofi.toml".into(), CustomDataOutputs::default(), Format::Text);
        Ok(CodegenRequest {
            config,
            jobs: vec![path_job()?],
            custom_data,
            format,
            used: false,
            skip_vendor_dir: None,
            scan: Vec::new(),
            data_attributes: None,
            bundle_url: None,
            stylesheet_urls: None,
        })
    }

    /// The answers of a project of `PATH` whose generator says `response` to `request`.
    fn generated(
        request: CodegenRequest,
        response: Result<CodegenResponse, Vec<String>>,
    ) -> TestResult<Responses> {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;
        Ok(Responses { generate: [(request, response)].into(), ..answers })
    }

    /// The report of `sofi gen` with `flags` once the generator says `changes` of the one job.
    fn generation_report(flags: Generate, changes: CodegenChanges) -> TestResult<Report> {
        let response = Ok(CodegenResponse {
            jobs: vec![Ok(changes)],
            custom_data_files: Ok(Vec::new()),
            diagnostics: Vec::new(),
        });
        let request = CodegenRequest { format: flags.format, ..requested_jobs()? };
        let answers = generated(request, response)?;
        Ok(round_report(run(flags, &answers, Verbosity::Normal)).ok_or("not done")?)
    }

    fn a_write() -> CodegenChanges {
        CodegenChanges {
            write: [("app/out/a.rs".into(), (Some("old\n".into()), "new\n".into()))].into(),
            ..CodegenChanges::default()
        }
    }

    fn a_remove() -> CodegenChanges {
        CodegenChanges {
            remove: [("app/out/b.rs".into(), "gone\n".into())].into(),
            ..CodegenChanges::default()
        }
    }

    fn a_keep() -> CodegenChanges {
        CodegenChanges { keep: ["app/out/k.rs".into()].into(), ..CodegenChanges::default() }
    }

    fn a_warning() -> CodegenChanges {
        let diagnostic = Diagnostic::InvalidPackageJson {
            path: "app/a/package.json".into(),
            problem: "bad".into(),
        };
        CodegenChanges {
            diagnostics: vec![("app/a/cem.json".into(), diagnostic)],
            ..CodegenChanges::default()
        }
    }

    /// `changes` together, their files and lines in the order given.
    fn all(changes: [CodegenChanges; 3]) -> CodegenChanges {
        changes.into_iter().fold(CodegenChanges::default(), |all, one| CodegenChanges {
            root: all.root,
            write: all.write.into_iter().chain(one.write).collect(),
            remove: all.remove.into_iter().chain(one.remove).collect(),
            keep: all.keep.into_iter().chain(one.keep).collect(),
            diagnostics: [all.diagnostics, one.diagnostics].concat(),
            features: all.features,
        })
    }

    #[test]
    fn the_jobs_are_asked_of_the_generator_once_planned() -> TestResult {
        let answers = responses(PATH, &[("app/a/package.json", A_JSON)]);
        let answers = cache_holds(answers, InCache::Dir(LIT_DIR.into()))?;

        let round = run(flags(false), &answers, Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((Requests::from([Request::Generate(Box::new(requested_jobs()?))]), 0))
        );
        Ok(())
    }

    #[test]
    fn a_run_writes_the_files_removes_the_stale_ones_and_tells_what_was_kept() -> TestResult {
        let changes = all([a_write(), a_remove(), a_keep()]);
        let report = generation_report(flags(false), changes)?;

        assert_eq!(
            report.changes.written_files().map(|(path, _)| path).collect::<Vec<_>>(),
            [Path::new("app/out/a.rs")]
        );
        assert_eq!(report.changes.removed_paths().collect::<Vec<_>>(), [Path::new("app/out/b.rs")]);
        assert_eq!(
            report.stderr,
            [
                "  ⚠ app/out/k.rs is not generated by sofi so it is kept  Keep handwritten files outside the generated module directory. (sofi explain SOFI0614)"
            ]
        );
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }

    #[rstest]
    #[case::drift(
        Generate { check: true, ..flags(false) },
        all([a_write(), a_remove(), a_keep()]),
        &[
            "--- app/out/a.rs",
            "+++ generated",
            "@@ -1 +1 @@",
            "-old",
            "+new",
            "--- app/out/b.rs",
            "+++ generated",
            "@@ -1 +0,0 @@",
            "-gone",
        ],
        ExitStatus::Failure
    )]
    #[case::clean(
        Generate { check: true, ..flags(false) },
        a_warning(),
        &["  ⚠ in app/a/cem.json, app/a/package.json: bad  Fix the reported package.json and rerun generation. (sofi explain SOFI0601)"],
        ExitStatus::Success
    )]
    #[case::json(
        Generate { check: true, format: Format::Json, ..flags(false) },
        a_remove(),
        &[r#"{"kind":"remove","path":"app/out/b.rs"}"#],
        ExitStatus::Failure
    )]
    #[case::json_warning(
        Generate { check: true, format: Format::Json, ..flags(false) },
        a_warning(),
        &[r#"{"kind":"warn","manifest":"app/a/cem.json","diagnostic":{"kind":"invalid_package_json","path":"app/a/package.json","problem":"bad"},"code":"SOFI0601","help":"Fix the reported package.json and rerun generation."}"#],
        ExitStatus::Success
    )]
    #[case::json_keep(
        Generate { format: Format::Json, ..flags(false) },
        a_keep(),
        &[r#"{"kind":"keep","path":"app/out/k.rs","code":"SOFI0614","help":"Keep handwritten files outside the generated module directory."}"#],
        ExitStatus::Success
    )]
    fn check_reports_changes_without_writing_files(
        #[case] flags: Generate,
        #[case] changes: CodegenChanges,
        #[case] expected_lines: &[&str],
        #[case] status: ExitStatus,
    ) -> TestResult {
        let report = generation_report(flags, changes)?;

        assert_eq!(
            ([report.lines, report.stderr].concat(), report.status, report.changes.is_empty()),
            (expected_lines.iter().map(ToString::to_string).collect(), status, true)
        );
        Ok(())
    }

    #[test]
    fn jobs_that_cannot_run_are_the_lines_of_their_problems() -> TestResult {
        let response = Err(vec!["the entries a and b both write x".into()]);
        let answers = generated(requested_jobs()?, response)?;
        let report =
            round_report(run(flags(false), &answers, Verbosity::Normal)).ok_or("not done")?;

        assert_eq!(report.stderr, ["the entries a and b both write x"]);
        assert_eq!((report.changes.len(), report.status), (0, ExitStatus::Error));
        Ok(())
    }

    #[test]
    fn editor_files_are_written_with_the_files_of_the_jobs() -> TestResult {
        let custom_data = CustomDataOutputs { html: Some("app/html.json".into()), css: None };
        let response = Ok(CodegenResponse {
            jobs: vec![Ok(CodegenChanges::default())],
            custom_data_files: Ok(vec![("app/html.json".into(), "{}\n".into())]),
            diagnostics: Vec::new(),
        });
        let answers = generated(CodegenRequest { custom_data, ..requested_jobs()? }, response)?;
        let flags = Generate { vscode_data: Some("app/html.json".into()), ..flags(false) };
        let report = round_report(run(flags, &answers, Verbosity::Normal)).ok_or("not done")?;

        assert_eq!(
            report.changes.written_bytes(Path::new("app/html.json")),
            Some(b"{}\n".as_slice())
        );
        Ok(())
    }
}
