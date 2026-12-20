//! Projects the private element model onto the script generator's inputs.

use super::{Element, Ident, ModuleImports, Names, TokenStream, format_ident, pascal};
use sofi_codegen::Script;

/// The renderer and the build catalog must refer to the same allocated variants.
pub(super) fn items(
    (elements, structs): (&[Element], &[Ident]),
    dependencies: &[Element],
    tag: &Ident,
    imports: &ModuleImports<'_>,
) -> (Vec<Ident>, TokenStream) {
    let rows = elements.iter().chain(dependencies);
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
    let tokens = sofi_codegen::registration(tag, &scripts);
    (variants, tokens)
}

/// The variant of each row: its manifest name in `UpperCamelCase`, numbered
/// when two rows share one.
pub(super) fn variants<'a>(rows: impl Iterator<Item = &'a Element>) -> Vec<Ident> {
    rows.scan(Names::default(), |taken, row| {
        Some(format_ident!("{}", taken.fresh(&pascal(row.manifest_tag.as_str()))))
    })
    .collect()
}
