// An attribute enum has no default: the manifest's default is the element's, not the enum's.
use sofi_compile_tests::for_html::button::SlButtonVariant;

fn main() {
    let _ = SlButtonVariant::default();
}
