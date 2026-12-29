#[cfg(test)]
mod tests {

    #[test]
    fn deprecated_events_and_slots_are_documented() {
        let code = crate::support::fixture_code("deprecated");
        assert!(code.contains("No longer fired."), "{code}");
        assert!(code.contains("Deprecated: No longer fired."), "{code}");
        assert!(code.contains(" Deprecated."), "{code}");
    }

    #[test]
    fn a_deprecation_note_is_one_inert_line() {
        let code = crate::support::fixture_code("hostile-deprecated");
        let notes = [
            r"Use &lt;b>x&lt;/b>. ```rust run(); ``` \[x](javascript:alert(1)) and `<i>`",
            r"\~~~rust run(); ~~~",
        ];
        let expected = notes.map(|note| quote::quote!(#[deprecated(note = #note)]).to_string());
        assert_eq!(code.matches("deprecated (note").count(), expected.len());
        assert!(expected.iter().all(|note| code.contains(note)));
    }
}
