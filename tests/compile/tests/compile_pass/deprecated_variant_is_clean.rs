// The control of `deprecated_setter_warns`: a field that is not deprecated is clean.
#![deny(deprecated)]
use sofi_compile_tests::for_html::deprecated::{XNew, XNewVariant};

fn main() {
    let _ = XNew::new().variant(XNewVariant::A);
}
