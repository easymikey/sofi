//! Command plans for a project.

pub(crate) mod add;
pub(crate) mod audit;
pub(crate) mod diff;
pub(crate) mod fetch;
pub(crate) mod generate;
pub(crate) mod init;
pub(crate) mod lint;
pub(crate) mod outdated;
mod pinned;
pub(crate) mod pins;
pub(crate) mod prune;
pub(crate) mod registry;
pub(crate) mod remove;
mod scaffold;
pub(crate) mod sync;
pub(crate) mod update;
pub(crate) mod vendor;
pub(crate) mod why;

use alloc::collections::BTreeSet;
use core::ops::ControlFlow;
use std::path::{Path, PathBuf};

use sofi_types::{package_name::PackageName, pin::Pins};
pub use vendor::Error as VendorError;

use crate::{
    config::{self, Config, ConfigDocument, Error::NoDependencies, Problem, Source},
    error,
    fetch::FetchStatus,
    file::{self, File, Paths},
    npmrc::Registries,
    plan::{
        Plan, Project, Resolvable,
        answer::{Fetched, Read, Resolved},
        stage,
    },
    report::{Format, Report, Write},
    resolve::{self, Packuments, PreferredVersions, Requirement, Requirements},
};

/// What a command could not do: the head line, with the error of the
/// command's own pure steps as its cause. A command with an error of its own
/// adds one variant here; the variant makes that error an `error::Error` at
/// every `try_map`, and its help is found through its diagnostic source.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// `sofi add`.
    #[error("cannot add the library")]
    Add(#[from] add::Error),
    /// `sofi gen`.
    #[error("cannot generate the code")]
    Generate(#[from] generate::libraries::Error),
    /// `sofi init`: its errors keep the words of the command's own.
    #[error(transparent)]
    Init(#[from] init::Error),
    /// `sofi lint`: its errors keep the words of the file's own.
    #[error(transparent)]
    Lint(#[from] lint::Error),
    /// `sofi diff`: its errors keep the words of the command's own.
    #[error(transparent)]
    Diff(#[from] diff::Error),
    /// `sofi fetch`: its errors keep the words of the command's own.
    #[error(transparent)]
    Fetch(#[from] fetch::Error),
    /// `sofi outdated`.
    #[error("cannot say what is outdated")]
    Outdated(#[from] outdated::Error),
    /// `sofi remove`.
    #[error("cannot remove the library")]
    Remove(#[from] remove::Error),
    /// `sofi sync`: its errors keep the words of the command's own.
    #[error(transparent)]
    Sync(#[from] sync::Error),
    /// A required or failed `sofi update`.
    #[error(transparent)]
    Update(#[from] update::Error),
    /// `sofi vendor`: its errors keep the words of the command's own.
    #[error(transparent)]
    Vendor(#[from] vendor::Error),
    /// `sofi why`.
    #[error("cannot say why the package is there")]
    Why(#[from] why::Error),
}

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Add(inner) => Details::default().caused_by(inner),
            Self::Generate(inner) => Details::default().caused_by(inner),
            Self::Init(inner) => inner.details(),
            Self::Lint(inner) => inner.details(),
            Self::Diff(inner) => inner.details(),
            Self::Fetch(inner) => inner.details(),
            Self::Outdated(inner) => Details::default().caused_by(inner),
            Self::Remove(inner) => Details::default().caused_by(inner),
            Self::Sync(inner) => inner.details(),
            Self::Update(inner) => inner.details(),
            Self::Vendor(inner) => inner.details(),
            Self::Why(inner) => Details::default().caused_by(inner),
        }
    }
}

// Not recommended: a type that is no error of sofi is refused in the words
// of `error::Fault`, not as a missing `From` of this enum.
#[diagnostic::do_not_recommend]
impl<E: Into<Error>> From<E> for error::Error {
    fn from(fault: E) -> Self {
        Self::Command(fault.into())
    }
}

/// A command: the plan it makes of a project, and how it reports and writes.
///
/// A command's body names no value: it chains steps and ends with
/// `.report()` or `.then::<C>()`.
///
/// # Examples
///
/// ```
/// # use sofi_core::{Command, Plan, Project, report::Report};
/// struct Nothing;
///
/// impl Command for Nothing {
///     fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
///         project
///             .ready(Report::default())
///             .report()
///     }
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a command",
    label = "`then::<C>()` and a plan's command name a type with `impl Command`",
    note = "a command is a struct with `fn plan(self, project: Project) -> Plan<Report>`"
)]
pub trait Command {
    /// The plan of the command over `project`.
    fn plan(self, project: Project<'_>) -> Plan<'_, Report>;

    /// How its lines are laid out; `--format`.
    fn format(&self) -> Format {
        Format::Text
    }

    /// Whether the report's files are written or only told; `--dry-run`.
    fn write(&self) -> Write {
        Write::Apply
    }
}

/// Commands whose first read needs just the project config and its registry settings.
macro_rules! registry_config_paths {
    ($($command:ty),+) => {
        $(
            impl Paths for $command {
                fn config(&self) -> Option<&Path> {
                    Some(&self.config)
                }

                fn npmrc(&self) -> Option<PathBuf> {
                    Some(self.config.parent().map(Path::to_path_buf).unwrap_or_default())
                }
            }
        )+
    };
}

registry_config_paths!(audit::Audit, prune::Prune, remove::Remove, update::Update, why::Why);

/// External `sofi.lock` state for a `Cargo.toml` project without inline pins.
#[derive(Debug, Clone)]
pub(in crate::command) struct Lockfile {
    pub(in crate::command) path: PathBuf,
    pub(in crate::command) text: String,
    pub(in crate::command) pins: Pins,
}

impl Lockfile {
    pub(in crate::command) fn read(file: Option<File>) -> Result<Option<Self>, error::Error> {
        file.map(parse_lockfile_entry).transpose()
    }

    pub(in crate::command) fn read_pins(file: Option<File>) -> Result<Option<Pins>, error::Error> {
        file.filter(|candidate| matches!(candidate, File::Found { .. }))
            .map(parse_found_lock_pins)
            .transpose()
    }

    pub(in crate::command) fn edit(
        self,
        pins: &Pins,
    ) -> Result<Option<(PathBuf, String)>, config::Error> {
        let formatted = config::format_lockfile(&self.text, pins)?;
        Ok((formatted != self.text).then_some((self.path, formatted)))
    }
}

fn parse_lockfile_entry(file: File) -> Result<Lockfile, error::Error> {
    let missing = matches!(file, File::Missing { .. });
    let (path, text) = file.into_text_or_empty()?;
    let pins = if missing { Pins::default() } else { config::read_lockfile(&path, &text)? };
    Ok(Lockfile { path, text, pins })
}

fn parse_found_lock_pins(file: File) -> Result<Pins, error::Error> {
    let (path, text) = file.into_text()?;
    Ok(config::read_lockfile(&path, &text)?)
}

/// Commands that require an existing document, including its validated pins.
fn config_with_external_pins(
    dir: PathBuf,
    mut file: config::ConfigEntries,
    registries: Registries,
    external_pins: Option<&Pins>,
) -> Config {
    file.pins = external_pins.cloned().unwrap_or(file.pins);
    Config::from_entries(dir, file, registries)
}

fn read_document<C: Paths>(
    read: Read<C>,
) -> Result<(C, String, ConfigDocument, Option<Lockfile>, Registries), error::Error> {
    let (command, file, lockfile, _, registries) = read.into_config_and_lock_parts();
    let (path, text) = file
        .ok_or_else(|| file::Error::Missing {
            path: command.config().map(Path::to_owned).unwrap_or_default(),
        })?
        .into_text()?;
    let doc = ConfigDocument::parse(&path, &text)?;
    let lockfile = Lockfile::read(lockfile)?;
    Ok((command, text, doc, lockfile, registries))
}

/// The keys and directories of the path libraries whose package.json files are needed.
#[derive(Debug)]
struct PathLibraries {
    directories: Vec<(String, String)>,
}

/// The requirements read from each path library, in config entry order.
#[derive(Debug)]
struct LibraryRequirements {
    by_entry: Vec<(String, Requirements)>,
}

impl PathLibraries {
    /// The path libraries of `doc`.
    fn from_config(doc: &ConfigDocument) -> Result<Self, error::Error> {
        let directories = doc
            .dependencies()?
            .into_iter()
            .filter_map(|(key, source)| match source {
                Source::Path(dir) => Some((key, dir)),
                Source::Registry(_) => None,
            })
            .collect();
        Ok(Self { directories })
    }

    /// Add, why and update accept a config with no dependencies table.
    fn for_resolution(
        doc: &ConfigDocument,
        registries: Registries,
        replacing: Option<&str>,
        external_pins: Option<&Pins>,
    ) -> Result<(Self, Config), error::Error> {
        let removed = replacing
            .filter(|key| doc.contains_dependency(key))
            .map(|key| doc.clone().without_dependency(key))
            .transpose()?;
        let libraries = Self::from_config(removed.as_ref().unwrap_or(doc))?;
        // Removing the last dotted key can also remove its implicit table on disk.
        let entries = match removed {
            Some(edited) => config::read_file(edited.path(), &edited.text()),
            None => doc.entries_for_resolution(None),
        };
        let config = match entries {
            Ok((dir, file)) => config_with_external_pins(dir, file, registries, external_pins),
            Err(problems) => match problems.as_slice() {
                [Problem::File(NoDependencies { .. })] => doc.empty_config(registries),
                _ => return Err(problems.into()),
            },
        };
        Ok((libraries, config))
    }

    /// The package.json of each library read, in config entry order.
    fn read_requirements(self, files: Vec<File>) -> Result<LibraryRequirements, error::Error> {
        let by_entry = self
            .directories
            .into_iter()
            .zip(files)
            .map(|((key, dir), file)| Ok((key, add::library_roots(&dir, file)?)))
            .collect::<Result<_, error::Error>>()?;
        Ok(LibraryRequirements { by_entry })
    }

    /// The package.json still to read, below `dir`.
    fn paths(&self, dir: &Path) -> Vec<PathBuf> {
        self.directories.iter().map(|(_, library)| dir.join(library).join("package.json")).collect()
    }
}

impl LibraryRequirements {
    /// The requirements of `config`, then `additional`, then those of the libraries.
    fn project_requirements(
        &self,
        config: &Config,
        additional: &[(PackageName, Requirement)],
    ) -> Requirements {
        let library_requirements =
            self.by_entry.iter().flat_map(|(_, requirements)| requirements.iter().cloned());
        config
            .requirements()
            .iter()
            .cloned()
            .chain(additional.iter().cloned())
            .chain(library_requirements)
            .collect()
    }
}

/// A config and its path libraries, with the data the command needs after
/// resolution. The libraries' `package.json` files are read before resolving.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct ProjectRoots<Policy, Libraries = LibraryRequirements> {
    config: Config,
    libraries: Libraries,
    policy: Policy,
}

impl<Policy> ProjectRoots<Policy, PathLibraries> {
    /// `config`, whose path libraries are `libraries`, with `policy`.
    const fn new(config: Config, libraries: PathLibraries, policy: Policy) -> Self {
        Self { config, libraries, policy }
    }

    /// The package.json of the path libraries read: their dependencies join the requirements.
    fn read_libraries(read: Read<Self>) -> Result<ProjectRoots<Policy>, error::Error> {
        let (roots, files) = read.into_parts();
        Ok(ProjectRoots {
            config: roots.config,
            libraries: roots.libraries.read_requirements(files)?,
            policy: roots.policy,
        })
    }
}

impl<Policy> Paths for ProjectRoots<Policy, PathLibraries> {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

/// Only add and update change the usual requirements or pin preferences.
trait ResolutionPolicy {
    fn additional_requirements(&self) -> &[(PackageName, Requirement)] {
        &[]
    }

    fn preferred_versions(&self, config: &Config) -> PreferredVersions {
        config.preferred_versions().clone()
    }

    fn preferred_versions_for_tree(
        &self,
        config: &Config,
        _libraries: &LibraryRequirements,
        _packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        ControlFlow::Break(Ok(self.preferred_versions(config)))
    }
}

impl ResolutionPolicy for () {}
impl ResolutionPolicy for ConfigDocument {}

fn resolve_project<C: Paths, Policy: ResolutionPolicy>(
    project: Project<'_>,
    command: C,
    roots_from_config: impl FnOnce(Read<C>) -> Result<ProjectRoots<Policy, PathLibraries>, error::Error>,
) -> Plan<'_, Resolved<ProjectRoots<Policy>>, stage::Resolved> {
    project
        .ready(command)
        .read()
        .try_map(roots_from_config)
        .read()
        .try_map(ProjectRoots::read_libraries)
        .resolve()
}

impl<Policy: ResolutionPolicy> Resolvable for ProjectRoots<Policy> {
    fn requirements(&self) -> Requirements {
        self.libraries.project_requirements(&self.config, self.policy.additional_requirements())
    }

    fn preferred_versions(&self) -> PreferredVersions {
        self.policy.preferred_versions(&self.config)
    }

    fn preferred_versions_for_tree(
        &self,
        packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        self.policy.preferred_versions_for_tree(&self.config, &self.libraries, packuments)
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}

/// Progress lines shared by `add` and `update`, followed by the download and cache counts.
fn download_progress<T>(fetched: &Fetched<T>, pins: &Pins) -> Vec<String> {
    let total = fetched.outcomes().len();
    let downloaded: Vec<&PackageName> = fetched
        .outcomes()
        .iter()
        .filter(|(_, package)| package.status == FetchStatus::Downloaded)
        .map(|(name, _)| name)
        .collect();
    let summary = (total > 0).then(|| {
        let cached = total.saturating_sub(downloaded.len());
        format!("[pins]: {} fetched, {cached} already cached", downloaded.len())
    });
    let lines = downloaded
        .iter()
        .filter_map(|name| Some(format!("fetched {name} {}", pins.get(*name)?.version)));
    lines.chain(summary).collect()
}
