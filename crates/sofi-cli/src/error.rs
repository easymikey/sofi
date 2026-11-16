//! The error of a generation job and of the dependency commands that share it.
use std::path::PathBuf;

use crate::dependencies::{
    config_file,
    program::Failure,
    types::{Range, Version},
};

/// Something wrong with a [`Job`], or with the project it is checked against.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Error {
    /// A problem of the config file's text.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Config(#[from] config_file::Error),
    /// A problem of the job the command-line flags give.
    #[error("cannot generate from the flags given")]
    Flags {
        /// What is wrong with it.
        #[source]
        #[diagnostic_source]
        problem: Nested<Error>,
    },
    /// An entry lists no manifest.
    #[error("it lists no manifest")]
    NoManifests,
    /// A `.rs` output takes one manifest.
    #[error("the output {} is one file but {count} manifests are given", output.display())]
    FileForMany {
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module directory takes one manifest.
    #[error("the layout {layout} writes one directory, not {count} manifests")]
    LayoutForMany {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module layout needs a directory, not a `.rs` file.
    #[error("the layout {layout} writes a directory, not the file {}", output.display())]
    LayoutForFile {
        /// The layout.
        layout: &'static str,
        /// The output.
        output: PathBuf,
    },
    /// The output has no last component to name the module directory.
    #[error("{} has no directory name", output.display())]
    NoDirName {
        /// The output.
        output: PathBuf,
    },
    /// A manifest whose file stem would name its file in a directory output
    /// is not UTF-8.
    #[error("the file name of {} is not UTF-8", manifest.display())]
    NotUtf8Stem {
        /// The manifest.
        manifest: PathBuf,
    },
    /// Printing the features table needs the `features` layout.
    #[error("print-features needs the features layout, not {layout}")]
    PrintFeatures {
        /// The layout.
        layout: &'static str,
    },
    /// Two entries of the config file write the same path, or one writes
    /// inside the other's module directory.
    #[error("the entries {first} and {second} both write {}", output.display())]
    #[diagnostic(help("give each entry its own output"))]
    Overlap {
        /// The config file.
        config: PathBuf,
        /// The earlier entry.
        first: String,
        /// The later entry.
        second: String,
        /// The path both write.
        output: PathBuf,
    },
    /// A generation flag given without manifests, where the config file's
    /// entries decide instead.
    #[error("{flag} needs manifests on the command line")]
    #[diagnostic(help("set it per entry in {}, or name the manifests", config.display()))]
    FlagWithConfig {
        /// The flag as typed in its long form.
        flag: &'static str,
        /// The config file.
        config: PathBuf,
    },
    /// A registry dependency, or a dependency of a path library, has no entry
    /// in `[pins]`.
    #[error("{name} has no pin in [pins]")]
    #[diagnostic(help("run sofi update"))]
    NotPinned {
        /// The package.
        name: String,
    },
    /// The pinned version is not in the dependency's range.
    #[error("the pin {version} does not satisfy {range}")]
    #[diagnostic(help("run sofi update"))]
    PinOutsideRange {
        /// The pinned version.
        version: Version,
        /// The range of the dependency.
        range: Range,
    },
    /// A registry dependency needs the cache, which has no place to be.
    #[error("there is no cache directory")]
    #[diagnostic(help("set XDG_CACHE_HOME or HOME"))]
    NoCache,
    /// The pinned package is not in the cache.
    #[error("{name} {version} is not in the cache")]
    #[diagnostic(help("run sofi fetch"))]
    NotCached {
        /// The package.
        name: String,
        /// The pinned version.
        version: Version,
    },
    /// The library's package.json cannot be read.
    #[error(transparent)]
    File(#[from] Failure),
    /// The library has no package.json.
    #[error("{} does not exist", path.display())]
    Missing {
        /// The package.json.
        path: PathBuf,
    },
    /// The library's package.json is not JSON.
    #[error("{} is not JSON at line {line} column {column}", path.display())]
    NotJson {
        /// The package.json.
        path: PathBuf,
        /// The line where the JSON breaks.
        line: usize,
        /// The column where the JSON breaks.
        column: usize,
    },
    /// The package.json has no `name`.
    #[error("{} has no name field", path.display())]
    NoName {
        /// The package.json.
        path: PathBuf,
    },
    /// The dependency key is not the package.json `name`.
    #[error("{} names {found}, not {name}", path.display())]
    NameMismatch {
        /// The dependency key.
        name: String,
        /// The package.json.
        path: PathBuf,
        /// Its `name`, empty when it has none.
        found: String,
    },
    /// The package.json has no `customElements` field inside the package.
    #[error("{} has no customElements field inside the package", path.display())]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// A problem of one `[dependencies]` entry of the config file.
    #[error("cannot use the entry {name} of {}", path.display())]
    Entry {
        /// The config file.
        path: PathBuf,
        /// The dependency key.
        name: String,
        /// What is wrong with it.
        #[source]
        #[diagnostic_source]
        problem: Nested<Error>,
    },
}

/// An error boxed so that the error holding it stays small; its help is its
/// own.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
#[error(transparent)]
#[diagnostic(transparent)]
pub(crate) struct Nested<E: std::error::Error + miette::Diagnostic + 'static>(pub(crate) Box<E>);

impl From<config_file::Problem> for Error {
    fn from(problem: config_file::Problem) -> Self {
        use config_file::Problem::{Entry as At, File};
        match problem {
            File(error) => error.into(),
            At { path, name, cause } => Self::Entry { path, name, problem: cause.into() },
        }
    }
}

impl From<config_file::Error> for Nested<Error> {
    fn from(error: config_file::Error) -> Self {
        Self(Box::new(error.into()))
    }
}
