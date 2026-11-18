// A boolean attribute states its value: its setter takes the `bool`.
use sofi_compile_tests::for_maud::button::SlButton;

fn main() {
    let _: fn(SlButton) -> SlButton = SlButton::disabled;
}
