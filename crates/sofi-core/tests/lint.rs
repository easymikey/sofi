//! `sofi_core::lint` and `check_html` on fixtures with each finding kind.

#![expect(clippy::panic, reason = "a bad fixture should fail the test")]

use sofi_core::{Options, Syntax};

const MANIFEST: &str = include_str!("fixtures/button.json");

/// `line: message` for every finding.
fn lines(source: &str, syntax: Syntax) -> Vec<String> {
    match sofi_core::lint(MANIFEST, None, &Options::default(), source, syntax) {
        Ok(findings) => findings
            .iter()
            .map(|finding| format!("{}: {finding}", finding.line))
            .collect(),
        Err(error) => panic!("{error}"),
    }
}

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
fn check_html_is_empty_for_good_markup() {
    assert_eq!(
        sofi_core::check_html(
            MANIFEST,
            r#"<sl-button variant="danger" slot="x"></sl-button>"#
        ),
        []
    );
    assert_eq!(
        sofi_core::check_html(MANIFEST, "<sl-button sise></sl-button>").len(),
        1
    );
}

#[test]
fn renamed_tags_are_checked_under_the_new_name() {
    let options = Options {
        tag_prefix_to: "x-",
        tag_prefix_from: "sl-",
        ..Options::default()
    };
    let findings = sofi_core::lint(
        MANIFEST,
        None,
        &options,
        "<x-button varient></x-button><sl-button></sl-button>",
        Syntax::Html,
    );
    assert_eq!(findings.map(|f| f.len()).ok(), Some(1));
}
