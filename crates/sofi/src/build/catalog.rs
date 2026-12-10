//! The persisted selection index uses names assigned by codegen, including collisions and prefixes.
use super::{
    BuildError,
    project::{Library, Project},
};
use crate::{Cache, Elements, used::UsedMentions};
use serde::{Deserialize, Serialize};
use sofi_core::codegen::Backend;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize)]
pub(super) struct Component {
    tag: String,
    original: String,
    builder: Option<String>,
    variant: String,
    module: String,
    dependencies: Vec<String>,
}

pub(super) struct Generated {
    pub components: Vec<Component>,
    pub modules: BTreeMap<String, String>,
}

pub(super) fn select(rows: &[Component], mentions: &UsedMentions) -> BTreeSet<(String, String)> {
    let mut tags: BTreeSet<_> =
        rows.iter().filter(|row| mentioned(row, mentions)).map(|row| &row.tag).collect();
    while add_dependencies(rows, &mut tags) {}
    rows.iter()
        .filter(|r| tags.contains(&r.tag))
        .map(|r| (r.tag.clone(), r.module.clone()))
        .collect()
}

pub(super) fn unknown_warning(rows: &[Component], mentions: &UsedMentions) -> Option<String> {
    let unknown = mentions
        .markup_tags()
        .iter()
        .filter(|tag| {
            !rows.iter().any(|row| row.tag == tag.as_str() || row.original == tag.as_str())
        })
        .map(|tag| format!("<{tag}>"))
        .collect::<Vec<_>>();
    (!unknown.is_empty()).then(|| format!("no components selected; unknown custom tags: {}. Check the tag spelling and the libraries configured in Sofi.", unknown.join(", ")))
}

fn mentioned(row: &Component, mentions: &UsedMentions) -> bool {
    row.builder.as_ref().is_some_and(|builder| {
        mentions.matches(&row.tag, builder, &row.variant) || mentions.tags().contains(&row.original)
    })
}

fn add_dependencies<'a>(rows: &'a [Component], tags: &mut BTreeSet<&'a String>) -> bool {
    let next: Vec<_> = rows
        .iter()
        .filter(|row| tags.contains(&row.tag))
        .flat_map(|row| &row.dependencies)
        .collect();
    let before = tags.len();
    tags.extend(next);
    tags.len() != before
}

pub(super) fn generate(project: &Project, cache: Option<&Cache>) -> Result<Generated, BuildError> {
    let mut generated = Generated { components: Vec::new(), modules: BTreeMap::new() };
    for lib in &project.libs {
        let (rows, code) = match lib.settings.backend {
            Backend::Html => library::<crate::Html>(lib, project, cache),
            Backend::Maud => library::<crate::maud::Maud>(lib, project, cache),
            Backend::Askama => library::<crate::askama::Askama>(lib, project, cache),
            Backend::Leptos => library::<crate::leptos::Leptos>(lib, project, cache),
            Backend::Dioxus => library::<crate::dioxus::Dioxus>(lib, project, cache),
        }?;
        let name = sofi_core::config::rust_name(lib.name.as_str().trim_start_matches('@'));
        let name = format!("lib_{name}");
        generated.modules.insert(name.clone(), code).is_none().then_some(()).ok_or_else(|| {
            BuildError::InvalidInput(format!("conflicting library module name {name}"))
        })?;
        generated.components.extend(rows);
    }
    Ok(generated)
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
            tag: el.tag.to_string(),
            original: el.manifest_tag.to_string(),
            builder,
            variant,
            module: lib.bundle.clone().unwrap_or_else(|| el.module.as_str().to_owned()),
            dependencies: el.dependency_tags.iter().map(ToString::to_string).collect(),
        })
        .collect();
    Ok((rows, generated.module_source.code()))
}
