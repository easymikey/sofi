//! Errors that stop a run, [`Errors`] that accumulate them, and the
//! [`Diagnostic`]s that do not stop it.

use std::{
    fmt,
    iter::{Chain, Once, once},
    path::PathBuf,
};

use crate::manifest::tag::TagName;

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

/// What is wrong with a tag glob.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlobProblem {
    /// The glob is empty, so it matches no tag.
    #[error("the glob is empty")]
    Empty,
    /// The glob has a character that no custom element name has: anything
    /// but a lower-case ASCII letter, a digit, `-`, `.`, `_` or `*`.
    #[error("the glob has {0:?}, which a custom element name cannot have")]
    Character(char),
}

/// What is wrong with the patterns of a `rename`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RenameProblem {
    /// A pattern has more than one `*`, so the rest of the tag is ambiguous.
    #[error("a pattern has more than one `*`")]
    MoreThanOneStar,
    /// One pattern has a `*` and the other has none, so the rest of the tag
    /// is either lost or from nowhere.
    #[error("the patterns need the same number of `*`")]
    UnequalStars,
    /// A pattern has a `?`, which has no counterpart in the new tag.
    #[error("a pattern has a `?`")]
    QuestionMark,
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

impl fmt::Display for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_errors(self, f)
    }
}

/// `errors` as one line for a single error, else as a count and an indented
/// line per error.
fn write_errors(errors: &Errors, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    if errors.rest.is_empty() {
        write!(f, "{}", errors.first)
    } else {
        write!(f, "{} errors:", errors.rest.len() + 1)?;
        once(&errors.first).chain(&errors.rest).try_for_each(|error| write!(f, "\n  {error}"))
    }
}

impl fmt::Debug for Errors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl std::error::Error for Errors {}

/// Something the person running sofi should hear about; the code is still
/// generated.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Diagnostic {
    /// The package.json at `path` is not valid JSON, so its `name`,
    /// `customElements` and `exports` are ignored.
    #[error("{}: {problem}", path.display())]
    InvalidPackageJson {
        /// The package.json.
        path: PathBuf,
        /// What the JSON parser says.
        problem: String,
    },
    /// A later declaration of `tag` in `module`; it is skipped.
    #[error("duplicate tag <{tag}> in {module:?}, keeping the first")]
    DuplicateTag {
        /// The repeated tag.
        tag: TagName,
        /// The module path of the skipped declaration.
        module: String,
    },
    /// A declaration whose `tag` in `module` is not a custom element name; it
    /// is skipped.
    #[error("tag {tag:?} in {module:?} is not a custom element name, skipping it")]
    InvalidTag {
        /// The tag as the manifest gives it.
        tag: String,
        /// The module path of the skipped declaration.
        module: String,
    },
    /// An attribute or slot `name` of the element `tag` that is empty or holds
    /// whitespace, a control character or one of `"'<>/=`; it is skipped, as
    /// markup could not carry it safely.
    #[error("<{tag}> name {name:?} is not a markup name, skipping it")]
    InvalidName {
        /// The element's tag.
        tag: TagName,
        /// The name as the manifest gives it.
        name: String,
    },
    /// Something of the element `tag` that `backend` cannot express, so its
    /// output omits it. Core builds it from what the backend returns in
    /// [`Backend::unsupported`](crate::Backend::unsupported), adding `tag` and
    /// `backend`.
    #[error("<{tag}> {}", Omission::new(backend, what))]
    Unsupported {
        /// The lower-case name of the backend that cannot express it.
        backend: &'static str,
        /// The element's tag.
        tag: TagName,
        /// What is omitted.
        what: Unsupported,
    },
    /// A dependency of `tag` that is not a custom element name; it is
    /// skipped.
    #[error("<{tag}> depends on {dependency:?}, which is not a custom element name")]
    InvalidDependency {
        /// The element that lists it.
        tag: TagName,
        /// The dependency as the manifest gives it.
        dependency: String,
    },
    /// A dependency of `tag` that the manifest does not declare, so
    /// `script_tags` cannot load its module.
    #[error("<{tag}> depends on <{dependency}>, which the manifest does not declare")]
    UnknownDependency {
        /// The element that renders it.
        tag: TagName,
        /// The undeclared tag.
        dependency: TagName,
    },
    /// Attributes and properties of a kept element typed `Unknown`.
    #[error(
        "<{tag}> {} typed Unknown",
        names.iter().map(|name| name.escape_debug().to_string()).collect::<Vec<_>>().join(", ")
    )]
    Unresolved {
        /// The element that declares them.
        tag: TagName,
        /// Their names, attributes first.
        names: Vec<String>,
    },
    /// A package the lock names that a `.d.ts` imports, but the cache lacks,
    /// so the types it holds are typed `Unknown`; `sofi fetch` fills the cache.
    #[error("dependency {name}@{version} is not in the cache; run sofi fetch")]
    MissingDependency {
        /// The package name.
        name: String,
        /// The version the lock names.
        version: String,
    },
    /// A `rename` rule that renames no kept tag: no tag matches its `from`
    /// pattern, or an earlier rule renames them first.
    #[error("rename {from:?} renames no kept tag")]
    UnusedRename {
        /// The pattern of the rule as given.
        from: String,
    },
    /// An `only` or `except` glob that matches no tag of the manifest.
    #[error("tag glob {glob:?} matches no tag{}", Suggestion::from(closest.as_ref()))]
    UnusedGlob {
        /// The glob as given.
        glob: String,
        /// The manifest tag within edit distance 2 of the glob without its
        /// `*`s, the nearest first.
        closest: Option<TagName>,
    },
}

/// What a [`Backend`](crate::Backend) cannot express of an element. A backend
/// returns it; core adds the tag and the backend's name to make the
/// [`Diagnostic::Unsupported`], so a backend cannot forge other diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Unsupported {
    /// The tag is not a token sequence, so the markup has no component for
    /// the element.
    Tag,
    /// The attribute, property or event of this name is not a markup name, so
    /// the component has no prop for it.
    Name(String),
}

/// What an [`Unsupported`] says after the tag in the text of
/// [`Diagnostic::Unsupported`].
#[derive(Debug, thiserror::Error)]
enum Omission<'a> {
    #[error("{name:?} is not a {backend} markup name, no prop")]
    Name { backend: &'a str, name: &'a str },
    #[error("is not a valid {} tag, no component markup", capitalised(backend))]
    Tag { backend: &'a str },
}

impl<'a> Omission<'a> {
    fn new(backend: &'a str, what: &'a Unsupported) -> Self {
        match what {
            Unsupported::Name(name) => Self::Name { backend, name },
            Unsupported::Tag => Self::Tag { backend },
        }
    }
}

/// The tail of the text of [`Diagnostic::UnusedGlob`].
#[derive(Debug, thiserror::Error)]
enum Suggestion<'a> {
    #[error("")]
    None,
    #[error("; did you mean {:?}?", .0.as_str())]
    Tag(&'a TagName),
}

impl<'a> From<Option<&'a TagName>> for Suggestion<'a> {
    fn from(closest: Option<&'a TagName>) -> Self {
        closest.map(Self::Tag).unwrap_or(Self::None)
    }
}

/// `name` with a capital first letter: how messages name a backend.
fn capitalised(name: &str) -> String {
    name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rstest::rstest;

    use super::{Diagnostic, Error, Errors, Unsupported, all, capitalised};
    use crate::TagName;

    // Each case builds its diagnostic from the tag `x-a`, as a TagName cannot
    // be made without a fallible parse.
    #[rstest]
    #[case::invalid_package_json(
        |_| Diagnostic::InvalidPackageJson {
            path: PathBuf::from("a/package.json"),
            problem: "expected value at line 1".to_owned(),
        },
        "a/package.json: expected value at line 1"
    )]
    #[case::missing_dependency(
        |_| Diagnostic::MissingDependency { name: "@acme/ui".to_owned(), version: "1.2.3".to_owned() },
        "dependency @acme/ui@1.2.3 is not in the cache; run sofi fetch"
    )]
    #[case::unused_rename(
        |_| Diagnostic::UnusedRename { from: "sl-*".to_owned() },
        "rename \"sl-*\" renames no kept tag"
    )]
    #[case::unused_glob(
        |_| Diagnostic::UnusedGlob { glob: "x-b*".to_owned(), closest: None },
        "tag glob \"x-b*\" matches no tag"
    )]
    #[case::unused_glob_closest(
        |tag| Diagnostic::UnusedGlob { glob: "x-b*".to_owned(), closest: Some(tag) },
        "tag glob \"x-b*\" matches no tag; did you mean \"x-a\"?"
    )]
    #[case::duplicate_tag(
        |tag| Diagnostic::DuplicateTag { tag, module: "m.js".to_owned() },
        "duplicate tag <x-a> in \"m.js\", keeping the first"
    )]
    #[case::invalid_tag(
        |_| Diagnostic::InvalidTag { tag: "Plain".to_owned(), module: "m.js".to_owned() },
        "tag \"Plain\" in \"m.js\" is not a custom element name, skipping it"
    )]
    #[case::invalid_name(
        |tag| Diagnostic::InvalidName { tag, name: "a b".to_owned() },
        "<x-a> name \"a b\" is not a markup name, skipping it"
    )]
    #[case::unsupported_name(
        |tag| Diagnostic::Unsupported {
            backend: "maud",
            tag,
            what: Unsupported::Name("a b".to_owned()),
        },
        "<x-a> \"a b\" is not a maud markup name, no prop"
    )]
    #[case::unsupported_tag(
        |tag| Diagnostic::Unsupported { backend: "maud", tag, what: Unsupported::Tag },
        "<x-a> is not a valid Maud tag, no component markup"
    )]
    #[case::invalid_dependency(
        |tag| Diagnostic::InvalidDependency { tag, dependency: "Plain".to_owned() },
        "<x-a> depends on \"Plain\", which is not a custom element name"
    )]
    #[case::unknown_dependency(
        |tag: TagName| Diagnostic::UnknownDependency { tag: tag.clone(), dependency: tag },
        "<x-a> depends on <x-a>, which the manifest does not declare"
    )]
    #[case::unresolved(
        |tag| Diagnostic::Unresolved { tag, names: vec!["mode".to_owned(), "a\nb".to_owned()] },
        "<x-a> mode, a\\nb typed Unknown"
    )]
    fn diagnostic_text_is_pinned(
        #[case] diagnostic: fn(TagName) -> Diagnostic,
        #[case] text: &str,
    ) {
        assert_eq!(diagnostic("x-a".parse().unwrap()).to_string(), text);
    }

    #[test]
    fn capitalised_keeps_non_ascii_and_empty_names() {
        assert_eq!(capitalised("maud"), "Maud");
        assert_eq!(capitalised("éclair"), "Éclair");
        assert_eq!(capitalised("ß"), "SS");
        assert_eq!(capitalised(""), "");
    }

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
