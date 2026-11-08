//! The dioxus backend: checked-in files are current and generation is
//! deterministic. `just check-dioxus` compiles them against `dioxus`.

mod common;

use sofi_core::{Backend, Diagnostic, Effect, port::Unsupported};
use sofi_dioxus::{Dioxus, Elements, Plan};

/// Fixture name, checked-in dioxus-backend file.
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

/// The code for this crate's fixture `name`, else the error text.
fn code(name: &str) -> String {
    common::code(&Elements::new(format!("tests/fixtures/{name}.json")))
}

#[test]
fn names_itself_dioxus() {
    assert_eq!(<Dioxus as Backend>::NAME, "dioxus");
    let diagnostic = Diagnostic::Unsupported {
        backend: <Dioxus as Backend>::NAME,
        tag: "x-\"c".to_owned(),
        what: Unsupported::Tag,
    };
    assert_eq!(
        diagnostic.to_string(),
        "<x-\"c> is not a valid Dioxus tag, no component markup"
    );
}

/// The `pub mod components { .. }` block of `text`, up to its closing brace.
fn components(text: &str) -> Option<&str> {
    let (_, from) = text.split_once("pub mod components {")?;
    let (inside, _) = from.split_once("\n}\n")?;
    Some(inside)
}

/// Whether the `components` of the shoelace modules layout are the ones of the
/// one-file module, with their `rsx!` bodies on many lines, else why not.
fn modules_keep_bodies() -> Result<(), String> {
    let manifest = format!(
        "{}/../sofi-core/tests/fixtures/shoelace-2.20.1.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let root = std::env::temp_dir().join(format!("sofi-dioxus-{}", std::process::id()));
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
        .contains("rsx! {\n            sl-button {\n")
        .then_some(())
        .ok_or_else(|| "the rsx! bodies are not formatted".to_owned())
}

#[test]
fn modules_layout_keeps_formatted_rsx_bodies() {
    assert_eq!(modules_keep_bodies(), Ok(()));
}

/// `x-a` with an attribute that is no markup name, and an invalid tag.
#[test]
fn reports_invalid_tags_only() {
    let messages = Elements::new("tests/fixtures/bad-names.json")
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
            "<x-\"c> is not a valid Dioxus tag, no component markup".to_owned()
        ])
    );
}

/// `x-a` with a `key` attribute and `x-a-props`: the component `XA` makes
/// `XAProps`.
#[test]
fn reserved_names_do_not_clash() {
    let code = code("clash");
    assert!(!code.contains("pub struct XAProps {"), "{code}");
    assert!(code.contains("key_2: Option<String>"), "{code}");
    assert!(!code.contains("key: Option"), "{code}");
}

/// A literal union with characters HTML would escape.
#[test]
fn passes_raw_values() {
    let code = code("raw");
    assert!(code.contains("a&<>"), "{code}");
    assert!(!code.contains("a&amp;"), "{code}");
}

/// `x-p` with a read-write property: renders set it only when it changed.
#[test]
fn properties_are_set_only_when_changed() {
    let code = code("property");
    assert!(code.contains("js_sys::Object::is(value, last)"), "{code}");
    assert!(!code.contains("use_signal"), "{code}");
}

/// `x-s` with a slot and a read-write property both named `trigger`.
#[test]
fn a_property_named_like_a_slot_does_not_rename_the_slot_field() {
    let code = code("slot-and-property");
    assert!(code.contains("pub trigger: Option<Html>"), "{code}");
    assert!(code.contains("trigger: Option<String>,"), "{code}");
    assert!(!code.contains("trigger_slot"), "{code}");
    assert!(!code.contains("trigger_2"), "{code}");
}

#[test]
fn element_structs_have_no_setters() {
    let button = include_str!("generated/button.rs");
    assert!(!button.contains("pub fn new"), "{button}");
    assert!(!button.contains("__sofi_globals"), "{button}");
}
