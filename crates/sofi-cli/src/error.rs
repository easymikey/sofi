//! The error of a generation job and of the dependency commands that share it.
use std::path::PathBuf;

use sofi_core::{config as config_file, file};

#[derive(Debug, thiserror::Error, miette::Diagnostic)]
#[error("cannot plan the generation jobs")]
pub(crate) struct JobErrors(#[related] pub(crate) Vec<Error>);

/// Something wrong with a generation job, or with the project it is checked against.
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
    /// Explicit manifests require an output path.
    #[error("manifests on the command line need an output")]
    MissingOutput,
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
    /// An output includes a symbolic link whose target cannot be resolved.
    #[error("cannot resolve the symbolic link {} in an output path", path.display())]
    OutputLink {
        path: PathBuf,
        #[source]
        cause: file::Cause,
    },
    /// An editor data file overlaps another output of this generation.
    #[error("{editor} at {} overlaps {other} at {}", path.display(), output.display())]
    #[diagnostic(help("give each output a separate path"))]
    EditorOverlap { editor: String, path: PathBuf, other: String, output: PathBuf },
    /// A generation flag given without manifests, where the config file's
    /// entries decide instead.
    #[error("{flag} needs manifests on the command line")]
    #[diagnostic(help("set it per entry of the config file, or name the manifests"))]
    FlagWithConfig {
        /// The flag as typed in its long form.
        flag: &'static str,
    },
    /// The library's package.json cannot be read.
    #[error(transparent)]
    File(#[from] file::Error),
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
