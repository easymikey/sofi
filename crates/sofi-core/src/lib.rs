// style: legacy
//! Rust types from a Custom Elements Manifest.
//!
//! [`generate_with`] reads a `custom-elements.json` and returns a Rust module
//! with a struct per element whose `Display` writes the element's HTML.
//!
//! ```
//! let manifest = r#"{
//!   "schemaVersion": "1.0.0",
//!   "modules": [{
//!     "kind": "javascript-module",
//!     "path": "greet.js",
//!     "declarations": [{
//!       "kind": "class",
//!       "name": "XGreet",
//!       "tagName": "x-greet",
//!       "customElement": true,
//!       "attributes": [{ "name": "name", "type": { "text": "string" } }]
//!     }]
//!   }]
//! }"#;
//! let generated = sofi_core::generate_with(
//!     manifest,
//!     "greet.json",
//!     &sofi_core::Options::default(),
//! )?;
//! assert!(generated.code.contains("pub struct XGreet"));
//! assert!(generated.diagnostics.is_empty());
//! # Ok::<(), sofi_core::Error>(())
//! ```

mod backend;
mod builder;
mod diff;
mod emit;
#[expect(
    missing_docs,
    reason = "model types for ports, named after the manifest fields"
)]
mod ir;
mod lint;
mod manifest;
mod named;

use std::path::{Path, PathBuf};

pub use backend::{
    Backend,
    Content,
    Equality,
    HtmlBackend,
    Interop,
    LayoutSupport,
    Scripts,
};
pub use builder::Builder;
pub use diff::{Change, Impact};
pub use emit::GENERATED_HEADER;
pub use lint::{Finding, FindingKind, Syntax};
pub mod port;

/// Everything that can stop a `sofi gen` run.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The manifest file could not be read.
    #[error("cannot read {}: {source}", path.display())]
    Read {
        /// The manifest path.
        path: PathBuf,
        /// Why reading failed.
        source: std::io::Error,
    },
    /// The output file could not be written.
    #[error("cannot write {}: {source}", path.display())]
    Write {
        /// The output path.
        path: PathBuf,
        /// Why writing failed.
        source: std::io::Error,
    },
    /// The manifest is not valid JSON of the expected shape.
    #[error("invalid manifest: {0}")]
    Manifest(#[from] serde_json::Error),
    /// A name in the manifest produced Rust that does not parse.
    #[error("cannot emit Rust: {0}")]
    Emit(#[from] syn::Error),
    /// Renaming produced a tag that is not a valid custom element name.
    #[error("renamed tag <{0}> is not a valid custom element name")]
    RenamedTag(String),
    /// Split output is only for ports whose `layouts()` allows it.
    #[error(
        "split output is not supported for the {} backend; write one file (drop --split / Builder::split)",
        capitalised(.0)
    )]
    SplitBackend(&'static str),
    /// A shared item names an element struct, so it cannot stay when the
    /// element's feature is off.
    #[error("cannot put elements behind features: {0} names them")]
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

/// Generates the Rust module for the manifest JSON; `source` names it in the
/// header. Named types are looked up in the `.d.ts` files under `package`, the
/// directory manifest module paths are relative to; unresolved names stay
/// `Unknown`.
///
/// # Errors
///
/// [`Error::Manifest`] for malformed JSON, [`Error::Emit`] when a name yields
/// invalid Rust.
pub fn generate(
    manifest_json: &str,
    source: &str,
    package: Option<&Path>,
) -> Result<String, Error> {
    let options = Options {
        package,
        ..Options::default()
    };
    generate_with(manifest_json, source, &options).map(|generated| generated.code)
}

/// What [`generate_with`] reads besides the manifest.
#[derive(Debug)]
pub struct Options<'a> {
    /// As `package` in [`generate`].
    pub package: Option<&'a Path>,
    /// Keep only elements whose tag matches one of these `*` globs; empty
    /// keeps all.
    pub tags: &'a [String],
    /// Drop elements whose tag matches one of these `*` globs.
    pub exclude_tags: &'a [String],
    /// What the generated module plugs into.
    pub backend: &'a dyn Backend,
    /// The package.json text; its `name`, `customElements` and `exports`
    /// turn module paths into import specifiers.
    pub package_json: Option<&'a str>,
    /// Tags starting with this prefix (empty: every tag) are renamed: the
    /// prefix becomes `tag_prefix_to` and `tag_suffix` is appended. Rust
    /// names keep the original tag; `MODULE` and `script_tags` still name
    /// the original module, so register the element under the new tag
    /// yourself.
    pub tag_prefix_from: &'a str,
    /// The prefix that replaces `tag_prefix_from`.
    pub tag_prefix_to: &'a str,
    /// Appended to every renamed tag.
    pub tag_suffix: &'a str,
    /// One file, or a module directory with a file per element.
    pub split: Split,
}

/// How the generated module is laid out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Split {
    /// One file.
    #[default]
    Off,
    /// `mod.rs` with what several elements share, and a file per element
    /// holding its struct and the types only it uses.
    Modules,
    /// As `Modules`, each element module behind the cargo feature named
    /// after its tag.
    Features,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            package: None,
            tags: &[],
            exclude_tags: &[],
            backend: &HtmlBackend,
            package_json: None,
            tag_prefix_from: "",
            tag_prefix_to: "",
            tag_suffix: "",
            split: Split::Off,
        }
    }
}

/// Something the person running sofi should hear about; the code is still
/// generated.
#[derive(Debug, PartialEq, Eq)]
pub enum Diagnostic {
    /// A later declaration of `tag` in `module`; it is skipped.
    DuplicateTag {
        /// The repeated tag.
        tag: String,
        /// The module path of the skipped declaration.
        module: String,
    },
    /// An attribute, property or event of `tag` whose name `backend` markup
    /// cannot express; the component has no prop for it.
    InvalidMarkupName {
        /// The backend whose markup omits it.
        backend: &'static str,
        /// The element's tag.
        tag: String,
        /// The skipped attribute, property or event name.
        name: String,
    },
    /// A tag that is not a token sequence, so `backend` markup omits it.
    InvalidMarkupTag {
        /// The lower-case name of the backend whose markup omits it.
        backend: &'static str,
        /// The invalid tag.
        tag: String,
    },
    /// A dependency of `tag` that the manifest does not declare, so
    /// `script_tags` cannot load its module.
    UnknownDependency {
        /// The element that renders it.
        tag: String,
        /// The undeclared tag.
        dependency: String,
    },
    /// Attributes and properties of the kept elements typed `Unknown`.
    Unresolved {
        /// How many there are.
        count: usize,
    },
}

/// The generated module and what the person running sofi should hear about.
#[derive(Debug)]
pub struct Generated {
    /// The Rust module.
    pub code: String,
    /// What went wrong without stopping generation.
    pub diagnostics: Vec<Diagnostic>,
    /// The `.d.ts` files read to resolve named types, sorted.
    pub read_files: Vec<PathBuf>,
    /// With [`Split`], `code` is `mod.rs` and these are the element files:
    /// name and text.
    pub files: Vec<(String, String)>,
    /// With [`Split::Features`], each feature and the features it enables.
    pub features: Vec<(String, Vec<String>)>,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateTag { tag, module } => {
                write!(f, "duplicate tag <{tag}> in {module}, keeping the first")
            }
            Self::InvalidMarkupName { backend, tag, name } => {
                write!(f, "<{tag}> {name} is not a {backend} markup name, no prop")
            }
            Self::InvalidMarkupTag { backend, tag } => {
                write!(
                    f,
                    "<{tag}> is not a valid {} tag, no component markup",
                    capitalised(backend)
                )
            }
            Self::UnknownDependency { tag, dependency } => {
                write!(
                    f,
                    "<{tag}> depends on <{dependency}>, which the manifest does not declare"
                )
            }
            Self::Unresolved { count } => {
                write!(f, "{count} attributes and properties typed Unknown")
            }
        }
    }
}

/// `name` with a capital first letter: how messages name a backend.
fn capitalised(name: &str) -> String {
    name.chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .chain(name.chars().skip(1))
        .collect()
}

/// The elements of the manifest JSON that `options` keeps.
fn kept_elements(
    manifest_json: &str,
    package: Option<&named::Package>,
    options: &Options<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<ir::Element>, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let mut elements = ir::elements(&manifest, package, diagnostics);
    elements.retain(|element| {
        let matches =
            |globs: &[String]| globs.iter().any(|glob| glob_match(glob, &element.tag));
        (options.tags.is_empty() || matches(options.tags))
            && !matches(options.exclude_tags)
    });
    Ok(elements)
}

/// What changes for Rust users between the elements of two manifests that
/// `options` keeps, in tag order; `options.package` resolves both.
///
/// # Errors
///
/// [`Error::Manifest`] when either manifest is malformed.
pub fn diff(
    old_json: &str,
    new_json: &str,
    options: &Options<'_>,
) -> Result<Vec<Change>, Error> {
    let package = options.package.map(named::Package::new);
    let mut ignored = Vec::new();
    let old = kept_elements(old_json, package.as_ref(), options, &mut ignored)?;
    let new = kept_elements(new_json, package.as_ref(), options, &mut ignored)?;
    Ok(diff::elements(&old, &new))
}

/// Applies the tag rename of `options` to tags and dependencies.
fn rename_tags(
    elements: &mut [ir::Element],
    options: &Options<'_>,
) -> Result<(), Error> {
    if options.tag_prefix_from.is_empty()
        && options.tag_prefix_to.is_empty()
        && options.tag_suffix.is_empty()
    {
        return Ok(());
    }
    let rename = |tag: &str| -> Result<Option<String>, Error> {
        let Some(rest) = tag.strip_prefix(options.tag_prefix_from) else {
            return Ok(None);
        };
        let renamed = format!("{}{rest}{}", options.tag_prefix_to, options.tag_suffix);
        let valid = renamed.starts_with(|c: char| c.is_ascii_lowercase())
            && renamed.contains('-')
            && !renamed
                .chars()
                .any(|c| c.is_uppercase() || c.is_whitespace());
        if valid {
            Ok(Some(renamed))
        } else {
            Err(Error::RenamedTag(renamed))
        }
    };
    for element in elements {
        if let Some(tag) = rename(&element.tag)? {
            element.tag = tag;
        }
        for dependency in &mut element.dependencies {
            if let Some(tag) = rename(dependency)? {
                *dependency = tag;
            }
        }
    }
    Ok(())
}

/// [`generate`] with tag filters, returning diagnostics as data.
///
/// # Errors
///
/// As [`generate`].
pub fn generate_with(
    manifest_json: &str,
    source: &str,
    options: &Options<'_>,
) -> Result<Generated, Error> {
    let package = options.package.map(named::Package::new);
    let mut diagnostics = Vec::new();
    let mut elements =
        kept_elements(manifest_json, package.as_ref(), options, &mut diagnostics)?;
    rename_tags(&mut elements, options)?;
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let mut all = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    rename_tags(&mut all, options)?;
    let count = elements
        .iter()
        .map(|element| {
            element
                .attributes
                .iter()
                .filter(|attribute| matches!(attribute.ty.kind, ir::Kind::Unknown(_)))
                .count()
                + element
                    .properties
                    .iter()
                    .filter(|property| matches!(property.kind, ir::Kind::Unknown(_)))
                    .count()
        })
        .sum();
    if let Some(package_json) = options
        .package_json
        .and_then(|text| serde_json::from_str(text).ok())
    {
        emit::specifiers(&mut elements, &package_json);
        emit::specifiers(&mut all, &package_json);
    }
    let backend = options.backend;
    let (dependencies, unknown) = match backend.scripts() {
        Scripts::Included => dependency_elements(&elements, &all),
        Scripts::Omitted => (Vec::new(), Vec::new()),
    };
    diagnostics.extend(unknown);
    if count > 0 {
        diagnostics.push(Diagnostic::Unresolved { count });
    }
    diagnostics.extend(backend.diagnostics(&elements));
    if options.split != Split::Off && backend.layouts() == LayoutSupport::SingleFileOnly
    {
        return Err(Error::SplitBackend(backend.name()));
    }
    let (mut code, structs) = emit::file(&elements, &dependencies, source, backend)?;
    let mut files = Vec::new();
    let mut features = Vec::new();
    if options.split == Split::Features {
        features = emit::features(&code, &elements, &structs)?;
    }
    if options.split != Split::Off {
        let split =
            emit::split(&code, &elements, &structs, options.split == Split::Features)?;
        code = split.shared;
        files = split.files;
    }
    let read_files = package
        .as_ref()
        .map(named::Package::read_files)
        .unwrap_or_default();
    Ok(Generated {
        code,
        diagnostics,
        read_files,
        files,
        features,
    })
}

/// The elements of `all` that `kept` elements render, directly or through
/// each other, and are not kept themselves, by tag; a diagnostic per
/// dependency `all` lacks.
fn dependency_elements<'a>(
    kept: &[ir::Element],
    all: &'a [ir::Element],
) -> (Vec<&'a ir::Element>, Vec<Diagnostic>) {
    let seen = kept.iter().map(|element| element.tag.clone()).collect();
    let (found, unknown) = reachable(edges(kept.iter()), seen, all);
    let found: std::collections::BTreeMap<&str, &ir::Element> = found
        .into_iter()
        .map(|element| (element.tag.as_str(), element))
        .collect();
    (found.into_values().collect(), unknown)
}

/// Each dependency of `elements` keyed by the tag that renders it.
fn edges<'a>(
    elements: impl Iterator<Item = &'a ir::Element>,
) -> std::collections::BTreeMap<String, String> {
    elements
        .flat_map(|element| {
            element
                .dependencies
                .iter()
                .map(|dependency| (dependency.clone(), element.tag.clone()))
        })
        .collect()
}

/// The elements of `all` reached from `pending` past the `seen` tags, and the
/// dependencies `all` lacks.
fn reachable(
    pending: std::collections::BTreeMap<String, String>,
    seen: std::collections::BTreeSet<String>,
    all: &[ir::Element],
) -> (Vec<&ir::Element>, Vec<Diagnostic>) {
    let fresh: Vec<(String, String)> = pending
        .into_iter()
        .filter(|(dependency, _)| !seen.contains(dependency))
        .collect();
    if fresh.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let seen = seen
        .into_iter()
        .chain(fresh.iter().map(|(dependency, _)| dependency.clone()))
        .collect();
    let (found, unknown): (Vec<_>, Vec<_>) = fresh
        .into_iter()
        .map(|(dependency, tag)| {
            all.iter()
                .find(|element| element.tag == dependency)
                .ok_or(Diagnostic::UnknownDependency { tag, dependency })
        })
        .partition(Result::is_ok);
    let found: Vec<&ir::Element> = found.into_iter().filter_map(Result::ok).collect();
    let (more, more_unknown) = reachable(edges(found.iter().copied()), seen, all);
    (
        found.into_iter().chain(more).collect(),
        unknown
            .into_iter()
            .filter_map(Result::err)
            .chain(more_unknown)
            .collect(),
    )
}

/// Whether `text` matches `glob`, where `*` stands for any run of characters.
fn glob_match(glob: &str, text: &str) -> bool {
    let mut parts = glob.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = rest.get(at + part.len()..).unwrap_or_default(),
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::{Builder, capitalised, glob_match};

    #[test]
    fn capitalised_keeps_non_ascii_and_empty_names() {
        assert_eq!(capitalised("maud"), "Maud");
        assert_eq!(capitalised("éclair"), "Éclair");
        assert_eq!(capitalised("ß"), "SS");
        assert_eq!(capitalised(""), "");
    }

    #[test]
    fn builder_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Builder>();
    }

    #[test]
    fn glob_matches_stars() {
        assert!(glob_match("sl-*", "sl-button"));
        assert!(glob_match("*-button", "sl-button"));
        assert!(glob_match("sl-*-*", "sl-icon-button"));
        assert!(glob_match("sl-button", "sl-button"));
        assert!(!glob_match("sl-button", "sl-buttons"));
        assert!(!glob_match("md-*", "sl-button"));
        assert!(!glob_match("x-*-x", "x-x"));
    }
}

/// How many attributes the manifest has and which type texts fall back to
/// `Unknown`, with their use counts, most used first.
#[derive(Debug)]
pub struct TypeCoverage {
    /// All attributes of all elements.
    pub attributes: usize,
    /// Unmodelled type texts and how many attributes use each.
    pub unknown: Vec<(String, usize)>,
    /// All JS properties without an attribute of all elements.
    pub properties: usize,
    /// Properties whose type only exists in JS.
    pub host_properties: usize,
    /// Properties whose type is not modelled.
    pub unknown_properties: usize,
    /// All events of all elements, inherited ones included.
    pub events: usize,
    /// Events with a `detail` type sofi models.
    pub detail_events: usize,
    /// Events whose type only exists in JS.
    pub host_events: usize,
    /// Slots, CSS parts, CSS custom properties and custom states of all
    /// elements, inherited ones included.
    pub style: [usize; 4],
}

/// Counts the attribute type texts that map to `Unknown`; `package` as in
/// [`generate`].
///
/// # Errors
/// [`Error::Manifest`] for malformed JSON.
pub fn type_coverage(
    manifest_json: &str,
    package: Option<&Path>,
) -> Result<TypeCoverage, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let package = package.map(named::Package::new);
    let elements = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    let mut attributes = 0;
    for attribute in elements.iter().flat_map(|element| &element.attributes) {
        attributes += 1;
        if let ir::Kind::Unknown(text) = &attribute.ty.kind {
            *counts.entry(text.clone()).or_default() += 1;
        }
    }
    let properties: Vec<&ir::Property> = elements
        .iter()
        .flat_map(|element| &element.properties)
        .collect();
    let host_properties = properties
        .iter()
        .filter(|property| matches!(property.kind, ir::Kind::Host(_)))
        .count();
    let unknown_properties = properties
        .iter()
        .filter(|property| matches!(property.kind, ir::Kind::Unknown(_)))
        .count();
    let events: Vec<&ir::Event> = elements
        .iter()
        .flat_map(|element| &element.events)
        .collect();
    let count = |want: fn(&ir::Detail) -> bool| {
        events.iter().filter(|event| want(&event.detail)).count()
    };
    let detail_events = count(|detail| matches!(detail, ir::Detail::Mapped(_)));
    let host_events = count(|detail| matches!(detail, ir::Detail::Host));
    let mut unknown: Vec<_> = counts.into_iter().collect();
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(TypeCoverage {
        attributes,
        unknown,
        properties: properties.len(),
        host_properties,
        unknown_properties,
        events: events.len(),
        detail_events,
        host_events,
        style: elements.iter().fold([0; 4], |[a, b, c, d], element| {
            let style = &element.style;
            [
                a + style.slots.len(),
                b + style.parts.len(),
                c + style.css_properties.len(),
                d + style.states.len(),
            ]
        }),
    })
}

/// What editors show for one element: VS Code custom data and the like.
#[derive(Debug)]
pub struct EditorElement {
    /// The custom element tag.
    pub tag: String,
    /// The description, else the summary.
    pub description: Option<String>,
    /// Attributes, own and inherited.
    pub attributes: Vec<EditorAttribute>,
    /// CSS custom properties, own and inherited.
    pub css_properties: Vec<EditorName>,
    /// CSS shadow parts, own and inherited.
    pub parts: Vec<EditorName>,
}

/// An attribute and the literal values its type allows.
#[derive(Debug)]
pub struct EditorAttribute {
    /// The attribute name.
    pub name: String,
    /// Its description, if any.
    pub description: Option<String>,
    /// String and number literals of its union, in source order.
    pub values: Vec<String>,
}

/// A name and the first line of its description, empty when absent.
#[derive(Debug)]
pub struct EditorName {
    /// The name.
    pub name: String,
    /// The first line of its description.
    pub description: String,
}

/// The editor metadata of every element, under the tags `options` renames
/// them to; `package` as in [`generate`].
///
/// # Errors
/// [`Error::Manifest`] for malformed JSON, [`Error::RenamedTag`] as in
/// [`generate_with`].
pub fn editor_data(
    manifest_json: &str,
    package: Option<&Path>,
    options: &Options<'_>,
) -> Result<Vec<EditorElement>, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let package = package.map(named::Package::new);
    let mut elements = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    rename_tags(&mut elements, options)?;
    let names = |list: &[ir::Named]| {
        list.iter()
            .map(|item| EditorName {
                name: item.name.clone(),
                description: item.description.clone(),
            })
            .collect()
    };
    Ok(elements
        .into_iter()
        .map(|element| EditorElement {
            description: element.description.clone().or(element.summary.clone()),
            attributes: element
                .attributes
                .iter()
                .map(|attribute| EditorAttribute {
                    name: attribute.name.clone(),
                    description: attribute.description.clone(),
                    values: match &attribute.ty.kind {
                        ir::Kind::Union(members) | ir::Kind::Named { members, .. } => {
                            members
                                .iter()
                                .filter_map(|member| match member {
                                    ir::Member::StringLiteral { value, .. } => {
                                        Some(value.clone())
                                    }
                                    ir::Member::NumberLiteral { text, .. } => {
                                        Some(text.clone())
                                    }
                                    ir::Member::String
                                    | ir::Member::Number
                                    | ir::Member::Boolean => None,
                                })
                                .collect()
                        }
                        ir::Kind::String
                        | ir::Kind::Number
                        | ir::Kind::Boolean
                        | ir::Kind::Json(_)
                        | ir::Kind::Host(_)
                        | ir::Kind::Unknown(_) => Vec::new(),
                    },
                })
                .collect(),
            css_properties: element
                .style
                .css_properties
                .iter()
                .map(|item| EditorName {
                    name: item.name.clone(),
                    description: item.description.clone(),
                })
                .collect(),
            parts: names(&element.style.parts),
            tag: element.tag,
        })
        .collect())
}

/// Checks the custom elements in `source` against the manifest: unknown
/// elements with the library's tag prefix, attributes, literal values and
/// slots; tags as `options` renames them, `package` as in [`generate`].
///
/// # Errors
/// [`Error::Manifest`] for malformed JSON, [`Error::RenamedTag`] as in
/// [`generate_with`].
pub fn lint(
    manifest_json: &str,
    package: Option<&Path>,
    options: &Options<'_>,
    source: &str,
    syntax: Syntax,
) -> Result<Vec<Finding>, Error> {
    let manifest: manifest::Manifest = serde_json::from_str(manifest_json)?;
    let package = package.map(named::Package::new);
    let mut elements = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    rename_tags(&mut elements, options)?;
    Ok(lint::Checker::new(&elements).check(source, syntax))
}

/// [`lint`] on an HTML string with default options, for tests of pages that
/// use the manifest's elements.
///
/// ```
/// let manifest = r#"{"schemaVersion": "1.0.0", "modules": [{
///   "kind": "javascript-module", "path": "b.js",
///   "declarations": [{"kind": "class", "name": "XB", "tagName": "x-b",
///     "customElement": true,
///     "attributes": [{"name": "size", "type": {"text": "'s' | 'l'"}}]}]}]}"#;
/// assert!(sofi_core::check_html(manifest, r#"<x-b size="s"></x-b>"#).is_empty());
/// assert_eq!(
///     sofi_core::check_html(manifest, r#"<x-b size="m"></x-b>"#).len(),
///     1
/// );
/// ```
///
/// # Panics
/// When the manifest is malformed.
#[cfg(feature = "test-util")]
#[must_use]
#[expect(clippy::panic, reason = "a test helper; a bad manifest fails the test")]
pub fn check_html(manifest_json: &str, html: &str) -> Vec<Finding> {
    match lint(manifest_json, None, &Options::default(), html, Syntax::Html) {
        Ok(findings) => findings,
        Err(error) => panic!("sofi_core::check_html: {error}"),
    }
}
