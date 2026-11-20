// An element is built through its setters; the fields are private.
use sofi_compile_tests::for_html::button::SlButton;

fn main() {
    let _ = SlButton { disabled: true, ..Default::default() };
}
