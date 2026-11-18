#[cfg(test)]
mod tests {

    fn generated() -> String {
        crate::support::fixture_code::<sofi::Html>("deprecated")
    }

    #[test]
    fn generated_code_snapshot() {
        insta::assert_snapshot!("deprecated_code", generated());
    }

    #[test]
    fn deprecated_events_and_slots_are_documented() {
        let code = generated();
        assert!(code.contains("No longer fired."), "{code}");
        assert!(code.contains("Deprecated: No longer fired."), "{code}");
        assert!(code.contains(" Deprecated."), "{code}");
    }
}
