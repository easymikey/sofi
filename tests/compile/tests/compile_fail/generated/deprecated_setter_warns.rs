// The setter of a deprecated attribute is the use that warns.
#![deny(deprecated)]
use sofi_compile_tests::for_maud::deprecated::{XNew, XNewTone};

fn main() {
    let _ = XNew::new().tone(XNewTone::A);
}
