//! Code generation settings shared by the CLI, configuration and generator.
#![deny(clippy::std_instead_of_core, clippy::std_instead_of_alloc, clippy::alloc_instead_of_core)]

use alloc::collections::{BTreeMap, BTreeSet};
use core::{fmt, str::FromStr};
use std::path::PathBuf;

use crate::{
    element::{TagName, is_tag_char},
    import_base::ImportBase,
    package_name::PackageId,
};

/// Names an exact `data-*` attribute allowed by a typed Maud template.
///
/// The `data-` prefix must be followed by one or more lowercase ASCII letters,
/// digits, hyphens, underscores, periods or colons.
///
/// # Examples
///
/// ```
/// # use sofi_types::codegen::{DataAttributeName, InvalidDataAttributeName};
/// # fn main() -> Result<(), InvalidDataAttributeName> {
/// let name: DataAttributeName = "data-row-id".parse()?;
/// assert_eq!(name.as_str(), "data-row-id");
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct DataAttributeName(Box<str>);

impl_str_newtype!(@str_traits DataAttributeName);

impl DataAttributeName {
    /// Returns the full spelling, including the `data-` prefix.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::{DataAttributeName, InvalidDataAttributeName};
    /// # fn main() -> Result<(), InvalidDataAttributeName> {
    /// let name = DataAttributeName::try_from("data-v2:row_id".to_owned())?;
    /// assert_eq!(name.as_str(), "data-v2:row_id");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for DataAttributeName {
    type Err = InvalidDataAttributeName;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::try_from(name.to_owned())
    }
}

impl TryFrom<String> for DataAttributeName {
    type Error = InvalidDataAttributeName;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        let allowed = |c: char| c == ':' || (c.is_ascii() && is_tag_char(c));
        match name.strip_prefix("data-") {
            Some(rest) if !rest.is_empty() && rest.chars().all(allowed) => Ok(Self(name.into())),
            Some(_) | None => Err(InvalidDataAttributeName(name)),
        }
    }
}

/// Reports a spelling that cannot be used as a [`DataAttributeName`].
///
/// # Examples
///
/// ```
/// # use sofi_types::codegen::{DataAttributeName, InvalidDataAttributeName};
/// let wildcard: Result<DataAttributeName, InvalidDataAttributeName> = "data-*".parse();
/// assert!(wildcard.is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid build.data-attributes entry `{0}`; expected a name like `data-id`")]
pub struct InvalidDataAttributeName(String);

/// A glob of custom element tags: `*` stands for any run of characters, `?`
/// for one, and every other character is one a tag can have.
///
/// # Examples
///
/// Import with `use sofi::{GlobProblem, TagGlob};`.
///
/// ```
/// # use sofi_types::codegen::{GlobProblem, TagGlob};
///
/// # fn main() -> Result<(), GlobProblem> {
/// let glob: TagGlob = "sl-icon-*".parse()?;
/// assert_eq!(glob.as_str(), "sl-icon-*");
/// assert_eq!(
///     "SL-*".parse::<TagGlob>(),
///     Err(GlobProblem::UpperCase("sl-*".into())),
/// );
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct TagGlob(Box<str>);

impl_str_newtype!(TagGlob, err = GlobProblem, parse = parse_tag_glob, doc = "The glob as written.");

impl From<&TagGlob> for String {
    fn from(glob: &TagGlob) -> Self {
        glob.0.to_string()
    }
}

fn parse_tag_glob(text: &str) -> Result<TagGlob, GlobProblem> {
    let lower = text.to_ascii_lowercase();
    let is_glob = lower.chars().all(|c| c == '*' || c == '?' || is_tag_char(c));
    match text.chars().find(|&c| c != '*' && c != '?' && !is_tag_char(c)) {
        Some(c) if c.is_ascii_uppercase() && is_glob => Err(GlobProblem::UpperCase(lower)),
        Some(c) => Err(GlobProblem::Character(c)),
        None if text.is_empty() => Err(GlobProblem::Empty),
        None => Ok(TagGlob(text.into())),
    }
}

/// What is wrong with a tag glob.
///
/// # Examples
///
/// Import with `use sofi::{GlobProblem, TagGlob};`.
///
/// ```
/// # use sofi_types::codegen::{GlobProblem, TagGlob};
///
/// assert_eq!("".parse::<TagGlob>(), Err(GlobProblem::Empty));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlobProblem {
    /// The glob is empty, so it matches no tag.
    #[error("the glob is empty")]
    Empty,
    /// The glob has a character that no custom element name has: anything
    /// but a lower-case ASCII letter, a digit, `-`, `.`, `_` or `*`.
    #[error("the glob has {0:?}, which a custom element name cannot have")]
    Character(char),
    /// The glob has an upper-case letter, but its lower-case form is a glob.
    #[error("the glob has an upper-case letter, did you mean {0:?}?")]
    UpperCase(String),
}

impl GlobProblem {
    /// Returns the stable code accepted by `sofi explain`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::GlobProblem;
    /// let issue = GlobProblem::Empty;
    /// assert_eq!(issue.diagnostic_code(), "SOFI0615");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Empty => "SOFI0615",
            Self::Character(_) => "SOFI0616",
            Self::UpperCase(_) => "SOFI0617",
        }
    }
}

/// What is wrong with the patterns of a rename rule.
///
/// # Examples
///
/// Import with `use sofi::{RenameProblem, RenameRule, RuleError};`.
///
/// ```
/// # use sofi_types::codegen::{RenameProblem, RenameRule, RuleError};
///
/// assert_eq!(
///     "a-*=b".parse::<RenameRule>(),
///     Err(RuleError::Pair(RenameProblem::UnequalStars)),
/// );
/// ```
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

impl RenameProblem {
    /// Returns the stable code accepted by `sofi explain`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::RenameProblem;
    /// let issue = RenameProblem::MoreThanOneStar;
    /// assert_eq!(issue.diagnostic_code(), "SOFI0619");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(self) -> &'static str {
        match self {
            Self::MoreThanOneStar => "SOFI0619",
            Self::UnequalStars => "SOFI0620",
            Self::QuestionMark => "SOFI0621",
        }
    }
}

/// A rename rule written `FROM=TO`, as a command line or config value: both
/// patterns are tag globs with the same number of `*`, none (one exact tag) or
/// one (the rest of the tag), and no `?`.
///
/// # Examples
///
/// Import with `use sofi::{RenameRule, RuleError};`.
///
/// ```
/// # use sofi_types::codegen::{RenameRule, RuleError};
///
/// # fn main() -> Result<(), RuleError> {
/// let rule: RenameRule = "ui-*=x-*".parse()?;
/// assert_eq!((rule.from().as_str(), rule.to().as_str()), ("ui-*", "x-*"));
/// assert!("ui-*".parse::<RenameRule>().is_err());
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct RenameRule {
    from: TagGlob,
    to: TagGlob,
}

impl RenameRule {
    /// The rule that renames the tags `from` matches to `to`.
    ///
    /// # Errors
    ///
    /// [`RenameProblem`] when the patterns cannot rename tags.
    ///
    /// # Examples
    ///
    /// Import with `use sofi::RenameRule;`.
    ///
    /// ```
    /// # use sofi_types::codegen::RenameRule;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let rule = RenameRule::new("sl-*".parse()?, "acme-*".parse()?)?;
    /// assert_eq!(rule.to_string(), "sl-*=acme-*");
    /// # Ok(())
    /// # }
    /// ```
    pub fn new(from: TagGlob, to: TagGlob) -> Result<Self, RenameProblem> {
        let stars = |glob: &TagGlob| glob.as_str().matches('*').count();
        let question = from.as_str().contains('?') || to.as_str().contains('?');
        match (question, stars(&from), stars(&to)) {
            (true, ..) => Err(RenameProblem::QuestionMark),
            (false, 0, 0) | (false, 1, 1) => Ok(Self { from, to }),
            stars if stars.1.max(stars.2) > 1 => Err(RenameProblem::MoreThanOneStar),
            _ => Err(RenameProblem::UnequalStars),
        }
    }

    /// The pattern of the tags to rename.
    ///
    /// # Examples
    ///
    /// Import with `use sofi::{RenameRule, RuleError};`.
    ///
    /// ```
    /// # use sofi_types::codegen::{RenameRule, RuleError};
    ///
    /// # fn main() -> Result<(), RuleError> {
    /// assert_eq!("a-*=b-*".parse::<RenameRule>()?.from().as_str(), "a-*");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn from(&self) -> &TagGlob {
        &self.from
    }

    /// The pattern of the new tags.
    ///
    /// # Examples
    ///
    /// Import with `use sofi::{RenameRule, RuleError};`.
    ///
    /// ```
    /// # use sofi_types::codegen::{RenameRule, RuleError};
    ///
    /// # fn main() -> Result<(), RuleError> {
    /// assert_eq!("a-*=b-*".parse::<RenameRule>()?.to().as_str(), "b-*");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn to(&self) -> &TagGlob {
        &self.to
    }
}

impl fmt::Display for RenameRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}", self.from, self.to)
    }
}

/// What is wrong with a rename rule written `FROM=TO`.
///
/// # Examples
///
/// Import with `use sofi::RenameRule;`.
///
/// ```
/// # use sofi_types::codegen::RenameRule;
///
/// let error = "sl-x".parse::<RenameRule>().err().map(|error| error.to_string());
/// assert_eq!(error.as_deref(), Some("sl-x is not FROM=TO"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RuleError {
    /// The rule has no `=`.
    #[error("{0} is not FROM=TO")]
    NotARule(String),
    /// `FROM` is not a tag glob.
    #[error("FROM: {0}")]
    FromGlob(GlobProblem),
    /// `TO` is not a tag glob.
    #[error("TO: {0}")]
    ToGlob(GlobProblem),
    /// The patterns cannot rename tags together.
    #[error(transparent)]
    Pair(#[from] RenameProblem),
}

impl RuleError {
    /// Returns the stable code accepted by `sofi explain`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::RuleError;
    /// let issue = RuleError::NotARule("sl-button".into());
    /// assert_eq!(issue.diagnostic_code(), "SOFI0618");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::NotARule(_) => "SOFI0618",
            Self::FromGlob(problem) | Self::ToGlob(problem) => problem.diagnostic_code(),
            Self::Pair(problem) => problem.diagnostic_code(),
        }
    }
}

impl FromStr for RenameRule {
    type Err = RuleError;

    fn from_str(rule: &str) -> Result<Self, RuleError> {
        let (from, to) =
            rule.split_once('=').ok_or_else(|| RuleError::NotARule(rule.to_owned()))?;
        let from = from.parse().map_err(RuleError::FromGlob)?;
        let to = to.parse().map_err(RuleError::ToGlob)?;
        Ok(Self::new(from, to)?)
    }
}

impl TryFrom<String> for RenameRule {
    type Error = RuleError;

    fn try_from(rule: String) -> Result<Self, RuleError> {
        rule.parse()
    }
}

/// The backend of the generated code, as a command line or config value.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::Backend;
///
/// assert_eq!(Backend::default(), Backend::Html);
/// assert_eq!(Backend::Maud.name(), "maud");
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Plain markup strings.
    #[default]
    Html,
    /// `maud::Render` impls.
    Maud,
    /// `askama::FastWritable` and `askama::filters::HtmlSafe` impls.
    Askama,
    /// A component per element.
    Dioxus,
    /// A module of leptos components.
    Leptos,
}

impl Backend {
    /// Returns the `--backend` value of this backend.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Maud => "maud",
            Self::Askama => "askama",
            Self::Dioxus => "dioxus",
            Self::Leptos => "leptos",
        }
    }
}

/// Selects how the page loads a web component library.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::Loader;
///
/// assert_eq!(Loader::default(), Loader::ImportMap);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum Loader {
    /// Generate import map and module script helpers.
    #[default]
    ImportMap,
    /// The page loads the library's bundle itself.
    Bundle,
}

/// How the generated module is laid out: the `--layout` value.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::Layout;
///
/// assert_eq!(Layout::default(), Layout::File);
/// assert_eq!(Layout::Features.name(), "features");
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// A file per manifest.
    #[default]
    File,
    /// A directory with `mod.rs` and a file per element.
    Modules,
    /// As `modules`, each module behind a cargo feature named after its tag.
    Features,
}

impl Layout {
    /// Returns the `--layout` value of this layout.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Modules => "modules",
            Self::Features => "features",
        }
    }
}

/// A file a run read, named without the paths of the machine it ran on.
///
/// # Examples
///
/// ```
/// # use sofi_types::{codegen::Input, package_name::PackageId};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let id = PackageId { name: "lit".parse()?, version: "3.3.1".parse()? };
/// let lit = Input::Cached { id };
/// # let _ = lit;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(tag = "from", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Input {
    /// A file of the project: the manifest as given, any other file relative
    /// to the manifest's directory as the manifest's path was given.
    Project {
        /// The file.
        path: PathBuf,
    },
    /// A file of a package in the `Cache`, which does not
    /// change under one name and version.
    Cached {
        /// The package and its exact version.
        #[serde(flatten)]
        id: PackageId,
    },
    /// A path the run looked for and did not find, as the run found it: a
    /// build script watches it, so that it reruns once the path exists.
    Absent {
        /// The path.
        path: PathBuf,
    },
}

/// The state a generation wants: the files, not the actions that make them.
///
/// # Examples
///
/// Import with `use sofi::CodegenOutput;`.
///
/// ```
/// # use sofi_types::codegen::CodegenOutput;
///
/// let output = CodegenOutput::default();
/// assert!(output.files.is_empty() && output.features.is_empty());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodegenOutput {
    /// The text of each file, by path under the output root.
    pub files: BTreeMap<PathBuf, String>,
    /// The cargo `[features]` table; empty when the layout has none.
    pub features: BTreeMap<String, Vec<String>>,
    /// What went wrong without stopping generation, each with the manifest it
    /// is about, as given.
    pub diagnostics: Vec<(PathBuf, Diagnostic)>,
    /// The files the generation read.
    pub inputs: BTreeSet<Input>,
}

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
    /// `Backend::unsupported`, adding `tag` and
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
    /// An attribute or property of a kept element whose type sofi does not
    /// model, so the value is passed as text or `JsValue`.
    #[error("<{tag}> {member} {}: type {ty:?} is not modelled", name.escape_debug())]
    Unresolved {
        /// The element that declares it.
        tag: TagName,
        /// Whether it is an attribute or a property.
        member: Member,
        /// Its name.
        name: String,
        /// Its type as the manifest writes it.
        ty: String,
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
    /// Stripping the prefix would give an element an unavailable Rust name.
    #[error("cannot shorten <{tag}> to {short:?}, keeping {kept}")]
    PrefixConflict {
        /// The original manifest tag.
        tag: TagName,
        /// The requested short Rust name.
        short: String,
        /// The full generated Rust name.
        kept: String,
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
    /// A `[build].data-attributes` entry that never appears in scanned sources.
    #[error("data-attribute \"{name}\" in [build].data-attributes is unused")]
    UnusedDataAttribute {
        /// The configured attribute name.
        name: DataAttributeName,
    },
}

impl Diagnostic {
    /// Returns the stable code accepted by `sofi explain`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::Diagnostic;
    /// let issue = Diagnostic::InvalidPackageJson {
    ///     path: "package.json".into(), problem: "expected value".into(),
    /// };
    /// assert_eq!(issue.diagnostic_code(), "SOFI0601");
    /// ```
    #[must_use]
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::InvalidPackageJson { .. } => "SOFI0601",
            Self::DuplicateTag { .. } => "SOFI0602",
            Self::InvalidTag { .. } => "SOFI0603",
            Self::InvalidName { .. } => "SOFI0604",
            Self::Unsupported { what: Unsupported::Tag, .. } => "SOFI0605",
            Self::Unsupported { what: Unsupported::Name(_), .. } => "SOFI0606",
            Self::InvalidDependency { .. } => "SOFI0607",
            Self::UnknownDependency { .. } => "SOFI0608",
            Self::Unresolved { .. } => "SOFI0609",
            Self::MissingDependency { .. } => "SOFI0610",
            Self::UnusedRename { .. } => "SOFI0611",
            Self::PrefixConflict { .. } => "SOFI0612",
            Self::UnusedGlob { .. } => "SOFI0613",
            Self::UnusedDataAttribute { .. } => "SOFI0622",
        }
    }
}

/// What kind of member of an element a [`Diagnostic::Unresolved`] is about.
///
/// # Examples
///
/// Import with `use sofi::Member;`.
///
/// ```
/// # use sofi_types::codegen::Member;
///
/// assert_eq!(Member::Property.to_string(), "property");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Member {
    /// An HTML attribute.
    #[error("attribute")]
    Attribute,
    /// A JS property.
    #[error("property")]
    Property,
}

/// What a `Backend` cannot express of an element. A backend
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

/// What one generation is asked for, as the flags or an entry of the config
/// file give it.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::{Backend, CodegenSettings, Layout, Loader};
///
/// let settings = CodegenSettings {
///     output: "src/ui.rs".into(),
///     types: None,
///     backend: Backend::Html,
///     layout: Layout::File,
///     loader: Loader::ImportMap,
///     only: Vec::new(),
///     except: Vec::new(),
///     rename: Vec::new(),
///     strip_prefix: None,
///     meta: false,
///     serde: false,
///     tokens: Vec::new(),
///     used: false,
///     import_base: None,
/// };
/// assert_eq!(settings.backend, Backend::default());
/// ```
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CodegenSettings {
    /// A `.rs` file, or a directory.
    pub output: PathBuf,
    /// Directory of the `.d.ts` files the manifests' module paths map onto.
    pub types: Option<PathBuf>,
    /// What the generated code plugs into.
    pub backend: Backend,
    /// How the module is laid out.
    pub layout: Layout,
    /// How the page loads the library.
    pub loader: Loader,
    /// Globs of the tags to keep.
    pub only: Vec<TagGlob>,
    /// Globs of the tags to drop.
    pub except: Vec<TagGlob>,
    /// Rules that rename tags, the first match wins.
    pub rename: Vec<RenameRule>,
    /// Literal tag prefix to omit from generated Rust names.
    pub strip_prefix: Option<String>,
    /// Emit reflection metadata (`PROPERTIES`, `EVENTS`, `SLOTS`, `PARTS`, `STATES`, `CSS_PROPERTIES`).
    pub meta: bool,
    /// Emit manual `serde::Serialize` and `serde::Deserialize` impls on literal-union enums.
    pub serde: bool,
    /// CSS files whose `--*` custom properties become `pub mod tokens` constants.
    pub tokens: Vec<PathBuf>,
    /// Filter generated elements to components used in project sources.
    pub used: bool,
    /// URL prefix for self-hosted/CDN import map entries.
    pub import_base: Option<ImportBase>,
}

pub use crate::error::{Error, Errors, PlacementProblem, Source};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rstest::rstest;

    use crate::{
        codegen::{
            DataAttributeName, Diagnostic, GlobProblem, InvalidDataAttributeName, Member,
            RenameProblem, RenameRule, RuleError, TagGlob, Unsupported, capitalised,
        },
        element::TagName,
    };

    #[test]
    fn data_attribute_names_exclude_non_ascii_tag_characters() {
        let name = "data-café";
        assert_eq!(name.parse::<DataAttributeName>(), Err(InvalidDataAttributeName(name.into())));
    }

    #[rstest]
    #[case::prefix("sl-*", Ok(()))]
    #[case::exact("sl-button", Ok(()))]
    #[case::question("sl-?utton", Ok(()))]
    #[case::digits_and_dots("x-1.2_a", Ok(()))]
    #[case::empty("", Err(GlobProblem::Empty))]
    #[case::upper("SL-*", Err(GlobProblem::UpperCase("sl-*".to_owned())))]
    #[case::upper_in_a_bad_glob("SL *", Err(GlobProblem::Character('S')))]
    #[case::star_only("*", Ok(()))]
    #[case::quote_and_star("x-\"*", Err(GlobProblem::Character('"')))]
    #[case::upper_and_space("X Y", Err(GlobProblem::Character('X')))]
    #[case::space("sl button", Err(GlobProblem::Character(' ')))]
    #[case::quote("sl-\"", Err(GlobProblem::Character('"')))]
    fn parses_tag_globs(#[case] text: &str, #[case] expected: Result<(), GlobProblem>) {
        assert_eq!(text.parse::<TagGlob>().map(|_| ()), expected);
    }

    #[rstest]
    #[case::prefix("sl-*=acme-*", Ok("sl-*=acme-*"))]
    #[case::exact("sl-button=acme-btn", Ok("sl-button=acme-btn"))]
    #[case::affix("sl-*=sl-*-v2", Ok("sl-*=sl-*-v2"))]
    #[case::equals_in_to("a-*=b-*=c", Err(RuleError::ToGlob(GlobProblem::Character('='))))]
    #[case::no_equals("sl-x", Err(RuleError::NotARule("sl-x".to_owned())))]
    #[case::empty_from("=x-*", Err(RuleError::FromGlob(GlobProblem::Empty)))]
    #[case::empty_to("x-*=", Err(RuleError::ToGlob(GlobProblem::Empty)))]
    #[case::upper_to("x-*=X-*", Err(RuleError::ToGlob(GlobProblem::UpperCase("x-*".to_owned()))))]
    #[case::two_stars("a-*-*=b-*", Err(RuleError::Pair(RenameProblem::MoreThanOneStar)))]
    #[case::two_stars_to("a-*=b-*-*", Err(RuleError::Pair(RenameProblem::MoreThanOneStar)))]
    #[case::unequal("sl-*=acme", Err(RuleError::Pair(RenameProblem::UnequalStars)))]
    #[case::unequal_back("sl-button=acme-*", Err(RuleError::Pair(RenameProblem::UnequalStars)))]
    #[case::question("sl-?utton=acme-button", Err(RuleError::Pair(RenameProblem::QuestionMark)))]
    #[case::question_to("sl-*=acme-?", Err(RuleError::Pair(RenameProblem::QuestionMark)))]
    fn parses_rename_rules(#[case] text: &str, #[case] expected: Result<&str, RuleError>) {
        let parsed = text.parse::<RenameRule>().map(|rule| rule.to_string());
        assert_eq!(parsed, expected.map(str::to_owned));
    }

    // Each case builds its diagnostic from the tag `x-a`, as a TagName cannot
    // be made without a fallible parse.
    #[rstest]
    #[case::invalid_package_json(
        |_| Diagnostic::InvalidPackageJson {
            path: PathBuf::from("a/package.json"),
            problem: "expected value at line 1".to_owned(),
        },
        "a/package.json: expected value at line 1",
        "SOFI0601"
    )]
    #[case::missing_dependency(
        |_| Diagnostic::MissingDependency { name: "@acme/ui".to_owned(), version: "1.2.3".to_owned() },
        "dependency @acme/ui@1.2.3 is not in the cache; run sofi fetch",
        "SOFI0610"
    )]
    #[case::unused_rename(
        |_| Diagnostic::UnusedRename { from: "sl-*".to_owned() },
        "rename \"sl-*\" renames no kept tag",
        "SOFI0611"
    )]
    #[case::unused_glob(
        |_| Diagnostic::UnusedGlob { glob: "x-b*".to_owned(), closest: None },
        "tag glob \"x-b*\" matches no tag",
        "SOFI0613"
    )]
    #[case::unused_glob_closest(
        |tag| Diagnostic::UnusedGlob { glob: "x-b*".to_owned(), closest: Some(tag) },
        "tag glob \"x-b*\" matches no tag; did you mean \"x-a\"?",
        "SOFI0613"
    )]
    #[case::unused_data_attribute(
        |_| Diagnostic::UnusedDataAttribute { name: "data-legacy".parse().unwrap() },
        "data-attribute \"data-legacy\" in [build].data-attributes is unused",
        "SOFI0622"
    )]
    #[case::duplicate_tag(
        |tag| Diagnostic::DuplicateTag { tag, module: "m.js".to_owned() },
        "duplicate tag <x-a> in \"m.js\", keeping the first",
        "SOFI0602"
    )]
    #[case::invalid_tag(
        |_| Diagnostic::InvalidTag { tag: "Plain".to_owned(), module: "m.js".to_owned() },
        "tag \"Plain\" in \"m.js\" is not a custom element name, skipping it",
        "SOFI0603"
    )]
    #[case::invalid_name(
        |tag| Diagnostic::InvalidName { tag, name: "a b".to_owned() },
        "<x-a> name \"a b\" is not a markup name, skipping it",
        "SOFI0604"
    )]
    #[case::unsupported_name(
        |tag| Diagnostic::Unsupported {
            backend: "maud",
            tag,
            what: Unsupported::Name("a b".to_owned()),
        },
        "<x-a> \"a b\" is not a maud markup name, no prop",
        "SOFI0606"
    )]
    #[case::unsupported_tag(
        |tag| Diagnostic::Unsupported { backend: "maud", tag, what: Unsupported::Tag },
        "<x-a> is not a valid Maud tag, no component markup",
        "SOFI0605"
    )]
    #[case::invalid_dependency(
        |tag| Diagnostic::InvalidDependency { tag, dependency: "Plain".to_owned() },
        "<x-a> depends on \"Plain\", which is not a custom element name",
        "SOFI0607"
    )]
    #[case::unknown_dependency(
        |tag: TagName| Diagnostic::UnknownDependency { tag: tag.clone(), dependency: tag },
        "<x-a> depends on <x-a>, which the manifest does not declare",
        "SOFI0608"
    )]
    #[case::unresolved(
        |tag| Diagnostic::Unresolved {
            tag,
            member: Member::Property,
            name: "a\nb".to_owned(),
            ty: "TemplateResult | undefined".to_owned(),
        },
        "<x-a> property a\\nb: type \"TemplateResult | undefined\" is not modelled",
        "SOFI0609"
    )]
    fn diagnostics_explain_generation_problems(
        #[case] diagnostic: fn(TagName) -> Diagnostic,
        #[case] text: &str,
        #[case] code: &str,
    ) {
        let issue = diagnostic("x-a".parse().unwrap());
        assert_eq!(issue.to_string(), text);
        assert_eq!(issue.diagnostic_code(), code);
    }

    #[test]
    fn capitalised_keeps_non_ascii_and_empty_names() {
        assert_eq!(capitalised("maud"), "Maud");
        assert_eq!(capitalised("éclair"), "Éclair");
        assert_eq!(capitalised("ß"), "SS");
        assert_eq!(capitalised(""), "");
    }
}
