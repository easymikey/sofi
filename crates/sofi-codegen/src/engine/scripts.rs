//! Projects the prepared elements onto the script generator's inputs.

use std::collections::BTreeMap;

use proc_macro2::{Ident, TokenStream};
use quote::format_ident;
use sofi_types::element::TagName;

use crate::{
    engine::{
        PreparedModule,
        ident::{self, Names},
    },
    ir::Element,
    scripts::{Script, StylesheetHead, registration_with_stylesheets},
};

/// The renderer and the build catalog must refer to the same allocated variants.
pub(in crate::engine) fn items(
    input: &PreparedModule<'_>,
    structs: &[Ident],
    tag: Option<&Ident>,
    context: &[TagName],
) -> Option<(Vec<Ident>, TokenStream)> {
    let (tag, imports) = tag.zip(input.imports.as_ref())?;
    let elements = input.elements.iter().chain(input.dependencies);
    let variants = variants(elements.clone(), context);
    let scripts: Vec<_> = elements
        .zip(&variants)
        .enumerate()
        .map(|(index, (element, variant))| {
            let module = element.module.as_str();
            Script {
                tag: &element.tag,
                variant,
                builder: structs.get(index),
                module,
                dependencies: &element.dependency_tags,
                preload: imports.preload_urls.get(module).map(String::as_str),
            }
        })
        .collect();
    let stylesheets = if input.stylesheets.is_empty() {
        StylesheetHead::Absent
    } else {
        StylesheetHead::Included
    };
    let tokens = registration_with_stylesheets(tag, &scripts, stylesheets);
    Some((variants, tokens))
}

/// The variant of each element: its manifest name in `UpperCamelCase`, numbered
/// when two elements share one.
pub(in crate::engine) fn variants<'a>(
    elements: impl Iterator<Item = &'a Element>,
    context: &[TagName],
) -> Vec<Ident> {
    let mut taken = Names::default();
    // Dependencies follow the original builder set, including builders removed by pruning.
    let mut reserved: BTreeMap<_, _> =
        context.iter().map(|tag| (tag, allocate(&mut taken, tag))).collect();
    elements
        .map(|element| {
            let tag = &element.manifest_tag;
            let name = reserved.remove(tag).unwrap_or_else(|| allocate(&mut taken, tag));
            format_ident!("{}", name)
        })
        .collect()
}

pub(in crate::engine) fn allocate(taken: &mut Names, tag: &TagName) -> String {
    taken.fresh(&ident::pascal(tag.as_str()))
}
