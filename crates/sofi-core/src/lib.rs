// style: legacy
//! Rust types from a Custom Elements Manifest.
//!
//! A build script describes the elements to generate with [`Elements`] and
//! places the module with [`Plan`]; [`Plan::run`] writes it under `OUT_DIR`.
//!
//! ```no_run
//! use sofi_core::{Plan, html};
//!
//! Plan::file(
//!     "elements.rs",
//!     html::Elements::new(
//!         "node_modules/@shoelace-style/shoelace/dist/custom-elements.json",
//!     )
//!     .only(["sl-*"]),
//! )
//! .run()?;
//! # Ok::<(), sofi_core::Errors>(())
//! ```
//!
//! [`Plan::write_to`] writes under another directory and [`Plan::check`]
//! reports the [`Effect`]s without writing; [`Elements::generate`] returns the
//! module of one manifest, whose `Display` is the code.

mod backend;
mod cargo;
mod diff;
mod disk;
mod elements;
mod emit;
mod error;
#[expect(
    missing_docs,
    reason = "model types for ports, named after the manifest fields"
)]
mod ir;
mod lint;
mod manifest;
mod named;
mod plan;
mod tag;

use std::path::{Path, PathBuf};

pub use backend::{Backend, Content, Equality, Html, Interop, Scripts, Setters};
pub use diff::{Change, Impact};
use disk::PackageJson;
pub use elements::{Elements, html};
use elements::{Rename, Tags};
use emit::GENERATED_HEADER;
pub use error::{
    Diagnostic,
    Error,
    Errors,
    GlobProblem,
    PlacementProblem,
    RenameProblem,
};
pub use lint::{Finding, FindingKind, Linter, Syntax};
pub use plan::{Effect, FeatureTable, Plan};
pub use tag::{InvalidTagName, TagName};
pub mod port;
pub use port::Unsupported;

/// Generates the Rust module for the manifest JSON; `source` names it in the
/// header. Named types are looked up in the `.d.ts` files under `package`, the
/// directory manifest module paths are relative to; unresolved names stay
/// `Unknown`.
///
/// # Errors
///
/// [`Error::Json`] for malformed JSON, [`Error::Emit`] when a name yields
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
    pub backend: &'a dyn backend::Erased,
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
            backend: &Html,
            package_json: None,
            tag_prefix_from: "",
            tag_prefix_to: "",
            tag_suffix: "",
            split: Split::Off,
        }
    }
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
    /// What a [`Plan`] needs to place the module.
    parts: plan::Parts,
}

impl std::fmt::Display for Generated {
    /// The one-file Rust module.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.module())
    }
}

impl Generated {
    /// The elements the module emits, under their renamed tags.
    pub(crate) fn elements(&self) -> &[ir::Element] {
        &self.parts.elements
    }

    /// What went wrong without stopping generation.
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.iter()
    }
}

/// The manifest JSON parsed; `path` names it in the error.
fn parse_manifest(
    manifest_json: &str,
    path: &Path,
) -> Result<manifest::Manifest, Error> {
    serde_json::from_str(manifest_json).map_err(|source| Error::Json {
        path: path.to_path_buf(),
        source,
    })
}

/// What names a manifest that came as text, in an [`Error::Json`].
const UNNAMED: &str = "<manifest>";

/// Every element of the manifest JSON, which `path` names.
fn lowered(
    manifest_json: &str,
    path: &Path,
    package: Option<&named::Declarations>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<ir::Element>, Error> {
    let manifest = parse_manifest(manifest_json, path)?;
    Ok(ir::elements(&manifest, package, diagnostics))
}

/// What changes for Rust users between the elements of two modules, in tag
/// order.
///
/// ```no_run
/// # fn main() -> Result<(), sofi_core::Errors> {
/// use sofi_core::html::Elements;
///
/// let old = Elements::new("old/custom-elements.json").generate()?;
/// let new = Elements::new("new/custom-elements.json").generate()?;
/// let changes = sofi_core::diff(&old, &new);
/// # let _ = changes;
/// # Ok(())
/// # }
/// ```
#[must_use]
pub fn diff(old: &Generated, new: &Generated) -> Vec<Change> {
    diff::elements(old.elements(), new.elements())
}

/// Applies the tag rename of `options` to tags and dependencies.
fn rename_tags(
    elements: Vec<ir::Element>,
    options: &Options<'_>,
) -> Result<Vec<ir::Element>, Error> {
    Rename::from_options(options)
        .parse()
        .and_then(|rules| elements::rename_elements(elements, &rules))
        .map_err(Errors::first)
}

/// [`generate`] with tag filters, returning diagnostics as data. Of several
/// problems only the first is returned; [`Elements::generate`] returns all.
///
/// # Errors
///
/// As [`generate`].
pub fn generate_with(
    manifest_json: &str,
    source: &str,
    options: &Options<'_>,
) -> Result<Generated, Error> {
    generate_core(
        manifest_json,
        source,
        options,
        declarations(manifest_json, options.package).as_ref(),
        options
            .package_json
            .map(|text| PackageJson::parse(PathBuf::from("package.json"), text))
            .as_ref(),
        &Tags::from_options(options),
        &Rename::from_options(options),
    )
    .map_err(Errors::first)
}

/// The `.d.ts` files under `package` that the types of the manifest JSON
/// come from; none without a package or when the manifest is malformed,
/// which generation reports.
fn declarations(
    manifest_json: &str,
    package: Option<&Path>,
) -> Option<named::Declarations> {
    let manifest = serde_json::from_str(manifest_json).ok()?;
    package.map(|root| disk::load(root, &manifest))
}

/// The generation both [`generate_with`] and [`Elements::generate`] run:
/// `options` supplies everything but the tag filter and the rename, which
/// come as `tags` and `rename`, and the `.d.ts` files as `package`. A bad
/// glob, an invalid renamed tag and a malformed manifest are all reported
/// together.
pub(crate) fn generate_core(
    manifest_json: &str,
    source: &str,
    options: &Options<'_>,
    package: Option<&named::Declarations>,
    package_json: Option<&PackageJson>,
    tags: &Tags,
    rename: &Rename,
) -> Result<Generated, Errors> {
    let mut diagnostics = Vec::new();
    let all = lowered(manifest_json, Path::new(source), package, &mut diagnostics)
        .map_err(Errors::from);
    let rules = rename.parse();
    let selection = tags.parse();
    let backend = options.backend;
    // Without a selection nothing says what the module emits: check every tag.
    let checked = match (&all, &selection, &rules) {
        (Ok(all), Err(_), Ok(rules)) => {
            elements::invalid_tags(all.iter(), backend.scripts(), rules)
        }
        _ => Ok(()),
    };
    let (((all, selection), rules), ()) =
        error::both(error::both(error::both(all, selection), rules), checked)?;
    let (mut elements, mut dependencies, rename_diagnostics) =
        emitted(all, &selection, &rules, backend.scripts())?;
    diagnostics.extend(rename_diagnostics);
    let unresolved: Vec<Diagnostic> = elements
        .iter()
        .filter_map(|element| {
            let names: Vec<String> = element
                .attributes
                .iter()
                .filter(|attribute| matches!(attribute.ty.kind, ir::Kind::Unknown(_)))
                .map(|attribute| attribute.name.clone())
                .chain(
                    element
                        .properties
                        .iter()
                        .filter(|property| {
                            matches!(property.kind, ir::Kind::Unknown(_))
                        })
                        .map(|property| property.name.clone()),
                )
                .collect();
            (!names.is_empty()).then(|| Diagnostic::Unresolved {
                tag: element.tag.clone(),
                names,
            })
        })
        .collect();
    match package_json {
        Some(PackageJson {
            value: Ok(value), ..
        }) => {
            emit::specifiers(&mut elements, value);
            emit::specifiers(&mut dependencies, value);
        }
        Some(PackageJson {
            path,
            value: Err(problem),
        }) => {
            diagnostics.push(Diagnostic::InvalidPackageJson {
                path: path.clone(),
                problem: problem.clone(),
            });
        }
        None => {}
    }
    diagnostics.extend(unresolved);
    diagnostics.extend(backend.diagnostics(&elements));
    let (printed, structs) = emit::file(
        &elements,
        &dependencies.iter().collect::<Vec<_>>(),
        source,
        backend,
    )?;
    let mut code = printed.code();
    let whole = (options.split != Split::Off).then(|| code.clone());
    let mut files = Vec::new();
    let mut features = Vec::new();
    if options.split == Split::Features {
        features = emit::features(&printed, &elements, &structs)?;
    }
    if options.split != Split::Off {
        let split = emit::split(
            &printed,
            &elements,
            &structs,
            options.split == Split::Features,
        )?;
        code = split.shared;
        files = split.files;
    }
    let read_files = package
        .map(named::Declarations::read_files)
        .unwrap_or_default();
    Ok(Generated {
        code,
        diagnostics,
        read_files,
        files,
        features,
        parts: plan::Parts::new(whole, printed, elements, &structs),
    })
}

/// The elements, the dependencies and the rename diagnostics of [`emitted`].
type Emitted = (Vec<ir::Element>, Vec<ir::Element>, Vec<Diagnostic>);

/// What the module emits of the `all` elements: those `selection` keeps and,
/// with `scripts` included, the dependencies reached from them, all renamed
/// by `rules`, the dependencies in tag order; with the diagnostics for globs
/// that match no tag of `all`, for rules that rename none of them and for
/// dependencies `all` lacks. A tag that `rules` make invalid is an error only
/// when the module emits it.
fn emitted(
    all: Vec<ir::Element>,
    selection: &elements::Selection,
    rules: &elements::Rules,
    scripts: Scripts,
) -> Result<Emitted, Errors> {
    let unused_globs: Vec<_> = selection
        .unused(all.iter().map(|element| element.tag.as_str()))
        .collect();
    let (kept, others): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|element| selection.keeps(element.tag.as_str()));
    let (reached, unknown) = match scripts {
        Scripts::Included => dependency_elements(kept.iter(), &others),
        Scripts::Omitted => (Vec::new(), Vec::new()),
    };
    let tags = || kept.iter().chain(reached.iter().copied());
    elements::invalid_tags(tags(), scripts, rules)?;
    let mut diagnostics = unused_globs;
    diagnostics.extend(rules.unused(tags().map(|element| element.tag.as_str())));
    diagnostics.extend(unknown.into_iter().map(|(tag, dependency)| {
        Diagnostic::UnknownDependency {
            tag: rules.rename_or_keep(&tag),
            dependency: rules.rename_or_keep(&dependency),
        }
    }));
    let reached: std::collections::BTreeSet<String> = reached
        .iter()
        .map(|element| element.tag.to_string())
        .collect();
    let mut dependencies = elements::rename_all(
        others
            .into_iter()
            .filter(|element| reached.contains(element.tag.as_str())),
        rules,
    )?;
    dependencies.sort_by(|a, b| a.tag.cmp(&b.tag));
    dependencies.dedup_by(|a, b| a.tag == b.tag);
    let elements = elements::rename_all(kept, rules)?;
    Ok((elements, dependencies, diagnostics))
}

/// An element tag and a dependency of it that the manifest lacks.
type Unknown = (TagName, TagName);

/// The elements of `all` that `kept` elements render, directly or through
/// each other, and are not kept themselves, by tag, and the
/// dependencies `all` lacks.
fn dependency_elements<'a>(
    kept: impl Iterator<Item = &'a ir::Element> + Clone,
    all: &'a [ir::Element],
) -> (Vec<&'a ir::Element>, Vec<Unknown>) {
    let seen = kept.clone().map(|element| element.tag.clone()).collect();
    let (found, unknown) = reachable(edges(kept), seen, all);
    let found: std::collections::BTreeMap<&str, &ir::Element> = found
        .into_iter()
        .map(|element| (element.tag.as_str(), element))
        .collect();
    (found.into_values().collect(), unknown)
}

/// Each dependency of `elements` keyed by the tag that renders it.
fn edges<'a>(
    elements: impl Iterator<Item = &'a ir::Element>,
) -> std::collections::BTreeMap<TagName, TagName> {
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
    pending: std::collections::BTreeMap<TagName, TagName>,
    seen: std::collections::BTreeSet<TagName>,
    all: &[ir::Element],
) -> (Vec<&ir::Element>, Vec<Unknown>) {
    let fresh: Vec<(TagName, TagName)> = pending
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
                .ok_or((tag, dependency))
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
/// [`Error::Json`] for malformed JSON.
pub fn type_coverage(
    manifest_json: &str,
    package: Option<&Path>,
) -> Result<TypeCoverage, Error> {
    let manifest = parse_manifest(manifest_json, Path::new(UNNAMED))?;
    let package = package.map(|root| disk::load(root, &manifest));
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
#[derive(Debug, serde::Serialize)]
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
#[derive(Debug, serde::Serialize)]
pub struct EditorAttribute {
    /// The attribute name.
    pub name: String,
    /// Its description, if any.
    pub description: Option<String>,
    /// String and number literals of its union, in source order.
    pub values: Vec<String>,
}

/// A name and the first line of its description, empty when absent.
#[derive(Debug, serde::Serialize)]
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
/// [`Error::Json`] for malformed JSON, [`Error::RenamedTag`] as in
/// [`generate_with`].
pub fn editor_data(
    manifest_json: &str,
    package: Option<&Path>,
    options: &Options<'_>,
) -> Result<Vec<EditorElement>, Error> {
    let manifest = parse_manifest(manifest_json, Path::new(UNNAMED))?;
    let package = package.map(|root| disk::load(root, &manifest));
    let elements = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    let elements = rename_tags(elements, options)?;
    Ok(editor_elements(&elements))
}

/// The editor metadata of a [`Generated`] module, one [`EditorElement`]
/// each, under the tags the module emits.
///
/// ```no_run
/// # fn main() -> Result<(), sofi_core::Errors> {
/// use sofi_core::{EditorData, html::Elements};
///
/// let generated = Elements::new("custom-elements.json").generate()?;
/// let EditorData(elements) = EditorData::from(&generated);
/// # let _ = elements;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, serde::Serialize)]
pub struct EditorData(pub Vec<EditorElement>);

impl From<&Generated> for EditorData {
    fn from(generated: &Generated) -> Self {
        Self(editor_elements(generated.elements()))
    }
}

/// The editor metadata of `elements`.
fn editor_elements(elements: &[ir::Element]) -> Vec<EditorElement> {
    let names = |list: &[ir::Named]| {
        list.iter()
            .map(|item| EditorName {
                name: item.name.clone(),
                description: item.description.clone(),
            })
            .collect()
    };
    elements
        .iter()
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
            tag: element.tag.to_string(),
        })
        .collect()
}

/// Checks the custom elements in `source` against the manifest: unknown
/// elements with the library's tag prefix, attributes, literal values and
/// slots; tags as `options` renames them, `package` as in [`generate`].
///
/// # Errors
/// [`Error::Json`] for malformed JSON, [`Error::RenamedTag`] as in
/// [`generate_with`].
pub fn lint(
    manifest_json: &str,
    package: Option<&Path>,
    options: &Options<'_>,
    source: &str,
    syntax: Syntax,
) -> Result<Vec<Finding>, Error> {
    let manifest = parse_manifest(manifest_json, Path::new(UNNAMED))?;
    let package = package.map(|root| disk::load(root, &manifest));
    let elements = ir::elements(&manifest, package.as_ref(), &mut Vec::new());
    let elements = rename_tags(elements, options)?;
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

#[cfg(test)]
#[expect(
    clippy::panic_in_result_fn,
    reason = "assertions in tests that use `?`"
)]
mod tests {
    use super::*;

    /// The elements of the fixture manifest `name` of this crate's tests.
    fn generated(name: &str) -> Result<Generated, Errors> {
        html::Elements::new(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .generate()
    }

    #[test]
    fn linter_finds_what_the_json_entry_point_finds() -> Result<(), Errors> {
        let source = "<x-button varient></x-button><sl-button></sl-button>";
        let manifest = include_str!("../tests/fixtures/button.json");
        let old = lint(manifest, None, &Options::default(), source, Syntax::Html);
        let new = Linter::new(&generated("button.json")?).check(source, Syntax::Html);
        assert_eq!(old.ok(), Some(new));
        Ok(())
    }

    #[test]
    fn editor_data_has_the_tags_the_json_entry_point_has() -> Result<(), Errors> {
        let manifest = include_str!("../tests/fixtures/button.json");
        let tags = |elements: &[EditorElement]| -> Vec<String> {
            elements.iter().map(|element| element.tag.clone()).collect()
        };
        let old =
            editor_data(manifest, None, &Options::default()).map_err(Errors::from)?;
        let EditorData(new) = EditorData::from(&generated("button.json")?);
        assert_eq!(tags(&old), tags(&new));
        Ok(())
    }

    #[test]
    fn diff_of_a_module_with_itself_is_empty() -> Result<(), Errors> {
        let module = generated("button.json")?;
        assert_eq!(diff(&module, &module), Vec::new());
        Ok(())
    }
}
