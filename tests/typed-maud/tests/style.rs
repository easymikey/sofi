//! Exercises inline style expressions through a renamed Sofi dependency.
#[cfg(test)]
mod tests {
    mod ui {
        kitgen::bind_maud!(sofi_typed_maud_tests::ui);
    }

    mod tokens {
        pub const NOTICE_COLOR: &str = "var(--notice-color)";
    }

    mod kit {
        #[kitgen::component]
        pub fn notice(attrs: kitgen::components::Attrs) -> maud::Markup {
            kitgen::html! { aside.base style="display:block" attrs=(attrs) {} }
        }
    }

    use kit::notice as kit_notice;

    fn style_value(markup: &maud::Markup) -> &str {
        let (_, value) = markup.0.split_once(r#" style=""#).expect("missing style attribute");
        value.split_once('"').expect("unterminated style attribute").0
    }

    #[test]
    fn native_style_accepts_maud_markup() {
        let color = "red";
        let markup = ui::html! { div style={ "color:" (color) } {} };
        assert_eq!(style_value(&markup), "color:red");
        let property = "color";
        let splice = kitgen::html! { div style={ (property) ":blue" } {} };
        assert_eq!(style_value(&splice), "color:blue");
        let conditional = ui::html! { div style={ @if !color.is_empty() { "color:" (color) } } {} };
        assert_eq!(style_value(&conditional), "color:red");
    }

    #[test]
    fn renders_style_declarations_and_escapes_values_once() {
        let content = "\"<&";
        let button = ui::html! {
            ui-button style={ color: tokens::NOTICE_COLOR; padding: "8px"; opacity: 0.8; content: content; };
        };
        assert_eq!(
            style_value(&button),
            "color:var(--notice-color);padding:8px;opacity:0.8;content:&quot;&lt;&amp;;"
        );
        let native = ui::html! { div style={ line-height: 1 + 1; content: content; } {} };
        assert_eq!(style_value(&native), "line-height:2;content:&quot;&lt;&amp;;");
    }

    #[test]
    fn merges_forwarded_style_with_existing_declarations() {
        let notice = kitgen::html! {
            kit-notice style={ --level: 2; content: "\"<&"; };
        };
        assert_eq!(style_value(&notice), "display:block; --level:2;content:&quot;&lt;&amp;;");
    }

    #[test]
    fn evaluates_style_values_once_in_source_order() {
        let mut calls = String::new();
        let mut record = |name| {
            calls.push(name);
            calls.len()
        };
        let _: maud::Markup = ui::html! {
            ui-button.primary style={
                color: tokens::NOTICE_COLOR; padding: "8px"; opacity: 0.8;
                --first: record('a'); --second: record('b'); content: "\"<&";
            } { "Внимание" }
            ui-button style=(String::from("color:red"));
            div style="margin:0" {}
            div style={ line-height: record('c') + 1; content: "\"<&"; } {}
        };
        let _: maud::Markup = kitgen::html! {
            section style={ z-index: record('d'); } {
                kit-notice style={ --level: record('e'); content: "\"<&"; };
            }
        };
        assert_eq!(calls, "abcde");
    }

    #[cfg(feature = "htmx")]
    #[test]
    fn strict_templates_accept_style_alongside_checked_swaps() {
        mod strict {
            kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx);
        }
        let _: maud::Markup = strict::html! {
            ui-button style={ color: tokens::NOTICE_COLOR; } hx-swap="delete";
        };
        let _: maud::Markup = kitgen::html! { htmx;
            div hx-swap="outerHTML" style={ opacity: 1; } {}
        };
    }
}
