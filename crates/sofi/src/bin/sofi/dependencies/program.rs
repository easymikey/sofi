//! The contract between a dependency command's pure core and the shell: the
//! requests a core makes, the answers it gets, and how a run ends.

use std::path::PathBuf;

use super::{
    config_file::{Pin, Problem},
    init::{Answer, PromptFailure, Question},
    npmrc::{self, Routes},
    registry::{self, Packument},
    resolve,
    types::{PackageName, RegistryUrl, TarballUrl, Version},
};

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
    Installed(Result<Installed, String>),
    Lock(Result<Option<PathBuf>, Failure>),
    /// The lines of the element changes, or why they were not compared.
    Compared(Result<Vec<String>, String>),
    Answered(Answer),
    /// The question could not be answered.
    Unanswered(PromptFailure),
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

/// A file that could not be read or written, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub(crate) path: PathBuf,
    pub(crate) message: String,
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
#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error(transparent)]
    Registry(#[from] registry::Error),
    #[error(transparent)]
    Resolve(#[from] resolve::Error),
    #[error(transparent)]
    Npmrc(#[from] npmrc::Error),
    #[error("{}: {message}", path.display())]
    Config { path: PathBuf, message: String },
    #[error("{}", lines(.0))]
    Problems(Vec<Problem>),
    #[error(transparent)]
    Library(#[from] Problem),
    #[error("{name}@{version}: {message}")]
    Package { name: PackageName, version: Version, message: String },
    #[error("the library at {} has no package-lock.json; run npm install there once", dir.display())]
    NoLock { dir: PathBuf },
    #[error("no cache directory: set XDG_CACHE_HOME or HOME")]
    NoCache,
    #[error("{0}")]
    NotAName(String),
    #[error("{} is not valid UTF-8", .0.display())]
    NotUtf8(PathBuf),
    #[error("--registry is for a registry package, not a path")]
    RegistryWithPath,
    #[error("--registry needs a scoped package like @scope/name, not {0}")]
    NoScope(String),
    #[error("`{0}` of the config file is not a table")]
    NotATable(&'static str),
    #[error("{0} has no customElements, so there is no Rust to generate")]
    ScriptWithCode(String),
    #[error("{0} has no customElements, so there is no Rust to generate")]
    ScriptWithOutput(String),
    #[error("{0} is not in the resolved tree")]
    Unresolved(String),
    #[error("{name} is not in [dependencies]; it has: {known}")]
    UnknownDependency { name: String, known: String },
    #[error("{0} is not in [dependencies] or [pins]")]
    UnknownPackage(String),
    #[error(
        "registry changed the tarball of {0}; check it, then rerun with --accept-tarball-change"
    )]
    TarballChanged(String),
    /// The shell answered another request than the one asked; a bug.
    #[error("internal error: {0} got the answer to another request")]
    Unexpected(&'static str),
}

impl Error {
    /// The line to add to `.npmrc` that fixes the error, if one would.
    pub(crate) fn help(&self) -> Option<String> {
        match self {
            Self::Registry(error) => error.help(),
            Self::ScriptWithCode(_) => Some("drop --backend and --output to vendor it".to_owned()),
            Self::ScriptWithOutput(name) => Some(format!(
                "remove `output` from {name} in the config file to vendor it, or add the old version that has customElements"
            )),
            Self::Resolve(_)
            | Self::Npmrc(_)
            | Self::Config { .. }
            | Self::Problems(_)
            | Self::Library(_)
            | Self::Package { .. }
            | Self::NoLock { .. }
            | Self::NoCache
            | Self::NotAName(_)
            | Self::NotUtf8(_)
            | Self::RegistryWithPath
            | Self::NoScope(_)
            | Self::NotATable(_)
            | Self::Unresolved(_)
            | Self::UnknownDependency { .. }
            | Self::UnknownPackage(_)
            | Self::TarballChanged(_)
            | Self::Unexpected(_) => None,
        }
    }

    pub(crate) fn config(path: impl Into<PathBuf>, message: &impl ToString) -> Self {
        Self::Config { path: path.into(), message: message.to_string() }
    }
}

impl From<Failure> for Error {
    fn from(Failure { path, message }: Failure) -> Self {
        Self::Config { path, message }
    }
}

/// `problems`, one per line.
fn lines(problems: &[Problem]) -> String {
    problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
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

    pub(crate) const LIT: &str =
        include_str!("../../../../tests/fixtures/registry/packuments/lit.json");
    pub(crate) const ICONS: &str =
        include_str!("../../../../tests/fixtures/registry/packuments/@acme/icons.json");
    pub(crate) const UI_KIT: &str =
        include_str!("../../../../tests/fixtures/registry/packuments/@acme/ui-kit.json");

    /// The fixture packument `text` of `name`, served by `registry`.
    pub(crate) fn packument(text: &str, name: &str, registry: &RegistryUrl) -> Fallible<Packument> {
        let body = text.replace("{registry}", registry.as_str()).into_bytes();
        Ok(registry::answer(registry, &PackageName::parse(name)?, 200, Ok(body))?)
    }

    /// The pin of `version` in `packument`.
    pub(crate) fn pin(packument: &Packument, version: &str) -> Fallible<Pin> {
        let version = Version::parse(version).map_err(|error| error.to_string())?;
        let release = packument.releases.get(&version).ok_or("no such release")?;
        Ok(Pin { version, integrity: release.integrity.clone() })
    }
}
