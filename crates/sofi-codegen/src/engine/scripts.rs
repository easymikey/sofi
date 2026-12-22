//! Projects the prepared elements onto the script generator's inputs.

use proc_macro2::{Ident, TokenStream};
use quote::format_ident;

use crate::{
    engine::{
        PreparedModule,
        ident::{self, Names},
    },
    ir::Element,
    scripts::{Script, registration_with_stylesheets},
};

/// The renderer and the build catalog must refer to the same allocated variants.
pub(in crate::engine) fn items(
    input: &PreparedModule<'_>,
    structs: &[Ident],
    tag: Option<&Ident>,
) -> Option<(Vec<Ident>, TokenStream)> {
    let (tag, imports) = tag.zip(input.imports.as_ref())?;
    let elements = input.elements.iter().chain(input.dependencies);
    let variants = variants(elements.clone());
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
    let tokens = registration_with_stylesheets(tag, &scripts, !input.stylesheets.is_empty());
    Some((variants, tokens))
}

/// The variant of each element: its manifest name in `UpperCamelCase`, numbered
/// when two elements share one.
pub(in crate::engine) fn variants<'a>(elements: impl Iterator<Item = &'a Element>) -> Vec<Ident> {
    elements
        .scan(Names::default(), |taken, element| {
            Some(format_ident!("{}", taken.fresh(&ident::pascal(element.manifest_tag.as_str()))))
        })
        .collect()
}
