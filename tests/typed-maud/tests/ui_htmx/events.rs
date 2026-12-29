fn main() {
    let _ = kitgen::html! { htmx; a hx-target="##out" {} };
    let _ = kitgen::html! { htmx; span hx-indicator="." {} };
    let _ = kitgen::html! { htmx; input hx-include="find #"; };
    let _ = kitgen::html! { htmx; div sse-connect="" {} };
    let _ = kitgen::html! { htmx; div sse-swap="new,,done" {} };
    let _ = kitgen::lower_maud! {
        sofi_typed_maud_tests::ui; kitgen;
        [{}; "ui-button" UiButton true [] [] ["item-added"] {}]
        @__sofi_htmx ui-button hx-trigger="click, item-addde delay:1s";
    };
}
