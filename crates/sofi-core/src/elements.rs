//! Custom elements as the pure side sees them. Describing a manifest is one
//! opaque effect: the world calls the generator, which reads the manifest,
//! `package.json` and `.d.ts` files itself. What comes back is a value, and
//! everything after it is pure.

use core::fmt;
use std::path::PathBuf;

pub use sofi_types::{
    diff::{Change, Magnitude},
    element::{InvalidTagName, TagName},
    lint::{MarkupError, Syntax},
};

use crate::{
    codegen::{RenameRule, TagGlob},
    file,
    integrity::Integrity,
    package_name::PackageId,
};

/// Why a manifest could not be described.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// The world could not read the manifest or what it points at.
    #[error("cannot describe {manifest}")]
    Unreadable {
        /// The manifest.
        manifest: Manifest,
        /// What could not be read.
        #[source]
        #[diagnostic_source]
        source: file::Error,
    },
    /// The manifest declares no element.
    #[error("{manifest} has no custom elements")]
    NoElements {
        /// The manifest.
        manifest: Manifest,
    },
    /// The generator refused the manifest.
    #[error(
        "cannot generate from {manifest}: {}",
        reasons.join("; ")
    )]
    Generator {
        /// The manifest.
        manifest: Manifest,
        /// What the generator said, one reason per error.
        reasons: Vec<String>,
    },
}

/// A `custom-elements.json`: a file, or the one of a cached package.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Manifest {
    /// A file of the project.
    File(PathBuf),
    /// The manifest of the package release in the cache, in the directory
    /// the integrity of its tarball names.
    Cached(Box<(PackageId, Integrity)>),
}

impl fmt::Display for Manifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Cached(release) => write!(f, "{}", release.0),
        }
    }
}

/// Which elements of a manifest the generator is asked about, and where it
/// looks for `.d.ts` files: the builder calls `--types`, `--only` and
/// `--except` make on the generator.
///
/// # Examples
///
/// ```
/// # use sofi_core::elements::Selection;
/// assert!(Selection::default().only.is_empty());
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Selection {
    /// The directory the module paths are relative to, searched for `.d.ts`.
    pub types: Option<PathBuf>,
    /// Only the elements whose tag matches one of these globs; none keeps all.
    pub only: Vec<TagGlob>,
    /// Not the elements whose tag matches one of these globs.
    pub except: Vec<TagGlob>,
}

/// What to describe: the changes of the elements from `since` to `manifest`.
/// It will also carry `rename`: the builder call made on the generator today.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Request {
    /// The manifest after the change.
    pub manifest: Manifest,
    /// The manifest before it.
    pub since: Box<Manifest>,
    /// The elements asked about, on both sides.
    pub select: Box<Selection>,
}

/// Whether the selection kept an element on either side of a [`Request`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// An element of at least one side.
    Elements,
    /// No element on either side: there was nothing to compare.
    Nothing,
}

/// What a manifest changed: the answer to a [`Request`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// The manifest after the change.
    pub manifest: Manifest,
    /// The changes from the manifest before it, in tag order.
    pub changes: Vec<Change>,
    /// Whether there was an element to compare.
    pub kept: Kept,
}

/// A value that can be followed by `.describe()`.
#[diagnostic::on_unimplemented(
    message = "`describe` needs manifests: `{Self}` names none",
    label = "this value has no manifest to describe",
    note = "implement `elements::Manifests` for the value that knows its manifests"
)]
pub trait Manifests {
    /// What to describe.
    fn requests(&self) -> Vec<Request>;
}

/// A file to check, read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Source {
    /// Where it is.
    pub path: PathBuf,
    /// Its text.
    pub text: String,
    /// The markup it holds.
    pub syntax: Syntax,
}

/// What to check: the sources against the elements of `manifest`, as the
/// generator sees them under `types` and `rename`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Check {
    /// The manifest the markup uses.
    pub manifest: PathBuf,
    /// Where the `.d.ts` files are, when not beside the manifest.
    pub types: Option<PathBuf>,
    /// How the tags are renamed, the first rule that matches wins.
    pub rename: Vec<RenameRule>,
    /// The files to check, in order.
    pub sources: Vec<Source>,
}

/// One mistake in the markup of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMarkupError {
    /// The file.
    pub file: PathBuf,
    /// What is wrong, and on which line.
    pub error: MarkupError,
}
