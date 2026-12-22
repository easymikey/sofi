//! Materializes the module and its compile-time-known asset table.
use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
};

use sofi_codegen::{Head, HeadMarkup, engine::bundle_source};
use sofi_core::codegen::Backend;

use crate::build::{
    bundle::link::BundledJs,
    catalog::{Bindings, Component},
    digest, invalid,
    project::Project,
    safe_destination, text_bytes, write_changed,
};

fn head_markup(backend: Backend) -> HeadMarkup {
    match backend {
        Backend::Maud => HeadMarkup::Maud,
        Backend::Askama => HeadMarkup::Askama,
        Backend::Html | Backend::Dioxus | Backend::Leptos => HeadMarkup::Text,
    }
}

fn asset_bytes(name: &str, path: &Path, styles: &BTreeSet<&str>) -> io::Result<Vec<u8>> {
    if styles.contains(name) { text_bytes(path) } else { sofi_fs::read(path) }
}

pub(in crate::build) fn write(
    out: &Path,
    project: &Project,
    bindings: &Bindings,
    js: &BundledJs,
) -> io::Result<BTreeSet<PathBuf>> {
    let filename = format!("bundle.{}.js", js.hash);
    let asset_dir = Path::new("sofi-assets");
    let bundle = asset_dir.join(&filename);
    write_changed(&safe_destination(out, &bundle)?, js.code.as_bytes())?;
    let ordered_styles: Vec<_> = project.styles.values().map(String::as_str).collect();
    let style_names: BTreeSet<_> = ordered_styles.iter().copied().collect();
    let (assets, styles): (Vec<_>, Vec<_>) = project
        .assets
        .iter()
        .map(|(name, source)| {
            let bytes = asset_bytes(name, source, &style_names)?;
            write_changed(&safe_destination(out, &asset_dir.join(name))?, &bytes)?;
            let asset = (name.as_str(), format!("\"{}\"", digest(&bytes)));
            let style = style_names
                .contains(name.as_str())
                .then(|| String::from_utf8(bytes))
                .transpose()
                .map_err(invalid)?;
            Ok((asset, style))
        })
        .collect::<io::Result<_>>()?;
    let styles = styles.into_iter().flatten().collect::<Vec<_>>();
    let tags: Vec<_> = bindings.components.iter().map(Component::tag).collect();
    let code = bundle_source(
        &bindings.modules,
        &styles,
        Head {
            mode: project.mode,
            markup: head_markup(project.backend),
            prefix: &project.prefix,
            styles: &ordered_styles,
            tags: &tags,
        },
        (&assets, &filename),
    )
    .map_err(invalid)?;
    write_changed(&safe_destination(out, Path::new(&project.module))?, code.as_bytes())?;
    Ok(project
        .assets
        .keys()
        .map(|name| asset_dir.join(name))
        .chain([bundle, PathBuf::from(&project.module)])
        .collect())
}

#[cfg(test)]
mod tests {
    use sofi_codegen::{Head, OutputMode, engine::bundle_source};
    use sofi_core::codegen::Backend;

    use crate::build::emit::head_markup;

    #[rstest::rstest]
    fn helper_syntax_and_router_presence_follow_the_selected_mode(
        #[values(Backend::Maud, Backend::Askama, Backend::Dioxus, Backend::Leptos, Backend::Html)]
        backend: Backend,
        #[values(OutputMode::Plain, OutputMode::Axum)] mode: OutputMode,
    ) {
        let source = bundle_source(
            &std::collections::BTreeMap::new(),
            &[],
            Head { mode, markup: head_markup(backend), prefix: "/vendor", styles: &[], tags: &[] },
            (&[("theme.css", "\"hash\"".into())], "bundle.js"),
        )
        .unwrap();
        syn::parse_file(&source).unwrap();
        let axum = matches!(mode, OutputMode::Axum);
        assert_eq!(source.contains("fn assets_router"), axum);
        assert_eq!(source.contains("/__sofi_reload"), axum);
    }
}
