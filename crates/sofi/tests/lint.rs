//! `Linter` on fixtures with each finding kind.

use sofi::{Finding, Linter, Syntax, html::Elements};

const MANIFEST: &str = "tests/fixtures/button.json";

/// Findings in `source` against the button fixture.
#[expect(clippy::expect_used, reason = "a test helper on a known fixture")]
fn findings(source: &str, syntax: Syntax) -> Vec<Finding> {
    let generated = Elements::new(MANIFEST).generate().expect("the button fixture generates");
    Linter::new(&generated).check(source, syntax)
}

/// `line: message` for every finding.
fn lines(source: &str, syntax: Syntax) -> Vec<String> {
    findings(source, syntax).iter().map(|finding| format!("{}: {finding}", finding.line)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_findings() {
        assert_eq!(
            lines(include_str!("fixtures/lint/page.html"), Syntax::Html),
            [
                "9: <sl-button> unknown attribute \"varient\" (did you mean \"variant\"?)",
                "11: <sl-button> variant: value \"huge\" not in \"primary\" | \"danger\" | \"2x\"",
                "12: <sl-button> unknown slot \"footr\"",
                "13: unknown element <sl-buton> (did you mean <sl-button>?)",
            ]
        );
    }

    #[test]
    fn maud_findings() {
        assert_eq!(
            lines(include_str!("fixtures/lint/page.rs"), Syntax::Maud),
            [
                "11: <sl-button> unknown attribute \"varient\" (did you mean \"variant\"?)",
                "14: <sl-button> variant: value \"huge\" not in \"primary\" | \"danger\" | \"2x\"",
                "15: <sl-button> unknown slot \"footr\"",
                "16: unknown element <sl-buton> (did you mean <sl-button>?)",
            ]
        );
    }

    #[test]
    fn html_check_is_empty_for_good_markup() {
        assert_eq!(
            findings(r#"<sl-button variant="danger" slot="x"></sl-button>"#, Syntax::Html),
            []
        );
        assert_eq!(findings("<sl-button sise></sl-button>", Syntax::Html).len(), 1);
    }

    #[test]
    fn renamed_tags_are_checked_under_the_new_name() {
        let generated = Elements::new(MANIFEST).rename("sl-*", "x-*").generate().unwrap();
        let findings = Linter::new(&generated)
            .check("<x-button varient></x-button><sl-button></sl-button>", Syntax::Html);
        assert_eq!(findings.len(), 1);
    }
}
