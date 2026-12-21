//! Projects the prepared elements onto the script generator's inputs.

use crate::Script;
use crate::engine::{Element, Ident, Names, PreparedModule, TokenStream, format_ident, pascal};

/// The renderer and the build catalog must refer to the same allocated variants.
pub(in crate::engine) fn items(
    input: &PreparedModule<'_>,
    structs: &[Ident],
    tag: Option<&Ident>,
) -> Option<(Vec<Ident>, TokenStream)> {
    let (tag, imports) = tag.zip(input.imports.as_ref())?;
    let rows = input.elements.iter().chain(input.dependencies);
    let variants = variants(rows.clone());
    let scripts: Vec<_> = rows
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
    let tokens = crate::registration(tag, &scripts);
    Some((variants, tokens))
}

/// The variant of each row: its manifest name in `UpperCamelCase`, numbered
/// when two rows share one.
pub(in crate::engine) fn variants<'a>(rows: impl Iterator<Item = &'a Element>) -> Vec<Ident> {
    rows.scan(Names::default(), |taken, row| {
        Some(format_ident!("{}", taken.fresh(&pascal(row.manifest_tag.as_str()))))
    })
    .collect()
}
