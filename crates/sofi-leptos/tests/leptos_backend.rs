//! The leptos backend: checked-in files are current. `just check-leptos`
//! compiles them against `leptos`.

mod common;

use sofi_core::{Backend, Diagnostic, Effect, port::Unsupported};
use sofi_leptos::{Elements, Leptos, Plan};

/// Fixture name, checked-in leptos-backend file.
const FIXTURES: [(&str, &str); 3] = [
    ("details", include_str!("generated/details.rs")),
    ("button", include_str!("generated/button.rs")),
    ("shoelace-2.20.1", include_str!("generated/shoelace.rs")),
];

#[test]
fn checked_in_files_are_current() {
    let stale: Vec<&str> = FIXTURES
        .into_iter()
        .filter(|(name, checked_in)| {
            common::code(&common::core_fixture(name)) != common::from_here(checked_in)
        })
        .map(|(name, _)| name)
        .collect();
    assert!(stale.is_empty(), "stale generated files: {stale:?}");
}

#[test]
fn generating_twice_gives_equal_text() {
    let unequal: Vec<&str> = FIXTURES
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| {
            let elements = common::core_fixture(name);
            common::code(&elements) != common::code(&elements)
        })
        .collect();
    assert!(unequal.is_empty(), "nondeterministic: {unequal:?}");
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

/// This crate's fixture `name` (without `.json`).
fn fixture(name: &str) -> Elements {
    Elements::new(format!("tests/fixtures/{name}.json"))
}

/// The code for this crate's fixture `name`, else the error text.
fn code(name: &str) -> String {
    common::code(&fixture(name))
}

#[test]
fn names_itself_leptos() {
    assert_eq!(<Leptos as Backend>::NAME, "leptos");
    let diagnostic = Diagnostic::Unsupported {
        backend: <Leptos as Backend>::NAME,
        tag: "x-\"c".to_owned(),
        what: Unsupported::Tag,
    };
    assert!(diagnostic.to_string().contains("Leptos"), "{diagnostic}");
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

/// Whether the `components` of the shoelace modules layout are the ones of the
/// one-file module, with their `view!` bodies on many lines, else why not.
fn modules_keep_bodies() -> Result<(), String> {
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
    let mod_rs = effects
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Write { path, new, .. } if path.ends_with("elements/mod.rs") => {
                Some(new)
            }
            Effect::Write { .. }
            | Effect::Remove { .. }
            | Effect::Keep { .. }
            | Effect::Warn { .. }
            | Effect::Features { .. } => None,
        })
        .ok_or("no mod.rs")?;
    let block = components(&mod_rs).ok_or("no components in mod.rs")?;
    if !one.contains(block) {
        return Err("the components of mod.rs differ from the one-file ones".to_owned());
    }
    block
        .contains("view! {\n            <sl-button\n")
        .then_some(())
        .ok_or_else(|| "the view! bodies are not formatted".to_owned())
}

#[test]
fn modules_layout_keeps_formatted_view_bodies() {
    assert_eq!(modules_keep_bodies(), Ok(()));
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
            "<x-a> foo.bar is not a leptos markup name, no prop".to_owned(),
            "<x-\"c> is not a valid Leptos tag, no component markup".to_owned(),
        ])
    );
}

#[test]
fn reserved_names_do_not_clash() {
    let code = code("clash");
    assert!(!code.contains("pub struct XAProps {"), "{code}");
}

#[test]
fn passes_raw_values() {
    let code = code("raw");
    assert!(!code.contains("a&amp;"), "{code}");
}

#[test]
fn element_structs_have_no_setters() {
    let button = include_str!("generated/button.rs");
    assert!(!button.contains("pub fn new"), "{button}");
    assert!(!button.contains("__sofi_globals"), "{button}");
}
