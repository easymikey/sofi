//! The contract between a dependency command's pure core and the shell: the
//! requests a core makes, the answers it gets, and how a run ends.

use std::path::PathBuf;

use super::{
    config_file::{Pin, Problem},
    npmrc::{self, Routes},
    registry::{self, Packument},
    types::{PackageName, RegistryUrl, TarballUrl},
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
    /// Download (with the token of the URL), verify and unpack; skipped when
    /// the package is already cached.
    Install {
        package: Package,
        tarball: TarballUrl,
    },
    /// The nearest package-lock.json above this manifest.
    FindLock(PathBuf),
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

/// The view of a finished run: lines to print, and what it made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome<D> {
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
    Npmrc(#[from] npmrc::Error),
    #[error("{}: {message}", path.display())]
    Config { path: PathBuf, message: String },
    #[error("{}", lines(.0))]
    Problems(Vec<Problem>),
    #[error("{name}@{version}: {message}")]
    Package { name: String, version: String, message: String },
    #[error("the library at {} has no package-lock.json; run npm install there once", dir.display())]
    NoLock { dir: PathBuf },
    #[error("no cache directory: set XDG_CACHE_HOME or HOME")]
    NoCache,
    /// The shell answered another request than the one asked; a bug.
    #[error("internal error: {0} got the answer to another request")]
    Unexpected(&'static str),
}

impl Error {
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
