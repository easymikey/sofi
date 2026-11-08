//! Renamed tags: emitted tag text changes, Rust names stay.

const BUTTON: &str = include_str!("fixtures/button.json");

/// The generated code, else the error text.
fn renamed(to: &str, suffix: &str) -> String {
    let options = sofi_core::Options {
        tag_prefix_from: "sl-",
        tag_prefix_to: to,
        tag_suffix: suffix,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(BUTTON, "button.json", &options)
        .map_or_else(|error| error.to_string(), |generated| generated.code)
}

#[test]
fn core_emits_the_new_tag_under_the_old_name() {
    let code = renamed("acme-", "");
    assert!(code.contains("pub struct SlButton"), "{code}");
    assert!(code.contains("<acme-button"), "{code}");
    assert!(!code.contains("<sl-button"), "{code}");
    assert!(renamed("acme-", "-v2").contains("<acme-button-v2"));
}

#[test]
fn invalid_renamed_tag_is_an_error_naming_it() {
    for (to, tag) in [("Acme-", "<Acme-button>"), ("", "<button>")] {
        let error = renamed(to, "");
        assert!(
            error.starts_with(&format!("renamed tag {tag} is not")),
            "{error}"
        );
    }
}

mod elements {
    //! The same renames through [`sofi_core::html::Elements`] on the fixture
    //! files.
    #![expect(
        clippy::unwrap_used,
        reason = "a failed setup step should fail the test"
    )]
    use sofi_core::{Diagnostic, Error, RenameProblem, html::Elements};

    const BUTTON: &str = "tests/fixtures/button.json";
    const SHOELACE: &str = "tests/fixtures/shoelace-2.20.1.json";

    fn text(elements: &Elements) -> String {
        elements.generate().unwrap().to_string()
    }

    #[test]
    fn rename_emits_the_new_tag_under_the_old_name() {
        let code = text(&Elements::new(BUTTON).rename("sl-*", "acme-*-v2"));
        assert!(code.contains("pub struct SlButton"), "{code}");
        assert!(code.contains("<acme-button-v2"), "{code}");
        assert!(!code.contains("<sl-button"), "{code}");
    }

    #[test]
    fn the_first_rule_that_matches_renames_and_other_tags_stay() {
        let elements = Elements::new(SHOELACE)
            .only(["sl-button", "sl-badge", "sl-icon"])
            .rename("sl-button", "acme-btn")
            .rename("sl-b*", "acme-b*")
            .rename("sl-button", "never");
        let code = text(&elements);
        assert!(code.contains("<acme-btn"), "{code}");
        assert!(code.contains("<acme-badge"), "{code}");
        assert!(code.contains("<sl-icon"), "{code}");
        assert!(!code.contains("never"), "{code}");
    }

    #[test]
    fn only_extends_and_no_globs_change_nothing() {
        let all = Elements::new(SHOELACE);
        let both = text(&all.clone().only(["sl-button"]).only(["sl-badge"]));
        assert_eq!(both, text(&all.clone().only(["sl-button", "sl-badge"])));
        assert!(
            both.contains("SlBadge") && both.contains("SlButton"),
            "{both}"
        );
        assert!(!both.contains("pub struct SlIcon "), "{both}");
        assert_eq!(text(&all.clone().only(Vec::<String>::new())), text(&all));
        let fewer = text(&all.except(["sl-icon*"]).except(["sl-button"]));
        assert!(
            fewer.contains("SlBadge") && !fewer.contains("pub struct SlIcon "),
            "{fewer}"
        );
        assert!(!fewer.contains("pub struct SlButton "), "{fewer}");
    }

    #[test]
    fn settings_select_by_the_manifest_tag_whatever_the_order() {
        let base = || Elements::new(SHOELACE);
        let a = base()
            .only(["sl-b*"])
            .except(["sl-badge"])
            .rename("sl-*", "acme-*");
        let b = base()
            .rename("sl-*", "acme-*")
            .except(["sl-badge"])
            .only(["sl-b*"]);
        let code = text(&a);
        assert_eq!(code, text(&b));
        assert!(code.contains("<acme-button"), "{code}");
        assert!(!code.contains("SlBadge"), "{code}");
    }

    #[test]
    fn bad_patterns_globs_and_results_are_reported_together() {
        let errors = Elements::new(BUTTON)
            .only(["X Y"])
            .rename("a-*-*", "b-*")
            .rename("sl-*", "acme")
            .generate()
            .unwrap_err();
        let shown = errors.to_string();
        let kinds: Vec<_> = errors.into_iter().collect();
        assert!(
            matches!(
                kinds.as_slice(),
                [
                    Error::Glob { .. },
                    Error::Rename { problem: RenameProblem::MoreThanOneStar, .. },
                    Error::Rename { problem: RenameProblem::UnequalStars, from, to },
                ] if from == "sl-*" && to == "acme"
            ),
            "{shown}"
        );
        assert!(
            shown.contains(
                "cannot rename \"a-*-*\" to \"b-*\": a pattern has more than one `*`"
            ),
            "{shown}"
        );
        assert_eq!(shown.lines().count(), 4, "{shown}");
        assert!(shown.starts_with("3 errors:\n"), "{shown}");
        let invalid = Elements::new(BUTTON)
            .only(["X Y"])
            .rename("sl-*", "*")
            .generate()
            .unwrap_err();
        let invalid_kinds: Vec<_> = invalid.into_iter().collect();
        assert!(
            matches!(invalid_kinds.as_slice(), [Error::Glob { .. }, Error::RenamedTag { renamed, .. }] if renamed == "button"),
            "{invalid_kinds:?}"
        );
    }

    #[test]
    fn missing_manifest_and_bad_glob_are_reported_together() {
        let errors = Elements::new("tests/fixtures/missing.json")
            .only(["X Y"])
            .generate()
            .unwrap_err();
        assert_eq!(errors.into_iter().count(), 2);
    }

    #[test]
    fn a_glob_that_matches_no_tag_is_reported() {
        let generated = Elements::new(BUTTON)
            .only(["sl-*", "zz-*"])
            .except(["md-*", "sl-button"])
            .generate()
            .unwrap();
        let globs: Vec<_> = generated
            .diagnostics()
            .filter_map(|diagnostic| {
                if let Diagnostic::UnusedGlob { glob } = diagnostic {
                    Some(glob.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(globs, ["zz-*", "md-*"]);
    }

    fn unused(elements: &Elements) -> Vec<String> {
        elements
            .generate()
            .unwrap()
            .diagnostics()
            .filter_map(|diagnostic| {
                if let Diagnostic::UnusedRename { from } = diagnostic {
                    Some(from.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn a_rename_that_only_a_skipped_tag_would_break_is_fine() {
        let elements = Elements::new(SHOELACE)
            .only(["sl-badge"])
            .rename("sl-icon", "icon")
            .rename("sl-*", "acme-*");
        let code = text(&elements);
        assert!(code.contains("<acme-badge"), "{code}");
        assert_eq!(unused(&elements), ["sl-icon"]);
    }

    #[test]
    fn a_rename_of_an_emitted_dependency_is_used() {
        let elements = Elements::new(SHOELACE)
            .only(["sl-dialog"])
            .rename("sl-icon-button", "acme-icon-button");
        let code = text(&elements);
        assert!(code.contains("acme-icon-button"), "{code}");
        assert_eq!(unused(&elements), Vec::<String>::new());
    }

    #[test]
    fn a_rename_of_an_emitted_dependency_is_still_validated() {
        let errors = Elements::new(SHOELACE)
            .only(["sl-dialog"])
            .rename("sl-icon-button", "button")
            .generate()
            .unwrap_err();
        let kinds: Vec<_> = errors.into_iter().collect();
        assert!(
            matches!(kinds.as_slice(), [Error::RenamedTag { renamed, .. }] if renamed == "button"),
            "{kinds:?}"
        );
    }

    #[test]
    fn a_rule_that_renames_nothing_is_a_diagnostic() {
        let generated = Elements::new(BUTTON)
            .rename("md-*", "x-*")
            .rename("sl-*", "acme-*")
            .rename("sl-button", "never-used")
            .generate()
            .unwrap();
        let unused: Vec<_> = generated
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. }))
            .collect();
        let expected = ["md-*", "sl-button"].map(|from| Diagnostic::UnusedRename {
            from: from.to_owned(),
        });
        assert_eq!(unused, expected.iter().collect::<Vec<_>>());
    }
}
