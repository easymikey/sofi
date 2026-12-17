//! What a command is to the plan: a value that plans itself over a project.

pub(crate) mod add;
pub(crate) mod audit;
pub(crate) mod diff;
pub(crate) mod fetch;
pub(crate) mod generate;
pub(crate) mod init;
pub(crate) mod lint;
pub(crate) mod outdated;
pub(crate) mod pins;
pub(crate) mod prune;
pub(crate) mod registry;
pub(crate) mod remove;
mod scaffold;
pub(crate) mod sync;
pub(crate) mod update;
pub(crate) mod vendor;
pub(crate) mod why;

pub use vendor::Error as VendorError;

use alloc::collections::BTreeSet;
use core::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::{
    config::{Config, ConfigDocument, Error::NoDependencies, Problem, Source},
    error,
    file::{self, File, Paths},
    npmrc::Registries,
    package_name::PackageName,
    plan::{
        Plan, Project, Resolvable,
        answer::{Read, Resolved},
        stage,
    },
    report::{Format, Report, Write},
    resolve::{self, Packuments, PreferredVersions, Requirement, Requirements},
};

/// What a command could not do: the head line, with the error of the
/// command's own pure steps as its cause. A command with an error of its own
/// adds one variant here; the variant makes that error an `error::Error` at
/// every `try_map`, and its help is found through `#[diagnostic_source]`.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// `sofi add`.
    #[error("cannot add the library")]
    Add(
        #[from]
        #[diagnostic_source]
        add::Error,
    ),
    /// `sofi gen`.
    #[error("cannot generate the code")]
    Generate(
        #[from]
        #[diagnostic_source]
        generate::Error,
    ),
    /// `sofi init`: its errors keep the words of the command's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Init(#[from] init::Error),
    /// `sofi lint`: its errors keep the words of the file's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Lint(#[from] lint::Error),
    /// `sofi diff`: its errors keep the words of the command's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Diff(#[from] diff::Error),
    /// `sofi fetch`: its errors keep the words of the command's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Fetch(#[from] fetch::Error),
    /// `sofi outdated`.
    #[error("cannot say what is outdated")]
    Outdated(
        #[from]
        #[diagnostic_source]
        outdated::Error,
    ),
    /// `sofi remove`.
    #[error("cannot remove the library")]
    Remove(
        #[from]
        #[diagnostic_source]
        remove::Error,
    ),
    /// `sofi sync`: its errors keep the words of the command's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Sync(#[from] sync::Error),
    /// `sofi update`: its errors keep the words of the command's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Update(#[from] update::Error),
    /// `sofi vendor`: its errors keep the words of the command's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Vendor(#[from] vendor::Error),
    /// `sofi why`.
    #[error("cannot say why the package is there")]
    Why(
        #[from]
        #[diagnostic_source]
        why::Error,
    ),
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

/// Commands that require an existing document, including its validated pins.
fn document<C: Paths>(
    read: Read<C>,
) -> Result<(C, String, ConfigDocument, Registries), error::Error> {
    let (command, file, _, registries) = read.into_config_parts();
    let (path, text) = file
        .ok_or_else(|| file::Error::Missing {
            path: command.config().map(Path::to_owned).unwrap_or_default(),
        })?
        .into_text()?;
    let doc = ConfigDocument::parse(&path, &text)?;
    Ok((command, text, doc, registries))
}

/// The keys and directories of the path libraries whose package.json files are needed.
#[derive(Debug)]
pub(crate) struct PathLibraries {
    directories: Vec<(String, String)>,
}

/// The requirements read from each path library, in config entry order.
#[derive(Debug)]
pub(crate) struct LibraryRequirements {
    requirements_by_library: Vec<(String, Requirements)>,
}

impl PathLibraries {
    /// The path libraries of `doc`.
    pub(crate) fn from_config(doc: &ConfigDocument) -> Result<Self, error::Error> {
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
    fn with_config(
        doc: &ConfigDocument,
        registries: Registries,
        replacing: Option<&str>,
    ) -> Result<(Self, Config), error::Error> {
        let removed = replacing
            .filter(|key| doc.contains_dependency(key))
            .map(|key| doc.clone().without_dependency(key))
            .transpose()?;
        let libraries = Self::from_config(removed.as_ref().unwrap_or(doc))?;
        // Removing the last dotted key can also remove its implicit table on disk.
        let entries = match removed {
            Some(edited) => crate::config::read_file(edited.path(), &edited.text()),
            None => doc.entries_for_resolution(None),
        };
        let config = match entries {
            Ok((dir, file)) => Config::from_entries(dir, file, registries),
            Err(problems) => match problems.as_slice() {
                [Problem::File(NoDependencies { .. })] => doc.empty_config(registries),
                _ => return Err(problems.into()),
            },
        };
        Ok((libraries, config))
    }

    /// The package.json of each library read, in config entry order.
    pub(crate) fn with_package_files(
        self,
        files: Vec<File>,
    ) -> Result<LibraryRequirements, error::Error> {
        let requirements_by_library = self
            .directories
            .into_iter()
            .zip(files)
            .map(|((key, dir), file)| Ok((key, add::library_roots(&dir, file)?)))
            .collect::<Result<_, error::Error>>()?;
        Ok(LibraryRequirements { requirements_by_library })
    }

    /// The package.json still to read, below `dir`.
    pub(crate) fn paths(&self, dir: &Path) -> Vec<PathBuf> {
        self.directories.iter().map(|(_, library)| dir.join(library).join("package.json")).collect()
    }
}

impl LibraryRequirements {
    /// The requirements of `config`, then `additional_requirements`, then those of the libraries.
    pub(crate) fn requirements(
        &self,
        config: &Config,
        additional_requirements: &[(PackageName, Requirement)],
    ) -> Requirements {
        let library_requirements = self
            .requirements_by_library
            .iter()
            .flat_map(|(_, requirements)| requirements.iter().cloned());
        config
            .requirements()
            .iter()
            .cloned()
            .chain(additional_requirements.iter().cloned())
            .chain(library_requirements)
            .collect()
    }
}

/// A config and its path libraries, with the data the command needs after
/// resolution. The libraries' `package.json` files are read before resolving.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
pub(crate) struct ProjectRoots<T, L = LibraryRequirements> {
    pub(crate) config: Config,
    libraries: L,
    pub(crate) command_data: T,
}

impl<T> ProjectRoots<T, PathLibraries> {
    /// Audit and prune require a complete config before collecting path libraries.
    fn load<C: Paths>(
        read: Read<C>,
        data: impl FnOnce(ConfigDocument) -> T,
    ) -> Result<Self, error::Error> {
        let (_, text, doc, registries) = document(read)?;
        let (dir, entries) = doc.entries_for_resolution(Some(&text))?;
        let config = Config::from_entries(dir, entries, registries);
        Ok(Self::new(config, PathLibraries::from_config(&doc)?, data(doc)))
    }

    /// `config`, whose path libraries are `libraries`, with `command_data`.
    pub(crate) const fn new(config: Config, libraries: PathLibraries, command_data: T) -> Self {
        Self { config, libraries, command_data }
    }

    /// The package.json of the path libraries read: their dependencies join the requirements.
    pub(crate) fn with_library_requirements(
        read: Read<Self>,
    ) -> Result<ProjectRoots<T>, error::Error> {
        let (roots, files) = read.into_parts();
        Ok(ProjectRoots {
            config: roots.config,
            libraries: roots.libraries.with_package_files(files)?,
            command_data: roots.command_data,
        })
    }
}

impl<T> Paths for ProjectRoots<T, PathLibraries> {
    fn paths(&self) -> Vec<PathBuf> {
        self.libraries.paths(self.config.dir())
    }
}

/// Only add and update change the usual requirements or pin preferences.
trait RootPolicy {
    fn additional_requirements(&self) -> &[(PackageName, Requirement)] {
        &[]
    }

    fn preferred_versions(&self, config: &Config) -> PreferredVersions {
        config.preferred_versions().clone()
    }

    fn preferred_versions_for_tree(
        &self,
        config: &Config,
        _packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        ControlFlow::Break(Ok(self.preferred_versions(config)))
    }
}

impl RootPolicy for () {}
impl RootPolicy for ConfigDocument {}

fn resolve_project<C: Paths, T: RootPolicy>(
    project: Project<'_>,
    command: C,
    load: impl FnOnce(Read<C>) -> Result<ProjectRoots<T, PathLibraries>, error::Error>,
) -> Plan<'_, Resolved<ProjectRoots<T>>, stage::Resolved> {
    project
        .ready(command)
        .read()
        .try_map(load)
        .read()
        .try_map(ProjectRoots::with_library_requirements)
        .resolve()
}

impl<T: RootPolicy> Resolvable for ProjectRoots<T> {
    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, self.command_data.additional_requirements())
    }

    fn preferred_versions(&self) -> PreferredVersions {
        self.command_data.preferred_versions(&self.config)
    }

    fn preferred_versions_for_tree(
        &self,
        packuments: &Packuments,
    ) -> ControlFlow<Result<PreferredVersions, resolve::Error>, BTreeSet<PackageName>> {
        self.command_data.preferred_versions_for_tree(&self.config, packuments)
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}
