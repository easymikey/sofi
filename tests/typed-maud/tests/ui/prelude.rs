mod ui {
    kitgen::bind_maud!(sofi_typed_maud_tests::ui);
}
use ui::*;

fn main() {
    let _ = html! { ui-button varaint="danger"; };
}
