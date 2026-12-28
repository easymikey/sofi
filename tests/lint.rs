use sofi::{
    html::Elements,
    lint::{Linter, MarkupFinding, Syntax},
};

const MANIFEST: &str = "fixtures/button.json";

/// Findings in `source` against the button fixture.
fn findings(source: &str, syntax: Syntax) -> Vec<MarkupFinding> {
    let generated = Elements::new(MANIFEST).generate().expect("the button fixture generates");
    Linter::new(&generated).check(source, syntax)
}

/// `line: message` for every finding.
fn lines(source: &str, syntax: Syntax) -> Vec<String> {
    findings(source, syntax)
        .iter()
        .map(|finding| format!("{}: {finding}", finding.line()))
        .collect()
}

#[cfg(test)]
mod tests {
    use sofi::{
        html::Elements,
        lint::{Linter, MarkupFinding, Syntax},
    };

    use crate::{
        lint::{MANIFEST, findings, lines},
        support::parsed,
    };

    #[test]
    fn maud_scans_component_props_before_children() {
        use sofi::used::{SourceFile, SourceKind, UsedMentions};

        let text = r#"html! {
            custom-card style={ font-size: "1em"; }
                title={ sl-icon; }
                actions={ kit-row item={ sl-action; }; }
            { sl-body; }
            div title={ sl-ignored; };
        }"#;
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Rust, text: text.to_owned() }]);
        let tags = ["custom-card", "sl-icon", "kit-row", "sl-action", "sl-body"];
        assert_eq!(mentions.tags(), &tags.map(String::from).into_iter().collect());
        let diagnostics = findings(text, Syntax::Maud);
        assert_eq!(diagnostics.iter().map(MarkupFinding::line).collect::<Vec<_>>(), [3, 4, 5]);
    }

    #[test]
    fn html_mentions_keep_complete_names_and_skip_raw_text() {
        use sofi::used::{SourceFile, SourceKind, UsedMentions};

        let text = "<X-A.b></X-A.b><my-élément></my-élément>\n\
            <SCRIPT></scripture><x-hidden></ScRiPt><x-after>\n\
            <style><x-hidden></STYLE ><x-last>";
        let mentions =
            UsedMentions::scan(&[SourceFile { kind: SourceKind::Html, text: text.to_owned() }]);
        let tags = ["x-a.b", "my-élément", "x-after", "x-last"];
        assert_eq!(mentions.tags(), &tags.map(String::from).into_iter().collect());
    }

    #[rstest::rstest]
    #[case::html(
        include_str!("fixtures/lint/page.html"),
        Syntax::Html,
        &[
            "9: <sl-button> unknown attribute \"varient\" (did you mean \"variant\"?)",
            "11: <sl-button> variant: value \"huge\" not in \"primary\" | \"danger\" | \"2x\"",
            "12: <sl-button> unknown slot \"footr\"",
            "13: unknown element <sl-buton> (did you mean <sl-button>?)",
        ],
    )]
    #[case::maud(
        include_str!("fixtures/lint/page.rs"),
        Syntax::Maud,
        &[
            "11: <sl-button> unknown attribute \"varient\" (did you mean \"variant\"?)",
            "14: <sl-button> variant: value \"huge\" not in \"primary\" | \"danger\" | \"2x\"",
            "15: <sl-button> unknown slot \"footr\"",
            "16: unknown element <sl-buton> (did you mean <sl-button>?)",
        ],
    )]
    fn fixture_findings(#[case] source: &str, #[case] syntax: Syntax, #[case] expected: &[&str]) {
        assert_eq!(lines(source, syntax), expected);
    }

    #[test]
    fn html_check_is_empty_for_good_markup() {
        assert_eq!(
            findings(r#"<sl-button variant="danger" slot="x"></sl-button>"#, Syntax::Html),
            []
        );
        assert_eq!(
            findings("<sl-button sise></sl-button>", Syntax::Html),
            [MarkupFinding::UnknownAttribute {
                line: 1,
                tag: "sl-button".parse().unwrap(),
                name: "sise".to_owned(),
                suggestion: Some("size".to_owned()),
            }]
        );
    }

    #[test]
    fn renamed_tags_are_checked_under_the_new_name() {
        let generated = Elements::new(MANIFEST).rename(parsed(["sl-*=x-*"])).generate().unwrap();
        let findings = Linter::new(&generated)
            .check("<x-button varient></x-button><sl-button></sl-button>", Syntax::Html);
        assert_eq!(
            findings,
            [MarkupFinding::UnknownAttribute {
                line: 1,
                tag: "x-button".parse().unwrap(),
                name: "varient".to_owned(),
                suggestion: Some("variant".to_owned()),
            }]
        );
    }

    #[rstest::rstest]
    #[case::html_single_quoted_valid(
        Syntax::Html,
        "<sl-button variant='primary' disabled></sl-button>",
        &[],
    )]
    #[case::maud_conditional_with_bad_variant(
        Syntax::Maud,
        r#"html! { @if true { sl-button.cta variant="huge" {} } }"#,
        &[r#"1: <sl-button> variant: value "huge" not in "primary" | "danger" | "2x""#],
    )]
    fn lint_edge_cases(#[case] syntax: Syntax, #[case] source: &str, #[case] expected: &[&str]) {
        assert_eq!(lines(source, syntax), expected);
    }
}
