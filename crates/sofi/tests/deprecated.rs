//! Deprecated elements, attributes, events, slots and CSS names: the checked-in
//! file is current and documents them. `compile_fail.md` includes the file, so
//! it stays checked in; see `tests/fixtures/README.md` to refresh it.

#[cfg(test)]
mod tests {
    use sofi::html::Elements;

    #[test]
    fn checked_in_file_is_current() {
        let fresh = Elements::new("tests/fixtures/deprecated.json")
            .generate()
            .map(|generated| generated.to_string())
            .unwrap_or_else(|error| error.to_string());
        assert!(
            fresh == include_str!("generated/deprecated.rs"),
            "generated/deprecated.rs is stale"
        );
    }

    #[test]
    fn deprecated_events_and_slots_are_documented() {
        let code = include_str!("generated/deprecated.rs");
        assert!(code.contains("No longer fired."), "{code}");
        assert!(code.contains("Deprecated: No longer fired."), "{code}");
        assert!(code.contains(" Deprecated."), "{code}");
    }
}
