fn main() {
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; form hx-swap="outerHtml" {});
    let _ = kitgen::maud_html!(htmx; sofi_typed_maud_tests::ui; a hx-targt="#list" {});
}
