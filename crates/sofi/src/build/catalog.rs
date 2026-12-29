//! The persisted selection index uses names assigned by codegen, including collisions and prefixes.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sofi_types::element::TagName;

use crate::{
    build::{
        bundle::PackageRegistry,
        error::BuildError,
        project::{Library, Project},
    },
    packages::Cache,
    plan::elements::{BundleSource, Elements},
    used::UsedMentions,
};

#[derive(Serialize, Deserialize)]
pub(in crate::build) struct Component {
    tag: TagName,
    builder: Option<String>,
    variant: String,
    module: EntrySpecifier,
    dependencies: Vec<TagName>,
}

impl Component {
    pub(in crate::build) fn tag(&self) -> &TagName {
        &self.tag
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct EntrySpecifier(String);

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(in crate::build) struct Selected(TagName, EntrySpecifier);

impl Selected {
    #[cfg(test)]
    fn tag(&self) -> &TagName {
        &self.0
    }

    pub(in crate::build) fn module(&self) -> &str {
        &self.1.0
    }
}

pub(in crate::build) struct Bindings {
    pub components: Vec<Component>,
    pub modules: BTreeMap<String, String>,
    pub schemas: Vec<String>,
}

pub(in crate::build) fn select(rows: &[Component], mentions: &UsedMentions) -> BTreeSet<Selected> {
    let mut tags: crate::Seen<_> =
        rows.iter().filter(|row| mentioned(row, mentions)).map(|row| &row.tag).collect();
    if tags.is_empty() {
        return BTreeSet::new();
    }
    // Keep every module sharing a tag contiguous without allocating a Vec per tag.
    let mut by_tag: Vec<_> = rows.iter().collect();
    by_tag.sort_unstable_by_key(|row| &row.tag);
    let mut frontier: Vec<_> = tags.iter().copied().collect();
    while !frontier.is_empty() {
        frontier = frontier
            .into_iter()
            .flat_map(|tag| dependencies(&by_tag, tag))
            .filter(|dep| crate::record(&mut tags, *dep))
            .collect();
    }
    rows.iter()
        .filter(|row| tags.contains(&row.tag))
        .map(|row| Selected(row.tag.clone(), row.module.clone()))
        .collect()
}

fn dependencies<'a>(
    by_tag: &'a [&'a Component],
    tag: &'a TagName,
) -> impl Iterator<Item = &'a TagName> {
    let start = by_tag.partition_point(|row| &row.tag < tag);
    let tail = by_tag.get(start..).unwrap_or_default();
    let matching = tail.iter().take_while(move |row| &row.tag == tag);
    matching.flat_map(|row| &row.dependencies)
}

pub(in crate::build) fn unknown_warning(
    rows: &[Component],
    mentions: &UsedMentions,
) -> Option<String> {
    let known: BTreeSet<_> = rows.iter().map(|row| row.tag.as_str()).collect();
    let unknown = mentions
        .markup_tags()
        .iter()
        .filter(|tag| !known.contains(tag.as_str()) && !is_local_component_tag(tag))
        .map(|tag| format!("<{tag}>"))
        .collect::<Vec<_>>();
    (!unknown.is_empty()).then(|| format!("no components selected; unknown custom tags: {}. Check the tag spelling and the libraries configured in Sofi.", unknown.join(", ")))
}

fn is_local_component_tag(tag: &str) -> bool {
    tag.strip_prefix("kit-").is_some_and(|rest| !rest.is_empty())
        || has_compound_local_marker(tag, "-kit-")
        || has_compound_local_marker(tag, "-ui-")
}

fn has_compound_local_marker(tag: &str, marker: &str) -> bool {
    let Some((prefix, component)) = tag.split_once(marker) else {
        return false;
    };
    !prefix.is_empty()
        && !prefix.starts_with('-')
        && !prefix.ends_with('-')
        && !prefix.contains("--")
        && !component.is_empty()
        && !component.starts_with('-')
}

fn mentioned(row: &Component, mentions: &UsedMentions) -> bool {
    row.builder
        .as_ref()
        .is_some_and(|builder| mentions.matches(row.tag.as_str(), builder, &row.variant))
}

pub(in crate::build) fn generate(
    project: &Project,
    cache: Option<&Cache>,
    registry: &PackageRegistry,
) -> Result<Bindings, BuildError> {
    let mut modules = BTreeMap::new();
    let (rows, schemas) = project
        .libs
        .iter()
        .filter_map(|lib| {
            library(lib, project, cache, registry).transpose().map(|result| (lib, result))
        })
        .map(|(lib, result)| {
            let (rows, code) = result?;
            let package = lib.name.as_str().trim_start_matches('@');
            let name = sofi_core::config::rust_name(&format!("lib_{package}"));
            add_module(&mut modules, name.clone(), code)?;
            Ok::<_, BuildError>((rows, name))
        })
        .collect::<Result<(Vec<_>, Vec<_>), _>>()?;
    Ok(Bindings { modules, schemas, components: rows.into_iter().flatten().collect() })
}

fn add_module(
    modules: &mut BTreeMap<String, String>,
    name: String,
    code: String,
) -> Result<(), BuildError> {
    match modules.entry(name) {
        std::collections::btree_map::Entry::Vacant(slot) => {
            slot.insert(code);
            Ok(())
        }
        std::collections::btree_map::Entry::Occupied(slot) => {
            Err(BuildError::InvalidInput(format!("conflicting library module name {}", slot.key())))
        }
    }
}

fn library(
    lib: &Library,
    project: &Project,
    cache: Option<&Cache>,
    registry: &PackageRegistry,
) -> Result<Option<(Vec<Component>, String)>, BuildError> {
    let elements = crate::build::configured_elements(Elements::new(&lib.manifest), &lib.settings)
        .package_registry(registry)
        .pins(project.pins.clone())
        .cache(cache.cloned());
    elements
        .bundle_source(
            project.data_attributes.as_ref(),
            lib.policy,
            crate::plan::elements::Target { version: project.maud, scope: lib.name.as_str() },
        )
        .map(|generated| generated.map(|source| catalog(source, lib.bundle.as_deref())))
        .map_err(|source| BuildError::Codegen {
            manifest: lib.manifest.clone(),
            source: Box::new(source),
        })
}

fn catalog(generated: BundleSource, bundle: Option<&str>) -> (Vec<Component>, String) {
    let rows = generated
        .elements
        .into_iter()
        .zip(generated.names.into_iter().map(Some))
        .chain(generated.dependencies.into_iter().map(|element| (element, None)))
        .map(|(element, names)| {
            // Persist dependency-only rows with no builder and the legacy empty variant.
            let (builder, variant) =
                names.map(|(builder, variant)| (Some(builder), variant)).unwrap_or_default();
            Component {
                tag: element.tag,
                builder,
                variant,
                module: EntrySpecifier(
                    bundle.unwrap_or_else(|| element.module.as_str()).to_owned(),
                ),
                dependencies: element.dependency_tags,
            }
        })
        .collect();
    (rows, generated.code)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod selection_tests {
    use std::collections::BTreeSet;

    use crate::{
        build::catalog::{Component, EntrySpecifier, Selected, select},
        used::{SourceFile, SourceKind, UsedMentions},
    };

    #[test]
    fn duplicate_tags_contribute_all_modules_and_dependencies() {
        let row = |tag: &str, module: &str, dependency: &str| Component {
            tag: tag.parse().unwrap(),
            builder: (module == "one").then(|| "Panel".to_owned()),
            variant: String::new(),
            module: EntrySpecifier(module.to_owned()),
            dependencies: vec![dependency.parse().unwrap()],
        };
        let rows = [
            row("x-panel", "one", "x-left"),
            row("x-left", "left", "x-panel"),
            row("x-panel", "two", "x-right"),
            row("x-right", "right", "x-missing"),
            row("x-other", "other", "x-panel"),
        ];
        let mentions = UsedMentions::scan(&[SourceFile {
            kind: SourceKind::Rust,
            text: "Panel::new()".to_owned(),
        }]);
        let selected = select(&rows, &mentions);
        assert_eq!(
            selected.iter().map(Selected::module).collect::<BTreeSet<_>>(),
            BTreeSet::from(["one", "two", "left", "right"])
        );
    }
}
