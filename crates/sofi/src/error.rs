//! Errors that stop a run, [`Errors`] that accumulate them, and the
//! [`Diagnostic`]s that do not stop it.

use std::{
    fmt,
    iter::{Chain, Once, once},
    path::PathBuf,
};

use sofi_types::{
    codegen::{GlobProblem, RenameProblem},
    element::TagName,
};

/// Everything that can stop a `sofi gen` run.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The manifest or the `sofi.toml` could not be read.
    #[error("cannot read {}", path.display())]
    Read {
        /// The path of the file.
        path: PathBuf,
        /// Why reading failed.
        source: std::io::Error,
    },
    /// The `sofi.toml` the generator reads its pins from is not valid TOML
    /// or has a pin that does not parse.
    #[error("cannot read the pins of {}", path.display())]
    Pins {
        /// The `sofi.toml` path.
        path: PathBuf,
        /// What is wrong with it.
        source: Box<toml::de::Error>,
    },
    /// The config is in a `sofi.toml` and in the `[package.metadata.sofi]` of
    /// a `Cargo.toml`.
    #[error("the config is in both {} and {}", sofi_toml.display(), cargo_toml.display())]
    BothConfigs {
        /// The `sofi.toml` path.
        sofi_toml: PathBuf,
        /// The `Cargo.toml` path.
        cargo_toml: PathBuf,
    },
    /// The output file could not be written.
    #[error("cannot write {}", path.display())]
    Write {
        /// The output path.
        path: PathBuf,
        /// Why writing failed.
        source: std::io::Error,
    },
    /// The build script output could not be printed.
    #[error("cannot write to stdout")]
    Stdout(#[source] std::io::Error),
    /// The manifest is not valid JSON of the expected shape.
    #[error("cannot parse the manifest {}", path.display())]
    Json {
        /// The manifest path, or a stand-in such as `<manifest>` when the
        /// JSON came as text.
        path: PathBuf,
        /// What is wrong with it.
        source: serde_json::Error,
    },
    /// An error of the placement of one manifest in a plan, with the manifest
    /// it is about. [`Json`](Self::Json) and [`Read`](Self::Read) name their
    /// path themselves and are not wrapped.
    #[error("cannot generate from {}", manifest.display())]
    In {
        /// The manifest as given.
        manifest: PathBuf,
        /// What went wrong with it.
        #[source]
        error: Box<Error>,
    },
    /// A name in the manifest produced Rust that does not parse.
    #[error("cannot emit Rust")]
    Emit(#[from] syn::Error),
    /// `OUT_DIR` is not set: the build was not started by cargo's build script
    /// runner.
    #[error("OUT_DIR is not set, run from a build script")]
    OutDir,
    /// A tag glob of `only` or `except` can match no custom element name.
    #[error(
        "tag glob {glob:?} cannot match a tag{}",
        suggestion.as_ref().map(|tag| format!(", did you mean {tag:?}?")).unwrap_or_default()
    )]
    Glob {
        /// The glob as given.
        glob: String,
        /// What is wrong with it.
        #[source]
        problem: GlobProblem,
        /// For a glob with an upper-case letter: the lower-case glob, when it
        /// matches a tag of the manifest.
        suggestion: Option<String>,
    },
    /// A pair of patterns given to `rename` cannot rename tags.
    #[error("cannot rename {from:?} to {to:?}")]
    Rename {
        /// The pattern a tag must match, as given.
        from: String,
        /// The pattern of the new tag, as given.
        to: String,
        /// What is wrong with the pair.
        #[source]
        problem: RenameProblem,
    },
    /// A module path of a plan cannot be placed under an output root.
    #[error("cannot place {:?}", path.display().to_string())]
    Placement {
        /// The path as given.
        path: PathBuf,
        /// What is wrong with it.
        #[source]
        problem: PlacementProblem,
    },
    /// Renaming produced a tag that is not a valid custom element name.
    #[error(
        "renaming <{tag}> with {from:?} = {to:?} gives {renamed:?}, which is not a custom element name"
    )]
    RenamedTag {
        /// The tag before `rename`.
        tag: TagName,
        /// The `from` pattern of the rule that renamed it, as given.
        from: String,
        /// The `to` pattern of the rule, as given.
        to: String,
        /// The invalid result.
        renamed: String,
    },
    /// The manifest declares no custom element at all.
    #[error("nothing to generate, {:?} declares no custom element", manifest.display().to_string())]
    NoElements {
        /// The manifest as given.
        manifest: PathBuf,
    },
    /// `only` and `except` leave no element to generate.
    #[error(
        "nothing to generate, no element of {:?} is left after only and except{}",
        manifest.display().to_string(),
        hint.as_ref().map(|tag| format!(", did you mean {tag:?}?")).unwrap_or_default()
    )]
    NothingSelected {
        /// The manifest as given.
        manifest: PathBuf,
        /// The tag the first glob that matches no tag is closest to.
        hint: Option<String>,
    },
    /// A shared item names an element struct, so it cannot stay when the
    /// element's feature is off.
    #[error("cannot put elements behind features as {0} names them")]
    SharedNamesElement(String),
    /// A port emitted two markup bodies under one placeholder.
    #[error("two markup bodies for {0}")]
    DuplicateBody(String),
    /// A doc, a string or a markup body contains the text of a placeholder.
    #[error("a doc, a string or a body contains the markup placeholder {0}")]
    PlaceholderInText(String),
    /// A markup body's placeholder is not exactly one identifier of the
    /// code, or a placeholder identifier has no body.
    #[error("markup placeholder {0} must occur once in the code, with one body")]
    UnmatchedPlaceholder(String),
}

/// What is wrong with a path of a plan.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlacementProblem {
    /// The path is absolute; placements are relative to the output root.
    #[error("the path is absolute, give a path relative to the output root")]
    Absolute,
    /// A component of the path is not valid UTF-8, so no generated text can name it.
    #[error("the path is not valid UTF-8")]
    NotUtf8,
    /// The path has a `..` component, so it could leave the output root.
    #[error("the path has a `..` component")]
    Parent,
    /// The path is empty, so it would be the output root itself.
    #[error("the path is empty")]
    Empty,
    /// The path equals or contains another placement's path, or is contained
    /// in it.
    #[error("the path overlaps {}", .0.display())]
    Overlaps(PathBuf),
    /// A file the placement writes exists without the generated header, so
    /// sofi did not write it and will not overwrite it.
    #[error("{} exists and was not written by sofi; move it or pick another path", .0.display())]
    NotGenerated(PathBuf),
}

/// One or more [`Error`]s, never none: what a run that can fail in several
/// independent ways returns, so the user fixes them together.
///
/// `Debug` shows the same text as `Display` (one line per error), so
/// `fn main() -> Result<(), Errors>` prints readably.
#[must_use]
#[derive(thiserror::Error)]
#[error("{}", list(.first, .rest))]
pub struct Errors {
    first: Error,
    rest: Vec<Error>,
}

impl Errors {
    /// `Ok` when `errors` is empty, else all of them.
    pub(crate) fn check(errors: Vec<Error>) -> Result<(), Self> {
        errors.into_iter().map(Self::from).reduce(Self::combine).map(Err).unwrap_or(Ok(()))
    }

    /// The errors of `self`, then those of `other`.
    pub(crate) fn combine(self, other: Self) -> Self {
        Self { first: self.first, rest: self.rest.into_iter().chain(other).collect() }
    }

    /// Each error replaced by `f` of it.
    pub(crate) fn map(self, mut f: impl FnMut(Error) -> Error) -> Self {
        Self { first: f(self.first), rest: self.rest.into_iter().map(f).collect() }
    }
}

/// Both results when both succeed, else every error of both.
pub(crate) fn both<A, B>(a: Result<A, Errors>, b: Result<B, Errors>) -> Result<(A, B), Errors> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(errors), Ok(_)) | (Ok(_), Err(errors)) => Err(errors),
        (Err(a), Err(b)) => Err(a.combine(b)),
    }
}

/// All values when every result succeeds, else every error of every result.
pub(crate) fn all<T, E: Into<Errors>>(
    results: impl IntoIterator<Item = Result<T, E>>,
) -> Result<Vec<T>, Errors> {
    let (values, errors): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    errors
        .into_iter()
        .filter_map(Result::err)
        .map(Into::into)
        .reduce(Errors::combine)
        .map(Err)
        .unwrap_or_else(|| Ok(values.into_iter().filter_map(Result::ok).collect()))
}

impl From<Error> for Errors {
    fn from(error: Error) -> Self {
        Self { first: error, rest: Vec::new() }
    }
}

impl IntoIterator for Errors {
    type Item = Error;
    type IntoIter = Chain<Once<Error>, std::vec::IntoIter<Error>>;

    fn into_iter(self) -> Self::IntoIter {
        once(self.first).chain(self.rest)
    }
}

/// `first` and `rest` as one line for a single error, else as a count and an
/// indented line per error.
fn list(first: &Error, rest: &[Error]) -> String {
    if rest.is_empty() {
        first.to_string()
    } else {
        once(first)
            .chain(rest)
            .fold(format!("{} errors:", rest.len() + 1), |text, error| format!("{text}\n  {error}"))
    }
}

impl fmt::Debug for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, Errors, all};
    use crate::TagName;

    fn bad(text: &str) -> Result<(), Errors> {
        let renamed = |tag| Error::RenamedTag {
            tag,
            from: "x-*".to_owned(),
            to: "y-*".to_owned(),
            renamed: text.to_owned(),
        };
        "x-a".parse::<TagName>().map(|tag| Err(renamed(tag).into())).unwrap_or(Ok(()))
    }

    #[test]
    fn all_keeps_every_error_in_order() {
        let shown = all([Ok(1), bad("a").map(|()| 2), Ok(3), bad("b").map(|()| 4)])
            .map_err(|errors| errors.to_string());
        assert_eq!(
            shown,
            Err("2 errors:\n  \
                 renaming <x-a> with \"x-*\" = \"y-*\" gives \"a\", which is not a custom element name\n  \
                 renaming <x-a> with \"x-*\" = \"y-*\" gives \"b\", which is not a custom element name"
                .to_owned())
        );
    }

    #[test]
    fn all_keeps_every_value_in_order() {
        let values = all([Ok::<_, Errors>(1), Ok(2), Ok(3)]).ok();
        assert_eq!(values, Some(vec![1, 2, 3]));
    }
}
