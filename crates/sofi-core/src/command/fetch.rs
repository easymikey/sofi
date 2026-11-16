//! `sofi fetch`: the packages of `[pins]`, or those a library's
//! package-lock.json names for a manifest given as a flag, into the cache that
//! `sofi gen` reads types from; `add`, `update` and `init` fetch through it.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    command::{Command, add},
    config, error,
    fetch::{Fresh, Package, Packages},
    file::{self, File, Paths},
    lock::{Locked, Origin},
    package::{PackageName, Pin},
    plan::{
        Plan, Project,
        answer::{Fetched, Read, Routed},
        stage::Loaded,
    },
    report::Report,
};

/// Downloads the pinned packages into the cache.
#[derive(Debug, Clone, clap::Args)]
pub struct Fetch {
    /// The library's custom-elements.json; its package-lock.json is the nearest one above it [default: the `[pins]` of the config file]
    #[arg(long)]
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
        pinned(project, self)
            .routes() //            effect: .npmrc beside the lock or the config file
            .map(Wanted::of) //     pure:   the routes -> the packages to put into the cache
            .fetch() //             effect: tarballs into the cache
            .map(Wanted::told) //   pure:   Fetched<Wanted> -> the lines
            .report() //            pure:   the lines -> Report
    }
}

/// The packages of the lock above `manifest`, else those the `[pins]` of the
/// config file name, each path library of it checked.
fn pinned(project: Project<'_>, fetch: Fetch) -> Plan<'_, Locked, Loaded> {
    match &fetch.manifest {
        Some(manifest) => project.lock(manifest),
        None => project
            .ready(fetch) //               pure:   the flags
            .read() //                    effect: the config file
            .try_map(Fetch::libraries) // pure: its path libraries and pins
            .read() //                    effect: the package.json of every path library
            .try_map(Libraries::checked), // pure: each is named as its entry
    }
}

/// What is wrong with one path library of the config file.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Problem {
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
pub struct Entry {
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
    Libraries {
        /// Every library that is wrong.
        #[related]
        problems: Vec<Entry>,
    },
}

impl Paths for Fetch {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }
}

impl Fetch {
    /// The config file read: its path libraries and its pins.
    fn libraries(read: Read<Self>) -> Result<Libraries, error::Error> {
        let (reading, files) = read.into_parts();
        let missing = || file::Error::Missing { path: reading.config.clone() };
        let (path, text) = files.into_iter().next().ok_or_else(missing)?.found()?;
        let (entries, pins) = config::fetch_entries(&path, &text)
            .map_err(|problems| error::Error::Config { problems })?;
        Ok(Libraries { config: path, entries, pins })
    }
}

/// The path libraries of a config file, to check, and its pins.
#[derive(Debug)]
struct Libraries {
    config: PathBuf,
    entries: Vec<(String, PathBuf)>,
    pins: BTreeMap<PackageName, Pin>,
}

impl Paths for Libraries {
    fn paths(&self) -> Vec<PathBuf> {
        self.entries.iter().map(|(_, dir)| dir.join("package.json")).collect()
    }
}

impl Entry {
    /// The entry `name` of `config`, if the package.json `file` of its library is wrong.
    fn of(config: &Path, name: &str, file: File) -> Option<Self> {
        let problem = named(name, file).err()?;
        Some(Self { config: config.to_path_buf(), name: name.to_owned(), problem })
    }
}

impl Libraries {
    /// The package.json of every library read: each names the entry it is under.
    fn checked(read: Read<Self>) -> Result<Locked, Error> {
        let (Self { config, entries, pins }, files) = read.into_parts();
        let problems: Vec<Entry> = entries
            .iter()
            .zip(files)
            .filter_map(|((name, _), file)| Entry::of(&config, name, file))
            .collect();
        let dir = config.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        problems.is_empty().then(|| Locked::pinned(dir, pins)).ok_or(Error::Libraries { problems })
    }
}

/// Whether the package.json `file` of a library names it `name`, the key of
/// its entry; it must have `customElements` too.
fn named(name: &str, file: File) -> Result<(), Problem> {
    let (path, text) = file.found()?;
    let package = add::json(&path, &text)?;
    let found = add::library_name(&path, &package)?;
    (found == name).then_some(()).ok_or(Problem::NameMismatch {
        name: name.to_owned(),
        path,
        found,
    })
}

/// The packages to put into the cache, and where they came from.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Wanted {
    origin: Origin,
    packages: Vec<Package>,
}

impl Wanted {
    /// The routes read: each package with the registry that serves it.
    fn of(routed: Routed<Locked>) -> Self {
        let (locked, routing) = routed.into_parts();
        let packages = locked
            .entries()
            .iter()
            .map(|(name, version, check)| Package {
                name: name.clone(),
                version: version.clone(),
                route: routing.of(name),
                check: check.clone(),
            })
            .collect();
        Self { origin: locked.origin().clone(), packages }
    }

    /// The packages are in the cache: a line for each one downloaded, then the
    /// summary: `[pins]: 1 fetched, 2 already cached`, none for no pins; for a
    /// lock, its path.
    fn told(fetched: Fetched<Self>) -> Report {
        let fresh: Vec<Fresh> = fetched.unpacked().iter().map(|(_, it)| it.fresh).collect();
        let Self { origin, packages } = fetched.into_value();
        let (downloaded, cached): (Vec<_>, Vec<_>) =
            packages.iter().zip(fresh).partition(|(_, fresh)| *fresh == Fresh::Downloaded);
        let summary = format!("{} fetched, {} already cached", downloaded.len(), cached.len());
        let line = match origin {
            Origin::Pins => (!packages.is_empty()).then(|| format!("[pins]: {summary}")),
            Origin::Lock(lock) => Some(format!("{}: {summary}", lock.display())),
        };
        let fetched_lines = downloaded
            .iter()
            .map(|(package, _)| format!("fetched {} {}", package.name, package.version));
        Report { lines: fetched_lines.chain(line).collect(), ..Report::default() }
    }
}

impl Packages for Wanted {
    fn packages(&self) -> Vec<Package> {
        self.packages.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn core::error::Error>>;

    fn package_json(text: &str) -> File {
        File::Found { path: "kit/package.json".into(), bytes: text.as_bytes().to_vec(), mode: None }
    }

    #[test]
    fn a_library_named_as_its_entry_passes() -> TestResult {
        let file = package_json(r#"{"name": "kit", "customElements": "c.json"}"#);
        Ok(named("kit", file)?)
    }

    #[test]
    fn a_library_named_otherwise_names_both() {
        let file = package_json(r#"{"name": "other", "customElements": "c.json"}"#);
        let error = named("kit", file).err();
        assert_eq!(
            error.map(|error| error.to_string()),
            Some("kit/package.json names other, not kit".to_owned())
        );
    }

    #[test]
    fn a_library_without_package_json_does_not_exist() {
        let missing = File::Missing { path: "kit/package.json".into() };
        assert!(matches!(named("kit", missing), Err(Problem::File(file::Error::Missing { .. }))));
    }

    #[test]
    fn every_pin_is_a_package_to_fetch() -> TestResult {
        let pin = Pin {
            version: crate::package::Version::parse("1.0.0")?,
            integrity: "sha512-x".try_into()?,
        };
        let locked = Locked::pinned("app".into(), [("kit".try_into()?, pin)].into_iter().collect());
        assert_eq!(locked.entries().len(), 1);
        assert_eq!(locked.origin(), &Origin::Pins);
        Ok(())
    }
}
