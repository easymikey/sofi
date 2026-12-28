//! Manifest descriptions for command planning.
//!
//! The generator reads the manifest, `package.json` and TypeScript declarations in a single request.

use core::fmt;
use std::path::PathBuf;

use sofi_types::{
    codegen::{RenameRule, TagGlob},
    integrity::Integrity,
    package_name::PackageId,
    pin::Pins,
};
pub use sofi_types::{
    diff::{Change, Magnitude},
    element::{InvalidTagName, TagName},
    lint::{MarkupFinding, Syntax},
};

use crate::file;

/// Why a manifest could not be described.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The world could not read the manifest or what it points at.
    #[error("cannot describe {manifest}")]
    Unreadable {
        /// The manifest.
        manifest: Manifest,
        /// What could not be read.
        #[source]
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

impl crate::diagnostics::Diagnostic for Error {
    fn details(&self) -> crate::diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Unreadable { source, .. } => Details::default().caused_by(source),
            Self::NoElements { .. } => Details::coded("SOFI0510"),
            Self::Generator { .. } => Details::coded("SOFI0521"),
        }
    }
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

/// Two manifests and the selection applied to both before comparing their elements.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ManifestComparison {
    /// The manifest after the change.
    pub after: Manifest,
    /// The manifest before it.
    pub before: Box<Manifest>,
    /// The elements asked about, on both sides.
    pub selection: Box<Selection>,
}

/// Whether the selection kept an element on either side of a [`ManifestComparison`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// An element of at least one side.
    Elements,
    /// No element on either side: there was nothing to compare.
    Nothing,
}

/// The element changes found by a [`ManifestComparison`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestDiff {
    /// The manifest after the change.
    pub after: Manifest,
    /// The changes from the manifest before it, in tag order.
    pub changes: Vec<Change>,
    /// Whether there was an element to compare.
    pub kept: Kept,
}

/// A value that supplies manifest pairs to [`Plan::compare_manifests`](crate::Plan::compare_manifests).
#[diagnostic::on_unimplemented(
    message = "`compare_manifests` needs manifest pairs: `{Self}` names none",
    label = "this value supplies no manifest comparisons",
    note = "implement `elements::ManifestComparisons` for the value that pairs the manifests"
)]
pub trait ManifestComparisons {
    /// The manifest pairs to compare, in report order.
    fn comparisons(&self) -> Vec<ManifestComparison>;
}

/// The path, text and markup syntax of a file to lint.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MarkupSource {
    /// Where it is.
    pub path: PathBuf,
    /// Its text.
    pub text: String,
    /// The markup it holds.
    pub syntax: Syntax,
}

/// One manifest and its element selection and rename options to lint markup against.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LintTarget {
    /// The manifest the markup uses.
    pub manifest: PathBuf,
    /// Where the `.d.ts` files are, when not beside the manifest.
    pub types: Option<PathBuf>,
    /// Only elements whose tag matches one of these globs; none keeps all.
    pub only: Vec<TagGlob>,
    /// Elements whose tag matches one of these globs are skipped.
    pub except: Vec<TagGlob>,
    /// How the tags are renamed, the first rule that matches wins.
    pub rename: Vec<RenameRule>,
}

/// The markup sources and the manifests that define their elements, with their type and rename options.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LintRequest {
    /// The manifests and options the markup uses, in order.
    pub targets: Vec<LintTarget>,
    /// Pinned packages from the project config for resolving dependency types, if any.
    pub pins: Option<Pins>,
    /// The files to check, in order.
    pub sources: Vec<MarkupSource>,
}

/// A markup finding and the file that contains it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFinding {
    /// The file.
    pub file: PathBuf,
    /// What is wrong, and on which line.
    pub finding: MarkupFinding,
}
