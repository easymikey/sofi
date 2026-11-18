// the manifest is the one `sofi vendor` copied next to the library's modules
fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("static/vendor/@lion/ui@0.26.0/custom-elements.json")
}
