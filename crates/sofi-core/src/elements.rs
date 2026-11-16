//! Custom elements as the pure side sees them. Describing a manifest is one
//! opaque effect: the world calls the generator, which reads the manifest,
//! `package.json` and `.d.ts` files itself. What comes back is a value, and
//! everything after it is pure.

use core::fmt;
use std::path::{Path, PathBuf};

use crate::{
    config::RenameRule,
    file,
    package::{Integrity, PackageName, Version},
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
    /// The manifest of a package in the cache, read only when the cache holds
    /// the release with this integrity.
    Cached {
        /// The package.
        name: PackageName,
        /// The release.
        version: Version,
        /// The digest the cached release must have.
        integrity: Box<Integrity>,
    },
}

impl fmt::Display for Manifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => write!(f, "{}", path.display()),
            Self::Cached { name, version, .. } => write!(f, "{name}@{version}"),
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
    pub only: Vec<String>,
    /// Not the elements whose tag matches one of these globs.
    pub except: Vec<String>,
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

/// The tag of a custom element.
///
/// # Examples
///
/// ```
/// # use sofi_core::elements::Tag;
/// assert_eq!(Tag("my-button".to_owned()).to_string(), "my-button");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(transparent)]
pub struct Tag(pub String);

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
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

/// How much a change breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Impact {
    /// Code using the old module may stop compiling or behave differently.
    Breaking,
    /// New API only.
    Additive,
}

/// One difference between two manifests as the generated Rust sees it.
///
/// # Examples
///
/// ```
/// # use sofi_core::elements::{Change, Impact, Tag};
/// let change = Change {
///     impact: Impact::Breaking,
///     tag: Tag("x-a".to_owned()),
///     what: "attribute `size` removed".to_owned(),
/// };
/// assert_eq!(change.to_string(), "breaking <x-a> attribute `size` removed");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// How much it breaks.
    pub impact: Impact,
    /// The element.
    pub tag: Tag,
    /// What changed, as a sentence fragment such as ``attribute `size`
    /// removed``.
    pub what: String,
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let impact = match self.impact {
            Impact::Breaking => "breaking",
            Impact::Additive => "additive",
        };
        write!(f, "{impact} <{}> {}", self.tag, self.what)
    }
}

/// The markup language of a file to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Syntax {
    /// Plain HTML.
    Html,
    /// Rust with maud `html! { … }` blocks.
    Maud,
}

impl Syntax {
    /// The markup `path` holds: maud in a `.rs` file, else HTML.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::elements::Syntax;
    /// assert_eq!(Syntax::of("view.rs".as_ref()), Syntax::Maud);
    /// assert_eq!(Syntax::of("page.html".as_ref()), Syntax::Html);
    /// ```
    #[must_use]
    pub fn of(path: &Path) -> Self {
        path.extension().filter(|ext| *ext == "rs").map(|_| Self::Maud).unwrap_or(Self::Html)
    }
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

/// One mistake in markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The file.
    pub file: PathBuf,
    /// 1-based line of the element's start.
    pub line: usize,
    /// The element's tag.
    pub tag: Tag,
    /// What is wrong, in the generator's own sentence.
    pub message: String,
}
