use sofi_compile_tests::for_html::shoelace;

use shoelace::{SlButton, SlButtonVariant, Tag, script_tags};

fn save_button() -> String {
    SlButton::new()
        .variant(SlButtonVariant::Primary)
        .disabled(true)
        .children("Save")
        .to_string()
    // <sl-button variant="primary" disabled>Save</sl-button>
}

fn page_scripts() -> String {
    script_tags(&[Tag::SlDialog])
    // a script per module: dialog, icon-button, icon
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_button() {
        let html = save_button();
        assert_eq!(
            html,
            r#"<sl-button variant="primary" disabled>Save</sl-button>"#
        );
    }

    #[test]
    fn loads_the_dialog_and_its_dependencies() {
        assert_eq!(
            page_scripts(),
            concat!(
                r#"<script type="module">import "components/dialog/dialog.js";</script>"#,
                r#"<script type="module">import "components/icon-button/icon-button.js";</script>"#,
                r#"<script type="module">import "components/icon/icon.js";</script>"#,
            )
        );
        assert_eq!(Tag::SlDialog.name(), "sl-dialog");
    }
}
