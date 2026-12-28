//! Generate typed Maud bindings for the local element.
fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("ui/custom-elements.json")
}
