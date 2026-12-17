//! Verifies that `bind_maud!` and `maud_html!` work across crate boundaries
//! when the generated kit module lives in another crate.

mod ui_wrapper {
    kitgen::bind_maud!(sofi_typed_maud_tests::ui);
}

#[test]
fn bind_maud_works_across_crates() {
    let flag = true;
    let opt = Some("yes");
    let rendered = ui_wrapper::html! {
        ui-button disabled data-flag[flag] data-opt=[opt] { "Cross-crate" }
    };
    assert_eq!(
        rendered.into_string(),
        r#"<ui-button disabled data-flag data-opt="yes">Cross-crate</ui-button>"#
    );
}

#[test]
fn maud_html_works_across_crates() {
    let rendered = kitgen::maud_html!(sofi_typed_maud_tests::ui;
        ui-button { "Direct" }
    );
    assert_eq!(rendered.into_string(), "<ui-button>Direct</ui-button>");
}

// A consumer can also put the generated kit directly at its crate root.
use sofi_typed_maud_tests::ui::*;
kitgen::bind_maud!(crate);

mod nested {
    #[test]
    fn root_kit_is_visible_from_a_child_module() {
        let _: maud::Markup = crate::html! { ui-button {} };
    }
}
