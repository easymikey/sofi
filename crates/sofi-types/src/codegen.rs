//! Code generation settings and diagnostics shared across CLI, configuration, and codegen.

use alloc::collections::{BTreeMap, BTreeSet};
use core::{fmt, str::FromStr};
use std::path::PathBuf;

use crate::{
    element::{TagName, is_tag_char},
    import_base::ImportBase,
    package_name::PackageId,
};

/// Names an exact `data-*` attribute allowed in a typed Maud template.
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

impl_str_newtype!(
    DataAttributeName,
    err = InvalidDataAttributeName,
    parse = parse_data_attribute_name,
    doc = "Returns the full spelling, including the `data-` prefix."
);

fn is_valid_data_attribute_name(name: &str) -> bool {
    let allowed = |c: char| c == ':' || (c.is_ascii() && is_tag_char(c));
    name.strip_prefix("data-").is_some_and(|rest| !rest.is_empty() && rest.chars().all(allowed))
}

fn parse_data_attribute_name(name: &str) -> Result<DataAttributeName, InvalidDataAttributeName> {
    is_valid_data_attribute_name(name)
        .then(|| DataAttributeName(name.into()))
        .ok_or_else(|| InvalidDataAttributeName(name.to_owned()))
}

/// Reports a spelling that cannot be used as a [`DataAttributeName`].
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::{DataAttributeName, InvalidDataAttributeName};
/// let wildcard: Result<DataAttributeName, InvalidDataAttributeName> = "data-*".parse();
/// assert!(wildcard.is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid build.data-attributes entry `{0}`; expected a name like `data-id`")]
pub struct InvalidDataAttributeName(String);

/// Matches custom element tags using `*` and `?` wildcards.
///
/// # Examples
///
/// ```
/// # use sofi_types::codegen::{GlobProblem, TagGlob};
/// # fn main() -> Result<(), GlobProblem> {
/// let glob: TagGlob = "sl-icon-*".parse()?;
/// assert_eq!(glob.as_str(), "sl-icon-*");
/// assert_eq!("SL-*".parse::<TagGlob>(), Err(GlobProblem::UpperCase("sl-*".into())));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize)]
#[serde(try_from = "String")]
pub struct TagGlob(Box<str>);

impl_str_newtype!(
    TagGlob,
    err = GlobProblem,
    parse = parse_tag_glob,
    doc = "Returns the glob pattern as written."
);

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

/// Describes why a [`TagGlob`] pattern was rejected.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::{GlobProblem, TagGlob};
/// assert_eq!("".parse::<TagGlob>(), Err(GlobProblem::Empty));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlobProblem {
    /// Rejects an empty glob.
    #[error("the glob is empty")]
    Empty,
    /// Rejects a character disallowed in custom element names.
    #[error("the glob has {0:?}, which a custom element name cannot have")]
    Character(char),
    /// Rejects uppercase letters when the lowercase form is valid.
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

/// Describes why a pair of [`RenameRule`] patterns cannot rename tags.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::{RenameProblem, RenameRule, RuleError};
/// assert_eq!("a-*=b".parse::<RenameRule>(), Err(RuleError::Pair(RenameProblem::UnequalStars)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RenameProblem {
    /// Rejects patterns with more than one `*`.
    #[error("a pattern has more than one `*`")]
    MoreThanOneStar,
    /// Rejects mismatched `*` counts between source and target patterns.
    #[error("the patterns need the same number of `*`")]
    UnequalStars,
    /// Rejects `?` wildcards, which have no target counterpart.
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

/// Renames custom element tags using `FROM=TO` glob patterns with matching `*` wildcards.
///
/// # Examples
///
/// ```
/// # use sofi_types::codegen::{RenameRule, RuleError};
/// # fn main() -> Result<(), RuleError> {
/// let rule: RenameRule = "ui-*=x-*".parse()?;
/// assert_eq!((rule.from().as_str(), rule.to().as_str()), ("ui-*", "x-*"));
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
    /// Creates a rule renaming tags matching `from` to `to`.
    ///
    /// # Errors
    ///
    /// Returns [`RenameProblem`] when the wildcard counts differ or exceed one `*`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::RenameRule;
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

    /// Returns the source tag pattern.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::{RenameRule, RuleError};
    /// # fn main() -> Result<(), RuleError> {
    /// assert_eq!("a-*=b-*".parse::<RenameRule>()?.from().as_str(), "a-*");
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub const fn from(&self) -> &TagGlob {
        &self.from
    }

    /// Returns the target tag pattern.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_types::codegen::{RenameRule, RuleError};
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

/// Describes why a `FROM=TO` rename rule failed to parse.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::RenameRule;
/// let error = "sl-x".parse::<RenameRule>().err().map(|e| e.to_string());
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
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Plain markup strings.
    #[default]
    Html,
    /// `maud::Render` impls.
    Maud,
    /// A component per element.
    Dioxus,
    /// A module of leptos components.
    Leptos,
}

impl Backend {
    /// Returns the CLI `--backend` spelling of this backend.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::codegen::Backend;
    /// assert_eq!(Backend::Maud.name(), "maud");
    /// ```
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Maud => "maud",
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
    /// Returns the CLI `--layout` spelling of this layout.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi_types::codegen::Layout;
    /// assert_eq!(Layout::Features.name(), "features");
    /// ```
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

/// Records a non-fatal warning produced while generating Rust bindings.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::Diagnostic;
/// let warning = Diagnostic::UnusedRename { from: "sl-*".into() };
/// assert_eq!(warning.diagnostic_code(), "SOFI0611");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, thiserror::Error)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Diagnostic {
    /// Ignores an invalid `package.json` file.
    #[error("{}: {problem}", path.display())]
    InvalidPackageJson {
        /// Path to `package.json`.
        path: PathBuf,
        /// Parser failure description.
        problem: String,
    },
    /// Skips a duplicate custom element declaration in `module`.
    #[error("duplicate tag <{tag}> in {module:?}, keeping the first")]
    DuplicateTag {
        /// Repeated tag name.
        tag: TagName,
        /// Module path of the skipped declaration.
        module: String,
    },
    /// Skips a declaration whose tag is not a valid custom element name.
    #[error("tag {tag:?} in {module:?} is not a custom element name, skipping it")]
    InvalidTag {
        /// Raw tag spelling from the manifest.
        tag: String,
        /// Module path of the skipped declaration.
        module: String,
    },
    /// Skips an attribute or slot name that cannot appear safely in markup.
    #[error("<{tag}> name {name:?} is not a markup name, skipping it")]
    InvalidName {
        /// Element tag name.
        tag: TagName,
        /// Raw member name from the manifest.
        name: String,
    },
    /// Omits a tag or member that `backend` cannot express.
    #[error("<{tag}> {}", fmt_omission(backend, what))]
    Unsupported {
        /// Lowercase backend identifier.
        backend: &'static str,
        /// Element tag name.
        tag: TagName,
        /// Omitted construct.
        what: Unsupported,
    },
    /// Skips a dependency that is not a valid custom element name.
    #[error("<{tag}> depends on {dependency:?}, which is not a custom element name")]
    InvalidDependency {
        /// Declaring element tag.
        tag: TagName,
        /// Raw dependency spelling.
        dependency: String,
    },
    /// Notes a dependency tag that the manifest never declares.
    #[error("<{tag}> depends on <{dependency}>, which the manifest does not declare")]
    UnknownDependency {
        /// Declaring element tag.
        tag: TagName,
        /// Undeclared dependency tag.
        dependency: TagName,
    },
    /// Falls back to text or `JsValue` for an unmodelled TypeScript type.
    #[error("<{tag}> {member} {}: type {ty:?} is not modelled", name.escape_debug())]
    Unresolved {
        /// Declaring element tag.
        tag: TagName,
        /// Member category.
        member: Member,
        /// Member name.
        name: String,
        /// Raw type text from the manifest.
        ty: String,
    },
    /// Warns when a locked `.d.ts` dependency is missing from the local cache.
    #[error("dependency {name}@{version} is not in the cache; run sofi fetch")]
    MissingDependency {
        /// Package name.
        name: String,
        /// Locked version.
        version: String,
    },
    /// Warns when a `rename` rule matches no kept tag.
    #[error("rename {from:?} renames no kept tag")]
    UnusedRename {
        /// Source glob pattern.
        from: String,
    },
    /// Keeps the full Rust name when `strip-prefix` produces an invalid or colliding identifier.
    #[error("cannot shorten <{tag}> to {short:?}, keeping {kept}")]
    PrefixConflict {
        /// Original manifest tag.
        tag: TagName,
        /// Shortened candidate name.
        short: String,
        /// Retained Rust identifier.
        kept: String,
    },
    /// Warns when an `only` or `except` glob matches no manifest tag.
    #[error("tag glob {glob:?} matches no tag{}", fmt_suggestion(closest.as_ref()))]
    UnusedGlob {
        /// Unmatched glob pattern.
        glob: String,
        /// Closest manifest tag within edit distance 2.
        closest: Option<TagName>,
    },
    /// Warns when a `[build].data-attributes` entry never appears in scanned sources.
    #[error("data-attribute \"{name}\" in [build].data-attributes is unused")]
    UnusedDataAttribute {
        /// Unused data attribute name.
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

/// Describes the omission reported by [`Diagnostic::Unsupported`].
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::Unsupported;
///
/// let member = Unsupported::Name("icon.size".to_owned());
/// assert_ne!(member, Unsupported::Tag);
/// ```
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

fn fmt_omission<'a>(backend: &'a str, what: &'a Unsupported) -> impl fmt::Display + 'a {
    fmt::from_fn(move |f| match what {
        Unsupported::Name(name) => write!(f, "{name:?} is not a {backend} markup name, no prop"),
        Unsupported::Tag => {
            write!(f, "is not a valid {} tag, no component markup", capitalised(backend))
        }
    })
}

fn fmt_suggestion(closest: Option<&TagName>) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| match closest {
        Some(tag) => write!(f, "; did you mean {:?}?", tag.as_str()),
        None => Ok(()),
    })
}

fn capitalised(name: &str) -> String {
    name.chars().take(1).flat_map(char::to_uppercase).chain(name.chars().skip(1)).collect()
}

/// Configures a single Rust binding generation pass.
///
/// # Examples
///
/// ```
/// use sofi_types::codegen::{Backend, CodegenSettings};
///
/// let settings = CodegenSettings { output: "src/ui.rs".into(), ..CodegenSettings::default() };
/// assert_eq!(settings.backend, Backend::Html);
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
    fn rejects_non_ascii_data_attribute_names() {
        let name = "data-café";

        assert_eq!(name.parse::<DataAttributeName>(), Err(InvalidDataAttributeName(name.into())));
    }

    #[rstest]
    #[case::prefix("sl-*")]
    #[case::exact("sl-button")]
    #[case::question("sl-?utton")]
    #[case::digits_and_dots("x-1.2_a")]
    #[case::star_only("*")]
    fn parses_valid_tag_globs(#[case] text: &str) {
        let glob: TagGlob = text.parse().unwrap();

        assert_eq!(glob.as_str(), text);
    }

    #[rstest]
    #[case::empty("", GlobProblem::Empty)]
    #[case::upper("SL-*", GlobProblem::UpperCase("sl-*".to_owned()))]
    #[case::upper_in_bad_glob("SL *", GlobProblem::Character('S'))]
    #[case::quote_and_star("x-\"*", GlobProblem::Character('"'))]
    #[case::upper_and_space("X Y", GlobProblem::Character('X'))]
    #[case::space("sl button", GlobProblem::Character(' '))]
    #[case::quote("sl-\"", GlobProblem::Character('"'))]
    fn rejects_invalid_tag_globs(#[case] text: &str, #[case] expected: GlobProblem) {
        let err = text.parse::<TagGlob>().unwrap_err();

        assert_eq!(err, expected);
    }

    #[rstest]
    #[case::prefix("sl-*=acme-*")]
    #[case::exact("sl-button=acme-btn")]
    #[case::affix("sl-*=sl-*-v2")]
    fn parses_valid_rename_rules(#[case] text: &str) {
        let rule: RenameRule = text.parse().unwrap();

        assert_eq!(rule.to_string(), text);
    }

    #[rstest]
    #[case::equals_in_to("a-*=b-*=c", RuleError::ToGlob(GlobProblem::Character('=')))]
    #[case::no_equals("sl-x", RuleError::NotARule("sl-x".to_owned()))]
    #[case::empty_from("=x-*", RuleError::FromGlob(GlobProblem::Empty))]
    #[case::empty_to("x-*=", RuleError::ToGlob(GlobProblem::Empty))]
    #[case::upper_to("x-*=X-*", RuleError::ToGlob(GlobProblem::UpperCase("x-*".to_owned())))]
    #[case::two_stars("a-*-*=b-*", RuleError::Pair(RenameProblem::MoreThanOneStar))]
    #[case::two_stars_to("a-*=b-*-*", RuleError::Pair(RenameProblem::MoreThanOneStar))]
    #[case::unequal("sl-*=acme", RuleError::Pair(RenameProblem::UnequalStars))]
    #[case::unequal_back("sl-button=acme-*", RuleError::Pair(RenameProblem::UnequalStars))]
    #[case::question("sl-?utton=acme-button", RuleError::Pair(RenameProblem::QuestionMark))]
    #[case::question_to("sl-*=acme-?", RuleError::Pair(RenameProblem::QuestionMark))]
    fn rejects_invalid_rename_rules(#[case] text: &str, #[case] expected: RuleError) {
        let err = text.parse::<RenameRule>().unwrap_err();

        assert_eq!(err, expected);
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
    fn formats_generation_diagnostics(
        #[case] diagnostic: fn(TagName) -> Diagnostic,
        #[case] text: &str,
        #[case] code: &str,
    ) {
        let tag = "x-a".parse().unwrap();

        let issue = diagnostic(tag);

        assert_eq!(issue.to_string(), text);
        assert_eq!(issue.diagnostic_code(), code);
    }

    #[rstest]
    #[case::ascii("maud", "Maud")]
    #[case::accented("éclair", "Éclair")]
    #[case::expanding("ß", "SS")]
    #[case::empty("", "")]
    fn capitalizes_leading_character(#[case] input: &str, #[case] expected: &str) {
        assert_eq!(capitalised(input), expected);
    }
}
