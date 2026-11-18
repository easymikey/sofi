#[cfg(test)]
mod tests {
    use sofi_compile_tests::for_html::bare;

    #[test]
    fn generated_code_snapshot() {
        let fresh = crate::support::fixture_code::<sofi::Html>("bare");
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
