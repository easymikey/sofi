//! A manifest without attributes: the generated file still compiles.

#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::bare;

    use sofi::html::Elements;

    #[test]
    fn generated_code_snapshot() {
        let fresh = Elements::new("tests/fixtures/bare.json")
            .generate()
            .map(|generated| generated.to_string())
            .unwrap_or_else(|error| error.to_string());
        insta::assert_snapshot!("bare", fresh);
    }

    #[test]
    fn renders_html() {
        assert_eq!(bare::XDivider::default().to_string(), "<x-divider></x-divider>");
    }

    #[test]
    fn no_declared_slots_take_children() {
        assert_eq!(
            bare::XDivider::new().children("Save").to_string(),
            "<x-divider>Save</x-divider>"
        );
    }
}
