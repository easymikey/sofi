fn main() -> Result<(), sofi::Errors> {
    sofi::maud::build("../../fixtures/ui-kit/dist/custom-elements.json")
}
