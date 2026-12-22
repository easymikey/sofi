use sofi_typed_maud_tests::library;

fn main() {
    let _ = kitgen::maud_html!(library;
        sl-input {
            span slot="prefx" { "@" }
        }
    );
}
