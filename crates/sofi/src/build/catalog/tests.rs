use std::{collections::BTreeSet, path::Path};

use sofi_codegen::MaudVersion;
use sofi_test_common::fixture;
use sofi_types::element::TagName;

use crate::{
    build::catalog::{Component, EntrySpecifier, Selected, catalog, select, unknown_warning},
    plan::elements::Elements,
    used::{SourceFile, SourceKind, UsedMentions},
};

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
#[case::scripts(None, ["panel.js", "icon.js"])]
#[case::prebundled(Some("kit"), ["kit", "kit"])]
fn generated_names_select_the_same_modules_after_prefix_stripping(
    #[case] bundle: Option<&str>,
    #[case] expected: [&str; 2],
) {
    // Both tags normalize to XCardPanel, but only the second builder loses its prefix.
    let generated = Elements::from_manifest_json(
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
    .bundle_source(None, crate::plan::elements::BindingPolicy::Required, crate::plan::elements::Target {
        version: MaudVersion::compiled(),
        scope: "kit",
    })
    .unwrap().unwrap();
    let (rows, _) = catalog(generated, bundle);
    let selection = |text: &str| {
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: text.to_owned() }]);
        select(&rows, &mentions)
    };
    let selected = selection("CardPanel::new()");
    let [panel, icon] = expected;
    assert_eq!(
        selected.iter().map(|row| (row.tag().as_str(), row.module())).collect::<BTreeSet<_>>(),
        BTreeSet::from([("x-card-panel", panel), ("x-icon", icon)])
    );
    assert_eq!(selection("XCardPanel2"), selected);
    assert_eq!(selection(r#""x-card-panel""#), selected);
    assert!(selection(r#""ui-card-panel""#).is_empty());
    assert_eq!(selection("XIcon"), BTreeSet::new());
}

fn cyclic_catalog(chain: &[TagName], extra: &TagName) -> Vec<Component> {
    chain
        .iter()
        .zip(chain.iter().cycle().skip(1).map(Some))
        .chain([(extra, None)])
        .map(|(tag, dep)| Component {
            tag: tag.clone(),
            builder: Some(format!("Builder{tag}")),
            variant: String::new(),
            module: EntrySpecifier(format!("pkg/{tag}.js")),
            dependencies: dep.into_iter().cloned().collect(),
        })
        .collect()
}

#[rstest::rstest]
fn expanding_mentions_preserves_selection_and_dependency_closure(
    #[values(1, 2, 3, 4, 5, 6, 7)] depth: usize,
) {
    let chain =
        (0..depth).map(|i| format!("x-{i}").parse::<TagName>().unwrap()).collect::<Vec<_>>();
    let extra: TagName = "x-extra".parse().unwrap();
    let rows = cyclic_catalog(&chain, &extra);
    let selected = select(&rows, &mentions(chain.iter().take(1)));
    assert_eq!(selected.iter().map(Selected::tag).collect::<BTreeSet<_>>(), chain.iter().collect());
    assert_eq!(select(&rows, &mentions(selected.iter().map(Selected::tag))), selected);
    let expanded = select(&rows, &mentions(chain.iter().take(1).chain([&extra])));
    assert!(selected.is_subset(&expanded));
    assert!(expanded.iter().any(|s| s.tag() == &extra));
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
#[case::local_kit("kit-card", false)]
#[case::local_acme_kit("acme-kit-document-table", false)]
#[case::local_acme_ui("acme-ui-danger-button", false)]
#[case::unknown_cem_prefix("ui-unknown", true)]
fn unknown_warning_ignores_local_component_prefixes(
    #[case] tag: &str,
    #[case] expect_warning: bool,
) {
    let known = "ui-input".parse().unwrap();
    let rows = cyclic_catalog(&[], &known);
    let mentions = UsedMentions::scan(&[SourceFile {
        kind: SourceKind::Rust,
        text: format!("fn fragment() {{ ui::html! {{ {tag} {{}} }} }}"),
    }]);
    assert!(mentions.tags().contains(tag));
    assert!(select(&rows, &mentions).is_empty());
    assert_eq!(unknown_warning(&rows, &mentions).is_some(), expect_warning);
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
    assert!(select(&rows, &mentions).iter().any(|entry| entry.tag() == &tag));
}

#[test]
fn component_library_generates_a_typed_maud_module() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let out = root.join("out");
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sync-kit");
    let config = format!("[dependencies]\n'@acme/kit'={{path={kit:?}}}\n");
    fixture::write(root.join("sofi.toml"), config).unwrap();
    crate::build::sync_project(root, &out, None, crate::build::OutputMode::Plain).unwrap();
    let code = fixture::read_text(out.join("ui.rs")).unwrap();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("__sofi_schema"));
}
