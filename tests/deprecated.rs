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

    #[test]
    fn a_deprecation_note_is_one_inert_line() {
        let code = crate::support::fixture_code::<sofi::Html>("hostile-deprecated");
        let flat: String = code.lines().map(str::trim).collect();
        let notes: Vec<&str> = flat
            .split("#[deprecated(")
            .skip(1)
            .filter_map(|rest| rest.split_once(")]").map(|(note, _)| note))
            .collect();
        assert_eq!(
            notes,
            [
                r#"note = "Use &lt;b>x&lt;/b>. ```rust run(); ``` \\[x](javascript:alert(1)) and `<i>`""#,
                r#"note = "\\~~~rust run(); ~~~""#,
            ]
        );
    }
}
