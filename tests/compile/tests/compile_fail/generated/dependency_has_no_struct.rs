// A transitive JavaScript dependency does not generate a Rust binding.
use sofi_compile_tests::for_maud::scripts_dialog::SlIcon;

fn main() {
    let _ = SlIcon::new();
}
