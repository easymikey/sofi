fn main() {
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; ui-button hx-swap="innerHtml";);
}
