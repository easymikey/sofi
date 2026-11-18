// `--only sl-dialog` pulls in `sl-icon` as a dependency: it gets a `Tag` variant, no struct.
use sofi_compile_tests::for_html::scripts_dialog::SlIcon;

fn main() {
    let _ = SlIcon::new();
}
