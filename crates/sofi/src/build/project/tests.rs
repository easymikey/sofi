use crate::build::project::safe_url;

#[test]
fn embedded_characters_preserve_exactly_the_url_alphabet() {
    for c in (0..=127).map(char::from).chain(['é']) {
        let allowed = c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '@' | '~');
        let path = format!("/@scope/a{c}z/bundle.js");
        assert_eq!(safe_url(&path), allowed, "{path:?}");
    }
}

#[rstest::rstest]
#[case(".")]
#[case("..")]
fn inserting_a_dot_segment_invalidates_a_safe_path(#[case] dot: &str) {
    for path in ["kit", "@scope/ui", "assets//v1.2/kit.js"] {
        assert!(safe_url(path));
        assert!(!safe_url(&format!("{dot}/{path}")));
        assert!(!safe_url(&format!("{path}/{dot}/asset")));
        assert!(!safe_url(&format!("{path}/{dot}")));
    }
}
