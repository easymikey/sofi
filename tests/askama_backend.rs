#[cfg(test)]
mod tests {
    use askama::Template;
    use sofi_compile_tests::for_askama::button::{
        Html, SlButton, SlButtonVariant, Tag, import_map_markup, script_tags_markup,
    };

    #[derive(Template)]
    #[template(
        source = "<!doctype html><html><head>{{ scripts }}</head><body>{{ button }}|{{ extra }}</body></html>",
        ext = "html"
    )]
    struct Page<'a> {
        scripts: &'a str,
        button: SlButton,
        extra: Html,
    }

    #[derive(Template)]
    #[template(
        source = "<head>{{ import_map }}{{ scripts }}</head><main>{{ button }}</main>",
        ext = "html"
    )]
    struct HeadPage {
        import_map: sofi_compile_tests::for_askama::button::SafeHtml,
        scripts: sofi_compile_tests::for_askama::button::SafeHtml,
        button: SlButton,
    }

    #[test]
    fn askama_renders_elements_and_safe_html_without_double_escaping() {
        let button = SlButton::new()
            .variant(SlButtonVariant::Danger)
            .disabled(true)
            .children("Delete <unsafe>");
        let extra = Html::from("<b>ok</b>");
        let page = Page { scripts: "<ignored>", button, extra };
        let rendered = page.render().unwrap();
        assert!(rendered.contains(
            "<body><sl-button variant=\"danger\" disabled>Delete &lt;unsafe&gt;</sl-button>|&lt;b&gt;ok&lt;/b&gt;</body>"
        ));

        let head_page = HeadPage {
            import_map: import_map_markup(),
            scripts: script_tags_markup(&[Tag::SlButton]),
            button: SlButton::new().variant(SlButtonVariant::Primary).children("Go"),
        };
        let head_rendered = head_page.render().unwrap();
        assert!(head_rendered.contains(r#"<script type="importmap">"#));
        assert!(head_rendered.contains(r#"<script type="module">"#));
        assert!(
            head_rendered.contains(r#"<main><sl-button variant="primary">Go</sl-button></main>"#)
        );
    }

    #[test]
    fn askama_backend_emits_html_safe_and_fast_writable_impls() {
        let code = crate::support::fixture_code::<sofi::askama::Askama>("button");
        assert!(code.contains("impl ::askama::filters::HtmlSafe for SlButton"));
        assert!(code.contains("impl ::askama::FastWritable for SlButton"));
        assert!(code.contains("impl ::askama::filters::HtmlSafe for SafeHtml"));
        assert!(code.contains("pub fn head_markup("));
    }
}
