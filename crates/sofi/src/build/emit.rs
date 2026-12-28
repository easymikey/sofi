//! Materializes the module and its compile-time-known asset table.
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
};

use sofi_codegen::{Head, HeadMarkup, engine::bundle_source, is_compressible_asset};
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
        Backend::Html | Backend::Dioxus | Backend::Leptos => HeadMarkup::Text,
    }
}

pub(in crate::build) fn styles(project: &Project) -> io::Result<BTreeMap<&str, String>> {
    project
        .styles
        .values()
        .map(|name| {
            let source = project
                .assets
                .get(name)
                .ok_or_else(|| invalid(format!("missing stylesheet: {name}")))?;
            let style = String::from_utf8(text_bytes(source)?).map_err(invalid)?;
            Ok((name.as_str(), style))
        })
        .collect()
}

fn gzip_bytes(bytes: &[u8]) -> io::Result<Vec<u8>> {
    use std::io::Write as _;

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(bytes)?;
    encoder.finish()
}

fn write_asset(
    (dest, gz_dest): (&Path, Option<&Path>),
    source: &Path,
    style: Option<&String>,
) -> io::Result<String> {
    let bytes = if let Some(style) = style {
        Cow::Borrowed(style.as_bytes())
    } else {
        Cow::Owned(crate::files::bounded::read(source)?)
    };
    write_changed(dest, &bytes)?;
    if let Some(gz_dest) = gz_dest {
        write_changed(gz_dest, &gzip_bytes(&bytes)?)?;
    }
    Ok(format!("\"{}\"", digest(&bytes)))
}

pub(in crate::build) fn write(
    out: &Path,
    project: &Project,
    bindings: &Bindings,
    (js, styles): (&BundledJs, BTreeMap<&str, String>),
) -> io::Result<BTreeSet<PathBuf>> {
    let filename = format!("bundle.{}.js", js.hash);
    let asset_dir = Path::new("sofi-assets");
    let bundle = asset_dir.join(&filename);
    write_changed(&safe_destination(out, &bundle)?, js.code.as_bytes())?;
    let bundle_gz =
        is_compressible_asset(&filename).then(|| asset_dir.join(format!("{filename}.gz")));
    if let Some(gz) = &bundle_gz {
        write_changed(&safe_destination(out, gz)?, &gzip_bytes(js.code.as_bytes())?)?;
    }
    let ordered_styles: Vec<_> = project.styles.values().map(String::as_str).collect();
    let assets = project
        .assets
        .iter()
        .map(|(name, source)| {
            let dest = safe_destination(out, &asset_dir.join(name))?;
            let gz_dest = is_compressible_asset(name)
                .then(|| safe_destination(out, &asset_dir.join(format!("{name}.gz"))))
                .transpose()?;
            let etag = write_asset((&dest, gz_dest.as_deref()), source, styles.get(name.as_str()))?;
            Ok((name.as_str(), etag))
        })
        .collect::<io::Result<Vec<_>>>()?;
    let styles = styles.into_values().collect::<Vec<_>>();
    let tags: Vec<_> = bindings.components.iter().map(Component::tag).collect();
    let source = bundle_source(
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
    let binding = sofi_codegen::engine::bundle_binding(&bindings.schemas).map_err(invalid)?;
    let code = format!("{source}\n{binding}\n");
    write_changed(&safe_destination(out, Path::new(&project.module))?, code.as_bytes())?;
    Ok(project
        .assets
        .keys()
        .flat_map(|name| {
            let raw = asset_dir.join(name);
            let gz = is_compressible_asset(name).then(|| asset_dir.join(format!("{name}.gz")));
            std::iter::once(raw).chain(gz)
        })
        .chain(std::iter::once(bundle))
        .chain(bundle_gz)
        .chain(std::iter::once(PathBuf::from(&project.module)))
        .collect())
}

#[cfg(test)]
mod tests {
    use sofi_codegen::{Head, OutputMode, engine::bundle_source};
    use sofi_core::codegen::Backend;

    use crate::build::emit::head_markup;

    #[rstest::rstest]
    fn helper_syntax_and_router_presence_follow_the_selected_mode(
        #[values(Backend::Maud, Backend::Dioxus, Backend::Leptos, Backend::Html)] backend: Backend,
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

    #[test]
    fn writes_deterministic_gzip_sidecars_and_cleans_stale_ones() {
        use std::io::Read as _;

        use sofi_test_common::fixture;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let out = root.join("out");
        let kit = root.join("kit");
        fixture::create_dir(&kit).unwrap();
        fixture::write(
            kit.join("package.json"),
            r#"{"name":"kit","version":"1.0.0","customElements":"cem.json"}"#,
        )
        .unwrap();
        fixture::write(
            kit.join("cem.json"),
            r#"{"modules":[{"path":"button.js","declarations":[{"name":"Button","customElement":true,"tagName":"x-button"}]}]}"#,
        )
        .unwrap();
        fixture::write(kit.join("button.js"), "console.log('v1');").unwrap();
        fixture::write(kit.join("theme.css"), "body { color: black; }").unwrap();
        fixture::write(kit.join("logo.png"), [0x89, b'P', b'N', b'G']).unwrap();
        fixture::create_dir(root.join("src")).unwrap();
        fixture::write(root.join("src/lib.rs"), "fn page() { html! { x-button {} } }").unwrap();
        fixture::write(
            root.join("sofi.toml"),
            "[dependencies]\nkit = { path = 'kit', assets = ['theme.css', 'logo.png'] }\n",
        )
        .unwrap();

        crate::build::sync_project(root, &out, None, OutputMode::Axum).unwrap();
        let assets_dir = out.join("sofi-assets");
        let js_v1 = crate::files::bounded::read_dir(&assets_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "js"))
            .unwrap();
        let gz_v1 = assets_dir.join(format!("{}.gz", js_v1.file_name().unwrap().to_str().unwrap()));
        assert!(crate::files::bounded::is_file(&gz_v1));

        let css_raw = fixture::read_text(assets_dir.join("kit@1.0.0/theme.css")).unwrap();
        let mut decoded = String::new();
        flate2::read::GzDecoder::new(
            crate::files::bounded::open(assets_dir.join("kit@1.0.0/theme.css.gz")).unwrap(),
        )
        .read_to_string(&mut decoded)
        .unwrap();
        assert_eq!(decoded, css_raw);
        assert_eq!(
            crate::files::bounded::metadata(assets_dir.join("kit@1.0.0/logo.png.gz"))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );

        fixture::write(kit.join("button.js"), "console.log('v2');").unwrap();
        crate::build::sync_project(root, &out, None, OutputMode::Axum).unwrap();
        assert_eq!(
            crate::files::bounded::metadata(&gz_v1).unwrap_err().kind(),
            std::io::ErrorKind::NotFound,
            "stale .gz should be removed"
        );
    }
}
