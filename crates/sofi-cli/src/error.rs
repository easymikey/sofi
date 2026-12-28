//! Generation and dependency command errors.
use std::path::PathBuf;

use sofi_core::{
    config::{
        self,
        Problem::{Entry, File},
    },
    file,
};

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error(transparent)]
#[diagnostic(code(SOFI0505))]
pub(crate) struct BuildOutput(pub(crate) std::io::Error);

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("cannot plan the generation jobs")]
#[diagnostic(code(SOFI0533))]
pub(crate) struct JobErrors(#[related] pub(crate) Vec<Error>);

/// Something wrong with a generation job, or with the project it is checked against.
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub(crate) enum Error {
    /// A problem of the config file's text.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Config(Leaf<config::Error>),
    /// A problem of the job the command-line flags give.
    #[error("cannot generate from the flags given")]
    #[diagnostic(forward(problem))]
    Flags {
        /// What is wrong with it.
        #[source]
        #[diagnostic_source]
        problem: Nested<Error>,
    },
    /// An entry lists no manifest.
    #[error("it lists no manifest")]
    #[diagnostic(code(SOFI0950))]
    NoManifests,
    /// Explicit manifests require an output path.
    #[error("manifests on the command line need an output")]
    #[diagnostic(code(SOFI0951))]
    MissingOutput,
    /// A `.rs` output takes one manifest.
    #[error("the output {} is one file but {count} manifests are given", output.display())]
    #[diagnostic(code(SOFI0952))]
    FileForMany {
        /// The output.
        output: PathBuf,
        /// How many manifests.
        count: usize,
    },
    /// A module directory takes one manifest.
    #[error("the layout {layout} writes one directory, not {count} manifests")]
    #[diagnostic(code(SOFI0953))]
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
    /// A manifest whose file stem would name its file in a directory output
    /// is not UTF-8.
    #[error("the file name of {} is not UTF-8", manifest.display())]
    #[diagnostic(code(SOFI0954))]
    NotUtf8Stem {
        /// The manifest.
        manifest: PathBuf,
    },
    /// Printing the features table needs the `features` layout.
    #[error("print-features needs the features layout, not {layout}")]
    #[diagnostic(code(SOFI0529))]
    PrintFeatures {
        /// The layout.
        layout: &'static str,
    },
    /// Two entries of the config file write the same path, or one writes
    /// inside the other's module directory.
    #[error("the entries {first} and {second} both write {}", output.display())]
    #[diagnostic(code(SOFI0517), help("give each entry its own output"))]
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
    /// An output includes a symbolic link whose target cannot be resolved.
    #[error("cannot resolve the symbolic link {} in an output path", path.display())]
    #[diagnostic(code(SOFI0955))]
    OutputLink {
        path: PathBuf,
        #[source]
        cause: file::Cause,
    },
    /// A custom data file overlaps another output of this generation.
    #[error("{flag} at {} overlaps {other} at {}", path.display(), output.display())]
    #[diagnostic(code(SOFI0956), help("give each output a separate path"))]
    CustomDataOverlap { flag: String, path: PathBuf, other: String, output: PathBuf },
    /// A generation flag given without manifests, where the config file's
    /// entries decide instead.
    #[error("{flag} needs manifests on the command line")]
    #[diagnostic(
        code(SOFI0957),
        help("set it per entry of the config file, or name the manifests")
    )]
    FlagWithConfig {
        /// The flag as typed in its long form.
        flag: &'static str,
    },
    /// The library's package.json cannot be read.
    #[error(transparent)]
    #[diagnostic(transparent)]
    File(Leaf<file::Error>),
    /// The package.json has no `customElements` field inside the package.
    #[error("{} has no customElements field inside the package", path.display())]
    #[diagnostic(code(SOFI0528))]
    NoCustomElements {
        /// The package.json.
        path: PathBuf,
    },
    /// A problem of one `[dependencies]` entry of the config file.
    #[error("cannot use the entry {} of {}", crate::safe_argument(.name), path.display())]
    #[diagnostic(forward(problem))]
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

impl From<config::Problem> for Error {
    fn from(problem: config::Problem) -> Self {
        match problem {
            File(error) => error.into(),
            Entry { path, name, cause } => Self::Entry { path, name, problem: cause.into() },
        }
    }
}

impl From<config::Error> for Nested<Error> {
    fn from(error: config::Error) -> Self {
        Self(Box::new(error.into()))
    }
}

/// Generation jobs only embed single file and configuration errors.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error(transparent)]
pub(crate) struct Leaf<E>(E);

impl<E: sofi_core::diagnostics::Diagnostic + 'static> miette::Diagnostic for Leaf<E> {
    fn code(&self) -> Option<Box<dyn std::fmt::Display + '_>> {
        Some(Box::new(self.0.code()?))
    }
    fn help(&self) -> Option<Box<dyn std::fmt::Display + '_>> {
        Some(Box::new(self.0.help()?))
    }
}

impl From<config::Error> for Error {
    fn from(error: config::Error) -> Self {
        Self::Config(Leaf(error))
    }
}

impl From<file::Error> for Error {
    fn from(error: file::Error) -> Self {
        Self::File(Leaf(error))
    }
}
