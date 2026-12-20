//! The generated Rust and the names that select its browser modules.

use super::{Element, Erased, Error, ModuleOptions, generate_module, scripts};
use crate::TagName;

pub(crate) struct BundleSource {
    pub(crate) code: String,
    pub(crate) entries: Vec<BundleEntry>,
}

pub(crate) struct BundleEntry {
    pub(crate) tag: TagName,
    pub(crate) original: TagName,
    pub(crate) module: String,
    pub(crate) dependencies: Vec<TagName>,
    /// A dependency can be reached through a builder but cannot itself select a bundle.
    pub(crate) names: Option<ElementNames>,
}

pub(crate) struct ElementNames {
    pub(crate) builder: String,
    pub(crate) variant: String,
}

pub(crate) fn generate_bundle(
    elements: &[Element],
    dependencies: &[Element],
    backend: &dyn Erased,
    options: ModuleOptions<'_>,
) -> Result<BundleSource, Error> {
    let generated = generate_module(elements, dependencies, backend, options)?;
    // The catalog also recognizes variant mentions when the backend emits no Tag enum.
    let variants = generated.tag_variants.unwrap_or_else(|| scripts::variants(elements.iter()));
    let names = generated
        .structs
        .into_iter()
        .zip(variants)
        .map(|(builder, variant)| ElementNames { builder, variant: variant.to_string() });
    let entries = elements
        .iter()
        .zip(names.map(Some))
        .chain(dependencies.iter().map(|element| (element, None)))
        .map(|(element, names)| BundleEntry {
            tag: element.tag.clone(),
            original: element.manifest_tag.clone(),
            module: element.module.as_str().to_owned(),
            dependencies: element.dependency_tags.clone(),
            names,
        })
        .collect();
    Ok(BundleSource { code: generated.source.code(), entries })
}
