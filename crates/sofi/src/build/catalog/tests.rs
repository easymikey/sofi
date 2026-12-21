use crate::build::catalog::{
    Component, EntrySpecifier, Selected, catalog, select, unknown_warning,
};
use crate::{
    build::error::BuildError,
    plan::elements::Elements,
    used::{SourceFile, SourceKind, UsedMentions},
};
use sofi_codegen::Html;
use sofi_test_common::fixture;
use sofi_types::{codegen::Loader, element::TagName};
use std::collections::BTreeSet;
use std::path::Path;

fn mentions<'a>(tags: impl Iterator<Item = &'a TagName>) -> UsedMentions {
    let files: Vec<_> =
        tags.map(|tag| SourceFile { kind: SourceKind::Html, text: format!("<{tag}>") }).collect();
    UsedMentions::scan(&files)
}

#[test]
fn persisted_selection_remains_a_tag_then_module_pair() {
    let pair = serde_json::json!(["x-panel", "pkg/panel.js"]);
    let selected: Selected = serde_json::from_value(pair.clone()).unwrap();
    assert_eq!(selected.module(), "pkg/panel.js");
    assert_eq!(serde_json::to_value(selected).unwrap(), pair);
}

#[rstest::rstest]
#[case::scripts(Loader::ImportMap, None, ["panel.js", "icon.js"])]
#[case::prebundled(Loader::Bundle, Some("kit"), ["kit", "kit"])]
fn generated_names_select_the_same_modules_after_renaming(
    #[case] loader: Loader,
    #[case] bundle: Option<&str>,
    #[case] expected: [&str; 2],
) {
    // Both tags normalize to XCardPanel, but only the second builder loses its prefix.
    let generated = Elements::<Html>::from_manifest_json(
        r#"{"modules":[
            {"path":"other.js","declarations":[
                {"name":"Other","customElement":true,"tagName":"x_card-panel"}]},
            {"path":"panel.js","declarations":[
                {"name":"Panel","customElement":true,"tagName":"x-card-panel","dependencies":["x-icon"]}]},
            {"path":"icon.js","declarations":[
                {"name":"Icon","customElement":true,"tagName":"x-icon"}]}
        ]}"#,
    )
    .except(["x-icon".parse().unwrap()])
    .strip_prefix("x-")
    .rename(["x-*=ui-*".parse().unwrap()])
    .loader(loader)
    .bundle_source(
        #[cfg(feature = "maud")]
        None,
    )
    .unwrap();
    let (rows, _) = catalog(generated, bundle);
    let selection = |text: &str| {
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: text.to_owned() }]);
        select(&rows, &mentions)
    };
    let selected = selection("CardPanel::new()");
    let [panel, icon] = expected;
    assert_eq!(
        selected.iter().map(|row| (row.tag.as_str(), row.module())).collect::<BTreeSet<_>>(),
        BTreeSet::from([("ui-card-panel", panel), ("ui-icon", icon)])
    );
    assert_eq!(selection("Tag::XCardPanel2"), selected);
    assert_eq!(selection(r#""x-card-panel""#), selected);
    assert_eq!(selection(r#""ui-card-panel""#), selected);
    assert_eq!(selection("Tag::XIcon"), BTreeSet::new());
}

fn cyclic_catalog(chain: &[TagName], extra: &TagName) -> Vec<Component> {
    chain
        .iter()
        .zip(chain.iter().cycle().skip(1).map(Some))
        .chain([(extra, None)])
        .map(|(tag, dep)| Component {
            tag: tag.clone(),
            original: tag.clone(),
            builder: Some(format!("Builder{tag}")),
            variant: String::new(),
            module: EntrySpecifier(format!("pkg/{tag}.js")),
            dependencies: dep.into_iter().cloned().collect(),
        })
        .collect()
}

#[test]
fn expanding_mentions_preserves_selection_and_dependency_closure() {
    // Chains of varying depth ending in a cycle, plus an independent component.
    for depth in 1..8 {
        let chain =
            (0..depth).map(|i| format!("x-{i}").parse::<TagName>().unwrap()).collect::<Vec<_>>();
        let extra: TagName = "x-extra".parse().unwrap();
        let rows = cyclic_catalog(&chain, &extra);
        let selected = select(&rows, &mentions(chain.iter().take(1)));
        assert_eq!(
            selected.iter().map(|s| &s.tag).collect::<BTreeSet<_>>(),
            chain.iter().collect()
        );
        assert_eq!(select(&rows, &mentions(selected.iter().map(|s| &s.tag))), selected);
        let expanded = select(&rows, &mentions(chain.iter().take(1).chain([&extra])));
        assert!(selected.is_subset(&expanded));
        assert!(expanded.iter().any(|s| s.tag == extra));
    }
}

#[test]
fn a_template_typo_is_not_a_bundle_entry() {
    let tag = "ui-input".parse().unwrap();
    let rows = cyclic_catalog(&[], &tag);
    let mentions = UsedMentions::scan(&[SourceFile {
        kind: SourceKind::Rust,
        text: "fn fragment() { ui::html! { ui-inputx {} } }".to_owned(),
    }]);
    assert!(select(&rows, &mentions).is_empty());
    assert!(unknown_warning(&rows, &mentions).unwrap().contains("<ui-inputx>"));
}

#[rstest::rstest]
#[case::unclosed_group("fn view() { SlPanel")]
#[case::unfinished_literal("let tag = \"sl-panel")]
fn incomplete_rust_does_not_prune_components(#[case] source: &str) {
    let tag = "sl-panel".parse().unwrap();
    let rows = cyclic_catalog(&[], &tag);
    let mentions = UsedMentions::scan(&[
        SourceFile { kind: SourceKind::Rust, text: source.to_owned() },
        SourceFile { kind: SourceKind::Html, text: "<sl-other>".to_owned() },
    ]);
    assert!(mentions.tags().contains("sl-other"));
    assert!(select(&rows, &mentions).iter().any(|entry| entry.tag == tag));
}

#[rstest::rstest]
#[case("html", true)]
#[case("maud", cfg!(feature = "maud"))]
#[case("askama", cfg!(feature = "askama"))]
#[case("dioxus", cfg!(feature = "dioxus"))]
#[case("leptos", cfg!(feature = "leptos"))]
fn backend_selection_explains_missing_build_features(#[case] name: &str, #[case] enabled: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = root.join("out");
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
    let config = format!(
        "[build]\nbackend='html'\n[dependencies]\n'@acme/kit'={{path={kit:?}, backend='{name}'}}\n"
    );
    fixture::write(root.join("sofi.toml"), config).unwrap();
    let sync = || crate::build::sync_used_bundle_to_out_dir(root, &out, None);
    if enabled {
        drop(sync().unwrap());
        syn::parse_file(&fixture::read_text(out.join("ui.rs")).unwrap()).unwrap();
    } else {
        // Backend validation must precede even a read of the previous fingerprint.
        fixture::create_dir(out.join("sofi-fingerprint.txt")).unwrap();
        let error = sync().unwrap_err();
        assert!(matches!(error, BuildError::InvalidInput(_)), "{error}");
        assert_eq!(
            error.to_string(),
            format!(
                "backend '{name}' requires the '{name}' Cargo feature; enable it on sofi in [build-dependencies]"
            )
        );
        fixture::write(
            root.join("sofi.toml"),
            format!("[build]\nbackend='{name}'\n[dependencies]\n"),
        )
        .unwrap();
        assert_eq!(sync().unwrap_err().to_string(), error.to_string());
    }
}
