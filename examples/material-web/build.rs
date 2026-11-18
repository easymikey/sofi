// the manifest is the one in the package copied to `static/vendor`
fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("static/vendor/@material/web@2.5.0/custom-elements.json")
}
