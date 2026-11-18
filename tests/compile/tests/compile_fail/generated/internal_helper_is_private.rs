// `__sofi_*` helpers cannot be used outside the generated file.
use sofi_compile_tests::for_html::scripts_dialog;

mod user {
    struct Nothing;
    __sofi_globals!(Nothing; text: ; flag: ; pairs: );
}

fn main() {
    let _ = scripts_dialog::SlDialog::new();
}
