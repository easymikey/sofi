fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("ui/custom-elements.json")
}
