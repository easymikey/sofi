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

mod cargo;
mod declarations;
mod diff;
mod disk;
mod elements;
mod emit;
mod error;
mod importmap;
mod inputs;
mod lint;
mod manifest;
#[expect(
    missing_docs,
    reason = "model types for ports, named after the manifest fields"
)]
mod model;
mod plan;
mod resolution;
mod tag;

use std::path::{Path, PathBuf};

pub use backend::{Backend, Content, Equality, Html, Interop, Scripts, Setters};
pub use diff::{Change, Impact};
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
pub use importmap::ImportBase;
use inputs::PackageJson;
pub use lint::{Finding, FindingKind, Linter, Syntax};
pub use plan::{Effect, FeatureTable, Plan};
#[doc(hidden)] pub use resolution::{cache_root, package_dir};
pub use tag::{InvalidTagName, TagName};
pub mod backend;
pub use backend::Unsupported;

/// The generated module and what the person running sofi should hear about.
#[derive(Debug)]
pub struct Generated {
    /// The Rust module.
    pub code: String,
    /// What went wrong without stopping generation.
    pub diagnostics: Vec<Diagnostic>,
    /// The `.d.ts` files read to resolve named types, sorted.
    pub read_files: Vec<PathBuf>,
    /// What a [`Plan`] needs to place the module.
    parts: plan::Parts,
}

impl std::fmt::Display for Generated {
    /// The one-file Rust module.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}

impl Generated {
    /// `self`, or [`Error::NothingSelected`] when the module emits no
    /// element; `manifest` is the manifest as given.
    pub(crate) fn nonempty(self, manifest: &str) -> Result<Self, Errors> {
        if self.elements().is_empty() {
            Err(Error::NothingSelected {
                manifest: PathBuf::from(manifest),
                hint: self.diagnostics.iter().find_map(|diagnostic| {
                    let Diagnostic::UnusedGlob { closest, .. } = diagnostic else {
                        return None;
                    };
                    closest.as_ref().map(ToString::to_string)
                }),
            }
            .into())
        } else {
            Ok(self)
        }
    }

    /// The elements the module emits, under their renamed tags.
    pub(crate) fn elements(&self) -> &[model::Element] {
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

/// Every element of the manifest JSON, which `path` names.
fn lowered(
    manifest_json: &str,
    path: &Path,
    package: Option<&declarations::Declarations>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Vec<model::Element>, Error> {
    let manifest = parse_manifest(manifest_json, path)?;
    Ok(model::elements(&manifest, package, diagnostics))
}

/// What changes for Rust users between the elements of two modules, in tag
/// order. `None` is a module without elements, as when `only` and `except`
/// keep none of one side's.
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
pub fn diff<'a>(
    old: impl Into<Option<&'a Generated>>,
    new: impl Into<Option<&'a Generated>>,
) -> Vec<Change> {
    diff::elements(
        old.into().map_or(&[], Generated::elements),
        new.into().map_or(&[], Generated::elements),
    )
}

/// The generation [`Elements::generate`] runs: the tag filter and the rename
/// come as `tags` and `rename`, the `.d.ts` files as `package`. A bad glob,
/// an invalid renamed tag and a malformed manifest are all reported
/// together.
pub(crate) fn generate_core(
    manifest_json: &str,
    source: &str,
    backend: &dyn backend::Erased,
    package: Option<&declarations::Declarations>,
    package_json: Option<&PackageJson>,
    tags: &Tags,
    rename: &Rename,
) -> Result<Generated, Errors> {
    let mut diagnostics = Vec::new();
    let all = lowered(manifest_json, Path::new(source), package, &mut diagnostics)
        .map_err(Errors::from);
    let rules = rename.parse();
    let known: Vec<&str> = all.as_ref().map_or_else(
        |_| Vec::new(),
        |all| all.iter().map(|e| e.tag.as_str()).collect(),
    );
    let selection = tags.parse_among(&known);
    // Without a selection nothing says what the module emits: check every tag.
    let checked = match (&all, &selection, &rules) {
        (Ok(all), Err(_), Ok(rules)) => {
            elements::invalid_tags(all.iter(), backend.scripts(), rules)
        }
        _ => Ok(()),
    };
    let (((all, selection), rules), ()) =
        error::both(error::both(error::both(all, selection), rules), checked)?;
    if all.is_empty() {
        return Err(Error::NoElements {
            manifest: PathBuf::from(source),
        }
        .into());
    }
    let (mut elements, mut dependencies, rename_diagnostics) =
        emitted(all, &selection, &rules, backend.scripts())?;
    diagnostics.extend(rename_diagnostics);
    let unresolved: Vec<Diagnostic> = elements
        .iter()
        .filter_map(|element| {
            let names: Vec<String> = element
                .attributes
                .iter()
                .filter(|attribute| {
                    matches!(attribute.ty.kind, model::AttributeKind::Unknown(_))
                })
                .map(|attribute| attribute.name.clone())
                .chain(
                    element
                        .properties
                        .iter()
                        .filter(|property| {
                            matches!(property.kind, model::AttributeKind::Unknown(_))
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
            ..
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
    let imports = import_map(package_json, &elements, &dependencies);
    let (printed, structs) = emit::file(
        &elements,
        &dependencies.iter().collect::<Vec<_>>(),
        source,
        backend,
        &imports,
    )?;
    let code = printed.code();
    let read_files = package
        .map(declarations::Declarations::read_files)
        .unwrap_or_default();
    Ok(Generated {
        code,
        diagnostics,
        read_files,
        parts: plan::Parts::new(printed, elements, &structs),
    })
}

/// The JSON import map of the library whose package.json is `package_json`:
/// its dependencies, its name and the modules of `elements` and `dependencies`.
fn import_map(
    package_json: Option<&PackageJson>,
    elements: &[model::Element],
    dependencies: &[model::Element],
) -> String {
    package_json
        .and_then(|found| {
            let value = found.value.as_ref().ok()?;
            Some(
                found.imports.with_library(
                    value,
                    elements
                        .iter()
                        .chain(dependencies)
                        .map(|element| element.module.as_str()),
                ),
            )
        })
        .unwrap_or_default()
        .json()
}

/// The elements, the dependencies and the rename diagnostics of [`emitted`].
type Emitted = (Vec<model::Element>, Vec<model::Element>, Vec<Diagnostic>);

/// What the module emits of the `all` elements: those `selection` keeps and,
/// with `scripts` included, the dependencies reached from them, all renamed
/// by `rules`, the dependencies in tag order; with the diagnostics for globs
/// that match no tag of `all`, for rules that rename none of them and for
/// dependencies `all` lacks. A tag that `rules` make invalid is an error only
/// when the module emits it.
fn emitted(
    all: Vec<model::Element>,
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
    kept: impl Iterator<Item = &'a model::Element> + Clone,
    all: &'a [model::Element],
) -> (Vec<&'a model::Element>, Vec<Unknown>) {
    let seen = kept.clone().map(|element| element.tag.clone()).collect();
    let (found, unknown) = reachable(edges(kept), seen, all);
    let found: std::collections::BTreeMap<&str, &model::Element> = found
        .into_iter()
        .map(|element| (element.tag.as_str(), element))
        .collect();
    (found.into_values().collect(), unknown)
}

/// Each dependency of `elements` keyed by the tag that renders it.
fn edges<'a>(
    elements: impl Iterator<Item = &'a model::Element>,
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
    all: &[model::Element],
) -> (Vec<&model::Element>, Vec<Unknown>) {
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
    let found: Vec<&model::Element> =
        found.into_iter().filter_map(Result::ok).collect();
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

/// What editors show for one element: VS Code custom data and the like.
#[derive(Debug, serde::Serialize)]
pub struct CustomDataElement {
    /// The custom element tag.
    pub tag: String,
    /// The description, else the summary.
    pub description: Option<String>,
    /// Attributes, own and inherited.
    pub attributes: Vec<EditorAttribute>,
    /// CSS custom properties, own and inherited.
    pub css_properties: Vec<CustomDataName>,
    /// CSS shadow parts, own and inherited.
    pub parts: Vec<CustomDataName>,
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
pub struct CustomDataName {
    /// The name.
    pub name: String,
    /// The first line of its description.
    pub description: String,
}

/// The editor metadata of a [`Generated`] module, one [`CustomDataElement`]
/// each, under the tags the module emits.
///
/// ```no_run
/// # fn main() -> Result<(), sofi_core::Errors> {
/// use sofi_core::{CustomDataData, html::Elements};
///
/// let generated = Elements::new("custom-elements.json").generate()?;
/// let CustomDataData(elements) = CustomDataData::from(&generated);
/// # let _ = elements;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, serde::Serialize)]
pub struct CustomDataData(pub Vec<CustomDataElement>);

impl From<&Generated> for CustomDataData {
    fn from(generated: &Generated) -> Self {
        Self(editor_elements(generated.elements()))
    }
}

/// The editor metadata of `elements`.
fn editor_elements(elements: &[model::Element]) -> Vec<CustomDataElement> {
    let names = |list: &[model::Named]| {
        list.iter()
            .map(|item| CustomDataName {
                name: item.name.clone(),
                description: item.description.clone(),
            })
            .collect()
    };
    elements
        .iter()
        .map(|element| CustomDataElement {
            description: element.description.clone().or(element.summary.clone()),
            attributes: element
                .attributes
                .iter()
                .map(|attribute| EditorAttribute {
                    name: attribute.name.clone(),
                    description: attribute.description.clone(),
                    values: match &attribute.ty.kind {
                        model::AttributeKind::Union(members)
                        | model::AttributeKind::Alias { members, .. } => members
                            .iter()
                            .filter_map(|member| match member {
                                model::UnionMember::StringLiteral { value, .. } => {
                                    Some(value.clone())
                                }
                                model::UnionMember::NumberLiteral { text, .. } => {
                                    Some(text.clone())
                                }
                                model::UnionMember::String
                                | model::UnionMember::Number
                                | model::UnionMember::Boolean => None,
                            })
                            .collect(),
                        model::AttributeKind::String
                        | model::AttributeKind::Number
                        | model::AttributeKind::Boolean
                        | model::AttributeKind::Json(_)
                        | model::AttributeKind::JsOnly(_)
                        | model::AttributeKind::Unknown(_) => Vec::new(),
                    },
                })
                .collect(),
            css_properties: element
                .style
                .css_properties
                .iter()
                .map(|item| CustomDataName {
                    name: item.name.clone(),
                    description: item.description.clone(),
                })
                .collect(),
            parts: names(&element.style.parts),
            tag: element.tag.to_string(),
        })
        .collect()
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
    fn diff_against_no_module_adds_or_removes_every_element() -> Result<(), Errors> {
        let module = generated("button.json")?;
        let added = diff(None, &module);
        let removed = diff(&module, None);
        assert_eq!(added.len(), module.elements().len());
        assert!(added.iter().all(|change| change.what == "element added"));
        assert_eq!(removed.len(), added.len());
        assert!(
            removed
                .iter()
                .all(|change| change.what == "element removed")
        );
        Ok(())
    }

    #[test]
    fn diff_of_a_module_with_itself_is_empty() -> Result<(), Errors> {
        let module = generated("button.json")?;
        assert_eq!(diff(&module, &module), Vec::new());
        Ok(())
    }
}

// Carries the `compile_fail` doctests of tests/compile_fail.md: what generated
// code must not offer is pinned by the compiler, not by text.
#[cfg(doctest)]
#[doc = include_str!("../tests/compile_fail.md")]
struct CompileFail;
