//! The leptos backend: checked-in files are current. `just check-leptos`
//! compiles them against `leptos`.
#![expect(clippy::disallowed_methods, reason = "the test sets up files on disk")]

mod common;

use rstest::rstest;
use sofi_core::{Backend, Diagnostic, backend::Unsupported};
use sofi_leptos::{Elements, Leptos, Plan};

/// Fixture name, checked-in backend file.
#[rstest]
#[case::details("details", include_str!("generated/details.rs"))]
#[case::button("button", include_str!("generated/button.rs"))]
#[case::shoelace("shoelace-2.20.1", include_str!("generated/shoelace.rs"))]
fn checked_in_file_is_current(#[case] name: &str, #[case] checked_in: &str) {
    assert!(
        common::code(&common::core_fixture(name)) == common::from_here(checked_in),
        "stale generated file for {name}"
    );
}

#[rstest]
#[case::details("details")]
#[case::button("button")]
#[case::shoelace("shoelace-2.20.1")]
fn generating_twice_gives_equal_text(#[case] name: &str) {
    let elements = common::core_fixture(name);
    assert!(
        common::code(&elements) == common::code(&elements),
        "nondeterministic: {name}"
    );
}

#[test]
fn checked_in_renamed_file_is_current() {
    let elements = common::core_fixture("button").rename("sl-*", "acme-*");
    assert!(
        common::code(&elements)
            == common::from_here(include_str!("generated/button_acme.rs")),
        "stale generated file: button_acme.rs"
    );
}

/// Fixture name (in `tests/fixtures`), checked-in backend file.
#[rstest]
#[case::clash("clash", include_str!("generated/clash.rs"))]
#[case::raw("raw", include_str!("generated/raw.rs"))]
fn checked_in_own_file_is_current(#[case] name: &str, #[case] checked_in: &str) {
    assert!(code(name) == checked_in, "stale generated file for {name}");
}

/// This crate's fixture `name` (without `.json`).
fn fixture(name: &str) -> Elements {
    Elements::new(format!("tests/fixtures/{name}.json"))
}

/// The code for this crate's fixture `name`, else the error text.
fn code(name: &str) -> String {
    common::code(&fixture(name))
}

/// The message of an unsupported tag, else why the tag did not parse.
fn unsupported_tag_message() -> Result<String, String> {
    let tag = "x-0b2".parse().map_err(|error| format!("{error:?}"))?;
    Ok(Diagnostic::Unsupported {
        backend: <Leptos as Backend>::NAME,
        tag,
        what: Unsupported::Tag,
    }
    .to_string())
}

#[test]
fn names_itself_leptos() {
    assert_eq!(<Leptos as Backend>::NAME, "leptos");
    assert_eq!(
        unsupported_tag_message(),
        Ok("<x-0b2> is not a valid Leptos tag, no component markup".to_owned())
    );
}

#[test]
fn placeholder_text_in_a_description_is_an_error_not_a_miscompile() {
    assert_eq!(
        code("placeholder-in-doc"),
        "a doc, a string or a body contains the markup placeholder \
             __sofi_body_XA_view"
            .to_owned()
    );
}

/// The `pub mod components { .. }` block of `text`, up to its closing brace.
fn components(text: &str) -> Option<&str> {
    let (_, from) = text.split_once("pub mod components {")?;
    let (inside, _) = from.split_once("\n}\n")?;
    Some(inside)
}

/// The `components` of the one-file module and of the modules layout
/// `mod.rs` of shoelace, else why not.
fn one_file_and_modules_components() -> Result<(Option<String>, Option<String>), String>
{
    let manifest = format!(
        "{}/../sofi-core/tests/fixtures/shoelace-2.20.1.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let root = std::env::temp_dir().join(format!("sofi-leptos-{}", std::process::id()));
    let one = Elements::new(&manifest)
        .generate()
        .map_err(|errors| errors.to_string())?
        .to_string();
    let effects = Plan::modules("elements", Elements::new(&manifest))
        .check(&root)
        .map_err(|errors| errors.to_string())?;
    let new = effects
        .iter()
        .filter_map(|effect| serde_json::to_value(effect).ok())
        .find(|effect| {
            effect.pointer("/kind").and_then(serde_json::Value::as_str) == Some("write")
                && effect
                    .pointer("/path")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|path| path.ends_with("elements/mod.rs"))
        })
        .and_then(|effect| {
            effect
                .pointer("/new")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .ok_or_else(|| "no write of elements/mod.rs".to_owned())?;
    Ok((
        components(&one).map(str::to_owned),
        components(&new).map(str::to_owned),
    ))
}

/// Both layouts have the components of the checked-in `shoelace_split`, with
/// their `view!` bodies on many lines.
#[test]
fn modules_layout_keeps_formatted_view_bodies() {
    let checked_in =
        components(include_str!("generated/shoelace_split/mod.rs")).map(str::to_owned);
    assert!(checked_in.is_some());
    assert_eq!(
        one_file_and_modules_components(),
        Ok((checked_in.clone(), checked_in))
    );
}

#[test]
fn renaming_an_unemitted_dependency_is_a_warning_not_an_error() {
    let elements = fixture("dependent").only(["x-a"]).rename("x-b", "b");
    let unused = elements
        .generate()
        .map(|generated| {
            generated
                .diagnostics
                .iter()
                .filter(|diagnostic| {
                    matches!(diagnostic, Diagnostic::UnusedRename { .. })
                })
                .count()
        })
        .map_err(|error| error.to_string());
    assert_eq!(unused, Ok(1));
}

#[test]
fn reports_skipped_names_and_invalid_tags() {
    let messages = fixture("bad-names")
        .generate()
        .map(|generated| {
            generated
                .diagnostics
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .map_err(|errors| errors.to_string());
    assert_eq!(
        messages,
        Ok(vec![
            "<x-a> \"foo.bar\" is not a leptos markup name, no prop".to_owned(),
            "<x-0b2> is not a valid Leptos tag, no component markup".to_owned(),
        ])
    );
}

#[test]
fn tags_that_splice_code_are_invalid_and_get_no_component() {
    let generated = fixture("injected-tag")
        .generate()
        .map_err(|errors| errors.to_string());
    let invalid = |tag: &str| Diagnostic::InvalidTag {
        tag: tag.to_owned(),
        module: "x.js".to_owned(),
    };
    assert_eq!(
        generated
            .as_ref()
            .map(|generated| generated.diagnostics.clone()),
        Ok(vec![
            invalid("x-{include_str!(\"/etc/passwd\")}"),
            invalid("x-a!env!(\"home\")"),
        ])
    );
    let code = generated.map(|generated| generated.to_string());
    assert!(
        code.as_ref()
            .is_ok_and(|code| !code.contains("include_str") && !code.contains("env!")),
        "{code:?}"
    );
}

#[test]
fn element_structs_have_no_setters() {
    let button = include_str!("generated/button.rs");
    let public_fns = button
        .lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with("pub fn "))
        .collect::<Vec<_>>();
    assert_eq!(
        public_fns,
        [
            "pub fn as_str(&self) -> &str {",
            "pub fn as_str(&self) -> &str {",
            "pub fn as_str(&self) -> &str {",
            "pub fn SlButton(",
        ]
    );
    assert_eq!(button.matches("__sofi_").count(), 0);
}
