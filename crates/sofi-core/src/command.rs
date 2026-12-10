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

use std::path::{Path, PathBuf};

use crate::{
    config::{Config, ConfigDocument, Source},
    error,
    file::{File, Paths},
    npmrc::Registries,
    package_name::PackageName,
    plan::{Plan, Project, Resolvable, answer::Read},
    report::{Format, Report, Write},
    resolve::{PreferredVersions, Requirement, Requirements},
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

/// The keys and directories of the path libraries whose package.json files are needed.
#[derive(Debug, Default)]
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
            .dependencies()
            .map_err(|problems| error::Error::Config { problems })?
            .into_iter()
            .filter_map(|(key, source)| match source {
                Source::Path(dir) => Some((key, dir)),
                Source::Registry(_) => None,
            })
            .collect();
        Ok(Self { directories })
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

impl<T> Resolvable for ProjectRoots<T, LibraryRequirements> {
    fn requirements(&self) -> Requirements {
        self.libraries.requirements(&self.config, &[])
    }

    fn preferred_versions(&self) -> PreferredVersions {
        self.config.preferred_versions().clone()
    }

    fn registries(&self) -> &Registries {
        self.config.registries()
    }
}
