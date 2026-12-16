//! The persisted selection index uses names assigned by codegen, including collisions and prefixes.
use super::{
    BuildError,
    project::{Library, Project},
};
use crate::{Cache, Elements, TagName, used::UsedMentions};
use serde::{Deserialize, Serialize};
use sofi_core::codegen::Backend;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
pub(super) struct Component {
    tag: TagName,
    original: TagName,
    builder: Option<String>,
    variant: String,
    module: EntrySpecifier,
    dependencies: Vec<TagName>,
}

impl Component {
    pub(super) fn tag(&self) -> &str {
        self.tag.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct EntrySpecifier(String);

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub(super) struct Selected {
    tag: TagName,
    module: EntrySpecifier,
}

impl Selected {
    pub(super) fn module(&self) -> &str {
        &self.module.0
    }
}

// Keep the persisted state readable by older builds: [tag, module].
impl Serialize for Selected {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (&self.tag, &self.module).serialize(serializer)
    }
}

pub(super) struct Generated {
    pub components: Vec<Component>,
    pub modules: BTreeMap<String, String>,
}

pub(super) fn select(rows: &[Component], mentions: &UsedMentions) -> BTreeSet<Selected> {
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
            .filter(|dep| tags.record(*dep))
            .collect();
    }
    rows.iter()
        .filter(|r| tags.contains(&r.tag))
        .map(|r| Selected { tag: r.tag.clone(), module: r.module.clone() })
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

pub(super) fn unknown_warning(rows: &[Component], mentions: &UsedMentions) -> Option<String> {
    let known: BTreeSet<_> =
        rows.iter().flat_map(|row| [row.tag.as_str(), row.original.as_str()]).collect();
    let unknown = mentions
        .markup_tags()
        .iter()
        .filter(|tag| !known.contains(tag.as_str()))
        .map(|tag| format!("<{tag}>"))
        .collect::<Vec<_>>();
    (!unknown.is_empty()).then(|| format!("no components selected; unknown custom tags: {}. Check the tag spelling and the libraries configured in Sofi.", unknown.join(", ")))
}

fn mentioned(row: &Component, mentions: &UsedMentions) -> bool {
    row.builder.as_ref().is_some_and(|builder| {
        mentions.matches(row.tag.as_str(), builder, &row.variant)
            || mentions.tags().contains(row.original.as_str())
    })
}

pub(super) fn generate(project: &Project, cache: Option<&Cache>) -> Result<Generated, BuildError> {
    let mut modules = BTreeMap::new();
    let rows = project
        .libs
        .iter()
        .map(|lib| {
            let (rows, code) = match lib.settings.backend {
                Backend::Html => library::<crate::Html>(lib, project, cache),
                #[cfg(feature = "maud-macro")]
                Backend::Maud => library::<crate::maud::TypedMaud>(lib, project, cache),
                #[cfg(not(feature = "maud-macro"))]
                Backend::Maud => library::<crate::maud::Maud>(lib, project, cache),
                Backend::Askama => library::<crate::askama::Askama>(lib, project, cache),
                Backend::Leptos => library::<crate::leptos::Leptos>(lib, project, cache),
                Backend::Dioxus => library::<crate::dioxus::Dioxus>(lib, project, cache),
            }?;
            let package = lib.name.as_str().trim_start_matches('@');
            let name = sofi_core::config::rust_name(&format!("lib_{package}"));
            add_module(&mut modules, name, code)?;
            Ok::<_, BuildError>(rows)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Generated { modules, components: rows.into_iter().flatten().collect() })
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

fn library<B: crate::Backend + Default>(
    lib: &Library,
    project: &Project,
    cache: Option<&Cache>,
) -> Result<(Vec<Component>, String), BuildError> {
    let elements = super::configured_elements(Elements::<B>::new(&lib.manifest), &lib.settings)
        .pins(project.pins.clone())
        .cache(cache.cloned());
    let generated = elements.bundle_source().map_err(|source| BuildError::Codegen {
        manifest: lib.manifest.clone(),
        source: Box::new(source),
    })?;
    let variants = crate::codegen::scripts::element_variants(&generated.elements);
    let rows = generated
        .elements
        .iter()
        .zip(generated.structs)
        .zip(variants)
        .map(|((el, name), variant)| (el, Some(name), variant.to_string()))
        .chain(generated.dependencies.iter().map(|el| (el, None, String::new())))
        .map(|(el, builder, variant)| Component {
            tag: el.tag.clone(),
            original: el.manifest_tag.clone(),
            builder,
            variant,
            module: EntrySpecifier(
                lib.bundle.clone().unwrap_or_else(|| el.module.as_str().to_owned()),
            ),
            dependencies: el.dependency_tags.clone(),
        })
        .collect();
    Ok((rows, generated.module_source.code()))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::used::{SourceFile, SourceKind};

    #[test]
    fn duplicate_tags_contribute_all_modules_and_dependencies() {
        let row = |tag: &str, module: &str, dependency: &str| Component {
            tag: tag.parse().unwrap(),
            original: tag.parse().unwrap(),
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
