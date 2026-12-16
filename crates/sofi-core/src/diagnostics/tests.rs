use super::{entries, lookup};

// Keep every allocation forever. On retirement replace only the title with None.
const ALLOCATIONS: &[(&str, Option<&str>)] = &[
    ("SOFI0001", Some("Invalid command arguments")),
    ("SOFI0002", Some("Unknown diagnostic code")),
    ("SOFI0003", Some("Command execution failed")),
];

#[test]
fn allocations_are_unique_sorted_and_never_reused() {
    assert!(ALLOCATIONS.iter().is_sorted_by(|a, b| a.0 < b.0));
    for &(code, title) in ALLOCATIONS {
        let digits = code.strip_prefix("SOFI").unwrap();
        assert_eq!(digits.len(), 4, "{code}");
        assert!(digits.bytes().all(|byte| byte.is_ascii_digit()), "{code}");
        assert_eq!(lookup(code).map(|entry| entry.title), title, "{code}");
    }
    let active = ALLOCATIONS.iter().filter_map(|&(code, title)| title.map(|_| code));
    assert_eq!(entries().map(|entry| entry.code).collect::<Vec<_>>(), active.collect::<Vec<_>>());
}

#[test]
fn lookup_does_not_normalize_input() {
    for code in ["sofi0001", "SOFI1", "SOFI0001 ", "SOFI00010", ""] {
        assert!(lookup(code).is_none(), "{code}");
    }
}

#[test]
fn explanations_show_a_concrete_change_in_plain_text() {
    for entry in entries() {
        let fields = [entry.title, entry.help, entry.explanation, entry.incorrect, entry.correct];
        assert!(
            fields.iter().all(|text| !text.trim().is_empty()),
            "{} has an empty field",
            entry.code
        );
        assert!(
            fields.iter().all(|text| !text.contains("```")),
            "{} contains a Markdown fence",
            entry.code
        );
        assert_ne!(entry.incorrect.trim(), entry.correct.trim(), "{}", entry.code);
    }
}

#[test]
fn related_codes_link_to_distinct_other_entries() {
    for entry in entries() {
        let links = entry.related;
        assert!(!links.contains(&entry.code), "{} links to itself", entry.code);
        assert!(
            links.iter().all(|code| lookup(code).is_some()),
            "{} has a broken link",
            entry.code
        );
        assert!(
            links.iter().enumerate().all(|(i, code)| !links[..i].contains(code)),
            "{} repeats a link",
            entry.code
        );
    }
}
