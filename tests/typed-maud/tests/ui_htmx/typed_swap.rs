mod ui {
    kitgen::bind_maud!(sofi_typed_maud_tests::ui, htmx);
}
use ui::prelude::*;

fn main() {
    let _ = html! { ui-button hx-swap="bad"; };
    let _ = HxTriggers(String::new());
}
