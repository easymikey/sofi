//! The contract between a dependency command's pure core and the shell: the
//! requests a core makes, the answers it gets, and how a run ends.

use std::path::PathBuf;

use super::{
    config_file::{self, Pin},
    init::{Answer, PromptFailure, Question},
    npmrc::{self, Routes},
    registry::{self, Packument},
    resolve,
    types::{PackageName, ParseError, RegistryUrl, TarballUrl, Version},
};
use crate::error::{Error as JobError, Nested};

/// One request of a core to the shell.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cmd {
    /// A file's text; a missing file answers None.
    Read(PathBuf),
    /// Load the `.npmrc` of this directory over `~/.npmrc`; the shell keeps
    /// the tokens.
    LoadNpmrc(PathBuf),
    Packument {
        name: PackageName,
        registry: RegistryUrl,
    },
    /// Whether the cache holds the package with its pin's integrity.
    Cached(Package),
    /// The package.json of a cached package, answered as a [`Msg::Read`]; a
    /// package the cache lacks answers `None`.
    ReadPackageJson(Package),
    /// Download (with the token of the URL), verify and unpack; skipped when
    /// the package is already cached.
    Install {
        package: Package,
        tarball: TarballUrl,
    },
    /// The nearest package-lock.json above this manifest.
    FindLock(PathBuf),
    /// A question to the person at the terminal (`sofi init` only).
    Ask(Question),
    /// The element changes `sofi diff` prints between two cached pins of a
    /// package, each read only when it holds its pin's integrity.
    CompareElements {
        name: PackageName,
        old: Pin,
        new: Pin,
    },
}

/// The shell's answer to the last [`Cmd`].
#[derive(Debug)]
pub(crate) enum Msg {
    Read(Result<Option<String>, Failure>),
    Npmrc(Result<Routes, npmrc::Error>),
    Packument(Result<Packument, registry::Error>),
    /// Whether the package is in the cache with its pin's integrity.
    Cached(bool),
    Installed(Result<Installed, registry::Error>),
    Lock(Result<Option<PathBuf>, Failure>),
    /// The lines of the element changes, or why they were not compared.
    Compared(Result<Vec<String>, Vec<Uncompared>>),
    Answered(Answer),
    /// The question could not be answered.
    Unanswered(PromptFailure),
}

/// Why the elements of two pins of a package were not compared.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Uncompared {
    /// The cache lacks the pin, or holds it with another integrity.
    #[error("{name} {version} is not in the cache")]
    #[diagnostic(help("run sofi fetch"))]
    NotCached { name: PackageName, version: Version },
    #[error("cannot read the package.json of {name} {version}")]
    PackageJson {
        name: PackageName,
        version: Version,
        #[source]
        source: std::io::Error,
    },
    #[error("{name} {version} has no customElements")]
    NoCustomElements { name: PackageName, version: Version },
    /// A manifest of the pins cannot be read or described.
    #[error(transparent)]
    Elements(sofi_codegen::Error),
}

/// A pinned package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub(crate) name: PackageName,
    pub(crate) pin: Pin,
}

/// How an `Install` went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Installed {
    Downloaded,
    AlreadyCached,
}

/// What went wrong with a file, as its kind alone (`permission denied`), so
/// no `(os error 13)` reaches the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct IoCause(pub(crate) std::io::ErrorKind);

/// The shell's answer to a [`Cmd::Read`], a write or a [`Cmd::FindLock`]
/// that failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Failure {
    #[error("cannot read {}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        cause: IoCause,
    },
    #[error("cannot write {}", path.display())]
    Write {
        path: PathBuf,
        #[source]
        cause: IoCause,
    },
    #[error("cannot find the folder of {}", path.display())]
    Locate {
        path: PathBuf,
        #[source]
        cause: IoCause,
    },
}

/// A whole file to write, replacing what is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Write {
    pub(crate) path: PathBuf,
    pub(crate) text: String,
}

/// The view of a finished run: files to write, in order, then lines to
/// print, and what it made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome<D> {
    pub(crate) writes: Vec<Write>,
    pub(crate) say: Vec<String>,
    pub(crate) done: D,
}

/// The next step of a core: one request, with lines to print now, or the end.
#[derive(Debug)]
pub(crate) enum Next<M, T, E> {
    Run { model: M, say: Vec<String>, cmd: Cmd },
    Done(Result<T, E>),
}

/// A running step's parts.
pub(crate) type Step<M> = (M, Vec<String>, Cmd);

impl<M, T, E> Next<M, T, E> {
    /// The parts of a running step, else how the run ended.
    pub(crate) fn step(self) -> Result<Step<M>, Result<T, E>> {
        match self {
            Self::Run { model, say, cmd } => Ok((model, say, cmd)),
            Self::Done(result) => Err(result),
        }
    }
}

/// A command as a pure core: a first step from its input, and a next step
/// for each answer.
pub(crate) trait Program {
    type Input;
    type Model;
    type Done;
    type Error: From<Failure>;
    fn init(input: Self::Input) -> Next<Self::Model, Outcome<Self::Done>, Self::Error>;
    fn update(model: Self::Model, msg: Msg) -> Next<Self::Model, Outcome<Self::Done>, Self::Error>;
}

/// The step type of the program `P`.
pub(crate) type NextOf<P> =
    Next<<P as Program>::Model, Outcome<<P as Program>::Done>, <P as Program>::Error>;

/// The error of a dependency command.
#[derive(Debug, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Error {
    #[error("cannot look up {name}")]
    LookUp {
        name: PackageName,
        #[source]
        #[diagnostic_source]
        source: registry::Error,
    },
    #[error(transparent)]
    #[diagnostic(transparent)]
    Resolve(#[from] resolve::Error),
    #[error(transparent)]
    #[diagnostic(transparent)]
    Npmrc(#[from] npmrc::Error),
    #[error(transparent)]
    File(#[from] Failure),
    #[error("the entries of the config file have problems")]
    Problems(#[related] Vec<JobError>),
    #[error(transparent)]
    #[diagnostic(transparent)]
    Library(#[from] JobError),
    #[error(transparent)]
    #[diagnostic(transparent)]
    Config(#[from] config_file::Error),
    /// A pin the cache lacks, or holds with another integrity.
    #[error("{name} {version} is not in the cache")]
    #[diagnostic(help("run sofi fetch"))]
    NotCached { name: PackageName, version: Version },
    #[error("cannot download {name} {version}")]
    Download {
        name: PackageName,
        version: Version,
        #[source]
        #[diagnostic_source]
        source: Nested<registry::Error>,
    },
    #[error("cannot use the lock entry {name} {version}")]
    LockEntry {
        name: PackageName,
        version: Version,
        #[source]
        source: ParseError,
    },
    #[error("the library at {} has no package-lock.json; run npm install there once", dir.display())]
    NoLock { dir: PathBuf },
    #[error("there is no cache directory")]
    #[diagnostic(help("set XDG_CACHE_HOME or HOME"))]
    NoCache,
    #[error("--registry needs a registry package, not a path")]
    #[diagnostic(help("drop --registry to add a library folder"))]
    RegistryWithPath,
    #[error("{name} has no scope for --registry to route")]
    #[diagnostic(help("give a scoped name such as @scope/name"))]
    NoScope { name: PackageName },
    /// A script given `--backend` or `--output`.
    #[error("{name} has no customElements so there is no Rust to generate")]
    #[diagnostic(help("drop --backend and --output to vendor it"))]
    ScriptWithCode { name: PackageName },
    /// A script whose entry keeps the `output` of the library it was.
    #[error("{name} has no customElements so there is no Rust to generate")]
    #[diagnostic(help(
        "remove `output` from its entry in the config file to vendor it, or add the old version that has customElements"
    ))]
    ScriptWithOutput { name: PackageName },
    /// A name `sofi update` was given, as written: it may be no package name.
    #[error("{name} is not in [dependencies] or [pins]")]
    UnknownPackage { name: String },
    #[error("the registry changed the tarball of {name} {version}")]
    #[diagnostic(help("check the new tarball, then rerun with --accept-tarball-change"))]
    TarballChanged { name: PackageName, version: Version },
    /// The shell answered another request than the one asked; a bug.
    #[error("internal error, {step} got the answer to another request")]
    #[diagnostic(help("this is a bug of sofi; please report it"))]
    Internal { step: &'static str },
    #[error("{} does not exist", path.display())]
    Missing { path: PathBuf },
    #[error("cannot read the lock {}", path.display())]
    LockSyntax {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("cannot vendor {name} {version}")]
    Vendor {
        name: PackageName,
        version: Version,
        #[source]
        source: Failure,
    },
    /// The name of the library's package.json, which names its vendor
    /// directory, is not a package name.
    #[error("cannot vendor the library at {}", path.display())]
    VendorLibrary {
        path: PathBuf,
        #[source]
        source: ParseError,
    },
    /// The `version` of a package.json is not a version.
    #[error("{text} in {} is not a version", path.display())]
    NotAVersion { path: PathBuf, text: String },
    /// `sofi remove` was given a name the config file has no entry of.
    #[error("{name} is not in [dependencies]")]
    #[diagnostic(help("{}", entries_help(.known)))]
    NotAnEntry { name: String, known: Vec<String> },
}

/// The help of a name that is none of the entries `known`.
fn entries_help(known: &[String]) -> String {
    if known.is_empty() {
        "run sofi add <package> to add a library".to_owned()
    } else {
        format!("the entries are {}", known.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{Error, JobError, PackageName, ParseError, config_file};
    use crate::render::words;

    #[rstest]
    #[case::no_cache(
        Error::NoCache,
        &["there is no cache directory", "help: set XDG_CACHE_HOME or HOME"]
    )]
    #[case::registry_with_path(
        Error::RegistryWithPath,
        &[
            "--registry needs a registry package, not a path",
            "help: drop --registry to add a library folder",
        ]
    )]
    #[case::internal(
        Error::Internal { step: "sofi add" },
        &[
            "internal error, sofi add got the answer to another request",
            "help: this is a bug of sofi; please report it",
        ]
    )]
    fn a_command_error_renders_its_help_apart(#[case] error: Error, #[case] lines: &[&str]) {
        assert_eq!(words(&error), lines);
    }

    #[rstest]
    #[case::no_scope(
        |name| Error::NoScope { name },
        &[
            "lit has no scope for --registry to route",
            "help: give a scoped name such as @scope/name",
        ]
    )]
    #[case::script_with_output(
        |name| Error::ScriptWithOutput { name },
        &[
            "lit has no customElements so there is no Rust to generate",
            "help: remove `output` from its entry in the config file to vendor it, or add the old version that has customElements",
        ]
    )]
    #[case::script_with_code(
        |name| Error::ScriptWithCode { name },
        &[
            "lit has no customElements so there is no Rust to generate",
            "help: drop --backend and --output to vendor it",
        ]
    )]
    fn a_package_error_renders_its_help_apart(
        #[case] error: fn(PackageName) -> Error,
        #[case] lines: &[&str],
    ) -> Result<(), ParseError> {
        assert_eq!(words(&error(PackageName::try_from("lit")?)), lines);
        Ok(())
    }

    #[test]
    fn each_problem_is_a_related_report() {
        let error = Error::Problems(vec![
            JobError::Config(config_file::Error::NoSource),
            JobError::NoManifests,
        ]);
        assert_eq!(miette::Diagnostic::related(&error).map(Iterator::count), Some(2));
    }

    #[test]
    fn a_library_problem_gives_its_own_help() {
        let problem = JobError::Config(config_file::Error::NoSource);
        let help = |error: &dyn miette::Diagnostic| error.help().map(|help| help.to_string());
        assert!(help(&problem).is_some());
        assert_eq!(
            help(&Error::Library(JobError::Config(config_file::Error::NoSource))),
            help(&problem)
        );
    }
}

/// The lines `error` prints.
#[cfg(test)]
pub(crate) fn printed(error: &impl miette::Diagnostic) -> Vec<String> {
    crate::render::words(error)
}

/// The requests `P` makes for `msgs`, one per answer, and its step after the last.
#[cfg(test)]
pub(crate) fn feed<P: Program>(input: P::Input, msgs: Vec<Msg>) -> (Vec<Cmd>, NextOf<P>) {
    msgs.into_iter().fold((Vec::new(), P::init(input)), |(cmds, next), msg| {
        let (cmd, next) = next.step().map_or_else(
            |done| (None, Next::Done(done)),
            |(model, _, cmd)| (Some(cmd), P::update(model, msg)),
        );
        (cmds.into_iter().chain(cmd).collect(), next)
    })
}

/// The fixture registry's packuments as the cores' tests read them.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::{Packument, Pin};
    use crate::dependencies::{
        registry,
        types::{PackageName, RegistryUrl, Version},
    };

    pub(crate) type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

    pub(crate) const LIT: &str = include_str!("../../tests/fixtures/registry/packuments/lit.json");
    pub(crate) const ICONS: &str =
        include_str!("../../tests/fixtures/registry/packuments/@acme/icons.json");
    pub(crate) const UI_KIT: &str =
        include_str!("../../tests/fixtures/registry/packuments/@acme/ui-kit.json");

    /// The fixture packument `text` of `name`, served by `registry`.
    pub(crate) fn packument(text: &str, name: &str, registry: &RegistryUrl) -> Fallible<Packument> {
        let body = text.replace("{registry}", registry.as_str()).into_bytes();
        Ok(registry::answer(registry, &PackageName::try_from(name)?, 200, Ok(body))?)
    }

    /// The pin of `version` in `packument`.
    pub(crate) fn pin(packument: &Packument, version: &str) -> Fallible<Pin> {
        let version = Version::parse(version).map_err(|error| error.to_string())?;
        let release = packument.releases.get(&version).ok_or("no such release")?;
        Ok(Pin { version, integrity: release.integrity.clone() })
    }
}
