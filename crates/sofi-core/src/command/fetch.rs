//! `sofi fetch`: package cache population for code generation.
//!
//! Explicit manifests use the nearest `package.json`. Configured projects use `[pins]`.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sofi_types::{package_name::PackageName, pin::Pins};

use crate::{
    command::{Command, add},
    config, error,
    fetch::{FetchStatus, Package, Packages, pinned_packages},
    file::{self, File, Paths},
    npmrc::{Registries, Routes},
    plan::{
        Plan, Project, Resolvable,
        answer::{Fetched, Read, Resolved},
        stage::{self, Loaded},
    },
    report::Report,
    resolve::{PreferredVersions, Requirements},
};

/// Downloads the pinned packages into the cache.
#[derive(Debug, Clone, clap::Args)]
pub struct Fetch {
    /// The library's custom-elements.json; the nearest package.json above it is resolved like a registry library's [default: the `[pins]` of the config file]
    #[arg(long, value_name = "PATH")]
    pub manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}

impl Command for Fetch {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let fetched = match &self.manifest {
            Some(manifest) => resolve_manifest_dependencies(project, manifest)
                .map(FetchList::from_manifest)
                .fetch(),
            None => config_packages(project, self).read().map(FetchList::from_config).fetch(),
        };
        fetched.map(|result| FetchList::report_downloads(&result)).report()
    }
}

/// The packages the `[pins]` of the config file name, each path library of it checked.
pub(in crate::command) fn config_packages(
    project: Project<'_>,
    fetch: Fetch,
) -> Plan<'_, ProjectPackages, Loaded> {
    project
        .ready(fetch) //                  pure:   the flags
        .read() //                        effect: the config file
        .try_map(Fetch::read_config) //   pure:   its path libraries and pins
        .read() //                        effect: the package.json of every path library
        .try_map(check_path_libraries) // pure:   each is named as its entry
}

/// The selected project file, not necessarily the path asked for on the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::command) enum PackageSource {
    Config(PathBuf),
    Manifest(PathBuf),
}

/// The packages and library folders to fetch or vendor and the file that selected them.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub(in crate::command) struct ProjectPackages {
    pub(in crate::command) source: PackageSource,
    pub(in crate::command) libraries: Vec<PathBuf>,
    pub(in crate::command) dependencies: BTreeMap<PackageName, config::Dependency>,
    pub(in crate::command) dependency_order: Vec<PackageName>,
    pub(in crate::command) assets: config::Assets,
    pub(in crate::command) bundles: config::Bundles,
    pub(in crate::command) vendor: Option<config::VendorConfig>,
    pub(in crate::command) pins: Pins,
    routes: Routes,
}

impl ProjectPackages {
    fn from_manifest(manifest: PathBuf, libraries: Vec<PathBuf>, pins: Pins) -> Self {
        Self {
            source: PackageSource::Manifest(manifest),
            libraries,
            dependencies: BTreeMap::new(),
            dependency_order: Vec::new(),
            assets: config::Assets::new(),
            bundles: config::Bundles::default(),
            vendor: None,
            pins,
            routes: Routes::default(),
        }
    }

    pub(in crate::command) fn config_dir(&self) -> Option<&Path> {
        match &self.source {
            PackageSource::Config(path) => path.parent(),
            PackageSource::Manifest(_) => None,
        }
    }
}

/// Only the `.npmrc` beside the config file is read; it routes the packages.
impl Paths for ProjectPackages {
    fn npmrc(&self) -> Option<PathBuf> {
        self.config_dir().map(Path::to_owned)
    }
}

/// The folder of a manifest: the nearest package.json is in it or above it.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct ManifestDirectory {
    dir: PathBuf,
}

impl Paths for ManifestDirectory {
    fn paths(&self) -> Vec<PathBuf> {
        self.dir.ancestors().map(|dir| dir.join("package.json")).collect()
    }
}

impl ManifestDirectory {
    /// The nearest package.json read: its folder is the library, and its
    /// dependencies are what the search starts from.
    fn nearest_library(read: Read<Self>) -> Result<ManifestRoots, error::Error> {
        let (Self { dir }, files) = read.into_parts();
        let (library, file) = dir
            .ancestors()
            .zip(files)
            .find(|(_, file)| matches!(file, File::Found { .. }))
            .ok_or_else(|| file::Error::Missing { path: dir.join("package.json") })?;
        let library = explicit_directory(library);
        let roots = add::library_roots(&library.display().to_string(), file)?;
        Ok(ManifestRoots { dir: library.to_owned(), roots })
    }
}

fn explicit_directory(dir: &Path) -> &Path {
    if dir.as_os_str().is_empty() { Path::new(".") } else { dir }
}

/// The library folder and what its package.json asks for, before its `.npmrc` is read.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct ManifestRoots {
    dir: PathBuf,
    roots: Requirements,
}

/// The `.npmrc` that routes the library's packages is the one in its folder.
impl Paths for ManifestRoots {
    fn npmrc(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

/// The library folder of a manifest, what its package.json asks for, and
/// the registries of the `.npmrc` in the folder.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub(in crate::command) struct ManifestPackage {
    dir: PathBuf,
    roots: Requirements,
    registries: Registries,
}

impl ManifestPackage {
    fn with_registries(read: Read<ManifestRoots>) -> Self {
        let (ManifestRoots { dir, roots }, _, registries) = read.into_parts_with_registries();
        Self { dir, roots, registries }
    }
}

impl Resolvable for ManifestPackage {
    fn requirements(&self) -> Requirements {
        self.roots.clone()
    }

    fn preferred_versions(&self) -> PreferredVersions {
        PreferredVersions::new()
    }

    fn registries(&self) -> &Registries {
        &self.registries
    }
}

/// The package.json nearest `manifest`, its dependencies resolved through the
/// registry as `sofi add` resolves a path library's: no lock of the library is read.
pub(in crate::command) fn resolve_manifest_dependencies<'w>(
    project: Project<'w>,
    manifest: &Path,
) -> Plan<'w, Resolved<ManifestPackage>, stage::Resolved> {
    let dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    project
        .ready(ManifestDirectory { dir }) //            pure:   the folder
        .read() //                                      effect: its package.json
        .try_map(ManifestDirectory::nearest_library) // pure:   the dependencies it asks for
        .read() //                                      effect: .npmrc in the folder
        .map(ManifestPackage::with_registries) //       pure:   the registries join the library
        .resolve() //                                   effect: packuments of the tree
}

/// The pins the search made for the library, as what `vendor` starts from.
pub(in crate::command) fn packages_from_resolution(
    resolved: Resolved<ManifestPackage>,
    manifest: PathBuf,
) -> ProjectPackages {
    let (ManifestPackage { dir, .. }, resolution) = resolved.into_parts();
    ProjectPackages::from_manifest(manifest, vec![dir], Pins::from(&resolution))
}

/// What is wrong with one path library of the config file.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
enum Problem {
    /// Its package.json is missing or is not text.
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(#[from] file::Error),
    /// Its package.json is not JSON, or lacks `name` or `customElements`.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Package(#[from] add::Error),
    /// The dependency key is not the package.json `name`.
    #[error("{} names {found}, not {name}", path.display())]
    #[diagnostic(code(SOFI0527))]
    NameMismatch {
        /// The dependency key.
        name: String,
        /// The package.json.
        path: PathBuf,
        /// Its `name`.
        found: String,
    },
}

/// A path library that cannot be used, and its entry in the config file.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("cannot use the entry {name} of {}", config.display())]
pub struct EntryError {
    config: PathBuf,
    name: String,
    #[source]
    #[diagnostic_source]
    problem: Problem,
}

/// Why the packages cannot be fetched.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// Path libraries that are not what their entries say.
    #[error("cannot use the path libraries of the config file")]
    #[diagnostic(code(SOFI0906))]
    Libraries {
        /// Every library that is wrong.
        #[related]
        problems: Vec<EntryError>,
    },
}

impl Paths for Fetch {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

impl Fetch {
    /// The config file read: its path libraries and its pins.
    fn read_config(read: Read<Self>) -> Result<Libraries, error::Error> {
        let (command, config, _, _) = read.into_config_parts();
        let (path, text) =
            config.ok_or(file::Error::Missing { path: command.config })?.into_text()?;
        let (entries, dependencies) = config::fetch_inputs(&path, &text)?;
        Ok(Libraries { config: path, entries, dependencies })
    }
}

/// The selected file and its entries before checking path libraries.
#[derive(Debug)]
struct Libraries {
    config: PathBuf,
    entries: config::FetchEntries,
    dependencies: BTreeMap<PackageName, config::Dependency>,
}

impl Paths for Libraries {
    fn paths(&self) -> Vec<PathBuf> {
        self.entries.libraries.iter().map(|(_, dir)| dir.join("package.json")).collect()
    }
}

impl EntryError {
    /// The entry `name` of `config`, if the package.json `file` of its library is wrong.
    fn check(config: &Path, name: &str, bundle: bool, file: File) -> Option<Self> {
        let problem = check_library(name, bundle, file).err()?;
        Some(Self { config: config.to_path_buf(), name: name.to_owned(), problem })
    }
}

/// The package.json of every library read: each names the entry it is under.
fn check_path_libraries(read: Read<Libraries>) -> Result<ProjectPackages, Error> {
    let (Libraries { config, entries, dependencies }, files) = read.into_parts();
    let config::FetchEntries { libraries, assets, bundles, dependency_order, vendor, pins, routes } =
        entries;
    let problems: Vec<EntryError> = libraries
        .iter()
        .zip(files)
        .filter_map(|((name, _), file)| {
            EntryError::check(&config, name.as_str(), bundles.files.contains_key(name), file)
        })
        .collect();
    let source = PackageSource::Config(config);
    let libraries = libraries.into_iter().map(|(_, library)| library).collect();
    problems
        .is_empty()
        .then_some(ProjectPackages {
            source,
            libraries,
            dependencies,
            dependency_order,
            assets,
            bundles,
            vendor,
            pins,
            routes,
        })
        .ok_or(Error::Libraries { problems })
}

/// Whether the package.json `file` of the library under the entry `name`
/// names itself `name` and has `customElements`.
fn check_library(name: &str, bundled: bool, file: File) -> Result<(), Problem> {
    let (path, text) = file.into_text()?;
    let package = add::package_json(&path, &text)?;
    let found = if bundled {
        package.name.as_ref().ok_or_else(|| add::Error::NoName { path: path.clone() })?
    } else {
        add::manifest_library_name(&path, &package)?
    }
    .to_string();
    (found == name).then_some(()).ok_or(Problem::NameMismatch {
        name: name.to_owned(),
        path,
        found,
    })
}

/// The packages to put into the cache, and the package.json they were asked by, if any.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub(in crate::command) struct FetchList {
    package_json_path: Option<PathBuf>,
    packages: Vec<Package>,
}

impl FetchList {
    /// The `.npmrc` read: each package with the registry that serves it.
    pub(in crate::command) fn from_config(read: Read<ProjectPackages>) -> Self {
        let (pinned, _, registries) = read.into_parts_with_registries();
        let packages = pinned_packages(&pinned.pins, &registries.with_routes(&pinned.routes));
        Self { package_json_path: None, packages }
    }

    /// The search of a library folder done: each pin with the registry that serves it.
    fn from_manifest(resolved: Resolved<ManifestPackage>) -> Self {
        let (ManifestPackage { dir, registries, .. }, resolution) = resolved.into_parts();
        let packages = pinned_packages(&Pins::from(&resolution), &registries);
        Self { package_json_path: Some(dir.join("package.json")), packages }
    }

    /// The packages are in the cache: a line for each one downloaded, then the
    /// summary: `[pins]: 1 fetched, 2 already cached`, none for no pins; for a
    /// library folder, the path of its package.json.
    fn report_downloads(fetched: &Fetched<Self>) -> Report {
        let Self { package_json_path, packages } = fetched.value();
        let outcomes = packages.iter().zip(fetched.outcomes());
        let (downloaded, cached): (Vec<_>, Vec<_>) =
            outcomes.partition(|(_, (_, outcome))| outcome.status == FetchStatus::Downloaded);
        let summary = format!("{} fetched, {} already cached", downloaded.len(), cached.len());
        let line = match package_json_path {
            None => (!packages.is_empty()).then(|| format!("[pins]: {summary}")),
            Some(path) => Some(format!("{}: {summary}", path.display())),
        };
        let fetched_lines = downloaded
            .iter()
            .map(|(package, _)| format!("fetched {} {}", package.id.name, package.id.version));
        Report { lines: fetched_lines.chain(line).collect(), ..Report::default() }
    }
}

impl Packages for FetchList {
    fn packages(&self) -> Vec<Package> {
        self.packages.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use miette::Diagnostic as _;
    use rstest::rstest;
    use sofi_types::{pin::Pin, range::Version};

    use crate::{
        TestResult,
        command::fetch::{EntryError, Error, Problem, ProjectPackages, check_library},
        error,
        file::{self, File},
    };

    fn package_json(text: &str) -> File {
        File::Found { path: "kit/package.json".into(), bytes: text.as_bytes().to_vec(), mode: None }
    }

    #[rstest]
    #[case::same_name(r#"{"name": "kit", "customElements": "c.json"}"#, None)]
    #[case::other_name(
        r#"{"name": "other", "customElements": "c.json"}"#,
        Some("kit/package.json names other, not kit")
    )]
    fn a_library_named_as_its_entry_passes_and_otherwise_names_both(
        #[case] json: &str,
        #[case] expected: Option<&str>,
    ) {
        let problem = check_library("kit", false, package_json(json)).err();
        assert_eq!(problem.map(|error| error.to_string()).as_deref(), expected);
    }

    #[test]
    fn path_library_errors_keep_their_own_codes_under_the_fetch_summary() {
        let path = Path::new("sofi.toml");
        let problems = [
            r#"{"name":"other","customElements":"c.json"}"#,
            r#"{"customElements":"c.json"}"#,
            "{}",
            "!",
        ]
        .map(|text| EntryError::check(path, "kit", false, package_json(text)).unwrap());
        let error = error::Error::from(Error::Libraries { problems: problems.into() });
        assert_eq!(error.code().unwrap().to_string(), "SOFI0906");
        assert!(error.related().unwrap().all(|entry| entry.code().is_none()));
        let codes = error
            .related()
            .unwrap()
            .map(|entry| entry.diagnostic_source().unwrap().code().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(codes, ["SOFI0527", "SOFI0902", "SOFI0528", "SOFI0526"]);
    }

    #[test]
    fn a_library_without_package_json_does_not_exist() {
        let missing = File::Missing { path: "kit/package.json".into() };
        assert!(matches!(
            check_library("kit", false, missing).err(),
            Some(Problem::File(file::Error::Missing { .. }))
        ));
    }

    #[test]
    fn every_pin_is_a_package_to_fetch() -> TestResult {
        let pin = Pin {
            version: Version::parse("1.0.0")?,
            integrity: "sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?,
        };
        let pinned = ProjectPackages::from_manifest(
            "app/custom-elements.json".into(),
            Vec::new(),
            [("kit".parse()?, pin)].into_iter().collect(),
        );
        assert_eq!(pinned.pins.iter().count(), 1);
        Ok(())
    }
}
