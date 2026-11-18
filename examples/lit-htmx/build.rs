fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("../lit/ui/custom-elements.json")
}
