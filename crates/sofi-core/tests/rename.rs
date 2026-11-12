//! Renamed tags: emitted tag text changes, Rust names stay.

mod elements {
    //! The same renames through [`sofi_core::html::Elements`] on the fixture
    //! files.
    #![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

    use std::error::Error as StdError;

    use sofi_core::{Diagnostic, Error, Errors, RenameProblem, html::Elements};

    type Test = Result<(), Box<dyn StdError>>;

    const BUTTON: &str = "tests/fixtures/button.json";
    const SHOELACE: &str = "tests/fixtures/shoelace-2.20.1.json";

    fn text(elements: &Elements) -> Result<String, Errors> {
        Ok(elements.generate()?.to_string())
    }

    fn failure(elements: &Elements) -> Result<Errors, Box<dyn StdError>> {
        Ok(elements.generate().err().ok_or("generation succeeded")?)
    }

    #[test]
    fn rename_emits_the_new_tag_under_the_old_name() -> Test {
        let code = text(&Elements::new(BUTTON).rename("sl-*", "acme-*-v2"))?;
        assert!(code.contains("pub struct SlButton"), "{code}");
        assert!(code.contains("<acme-button-v2"), "{code}");
        assert!(!code.contains("<sl-button"), "{code}");
        let plain = text(&Elements::new(BUTTON).rename("sl-*", "acme-*"))?;
        assert!(plain.contains("<acme-button"), "{plain}");
        assert!(!plain.contains("<sl-button"), "{plain}");
        Ok(())
    }

    #[test]
    fn only_with_a_question_mark_keeps_the_tag_with_any_one_character() -> Test {
        // given
        let elements = Elements::new(BUTTON).only(["sl-?utton"]);
        // when
        let code = text(&elements)?;
        // then
        assert!(code.contains("pub struct SlButton"), "{code}");
        Ok(())
    }

    #[test]
    fn rename_pattern_with_a_question_mark_is_an_error() -> Test {
        // given
        let elements = Elements::new(BUTTON).rename("sl-?utton", "acme-button");
        // when
        let errors = failure(&elements)?;
        // then
        let kinds: Vec<_> = errors.into_iter().collect();
        assert!(
            matches!(
                kinds.as_slice(),
                [Error::Rename {
                    problem: RenameProblem::QuestionMark,
                    ..
                }]
            ),
            "{kinds:?}"
        );
        Ok(())
    }

    fn renamed_error(to: &str) -> Result<String, Box<dyn StdError>> {
        Ok(failure(&Elements::new(BUTTON).rename("sl-*", to))?.to_string())
    }

    #[test]
    fn invalid_renamed_tag_is_an_error_naming_it() -> Test {
        assert_eq!(
            renamed_error("Acme-*")?,
            r#"renaming <sl-button> with "sl-*" = "Acme-*" gives "Acme-button", which is not a custom element name"#
        );
        assert_eq!(
            renamed_error("*")?,
            r#"renaming <sl-button> with "sl-*" = "*" gives "button", which is not a custom element name"#
        );
        Ok(())
    }

    #[test]
    fn the_first_rule_that_matches_renames_and_other_tags_stay() -> Test {
        let elements = Elements::new(SHOELACE)
            .only(["sl-button", "sl-badge", "sl-icon"])
            .rename("sl-button", "acme-btn")
            .rename("sl-b*", "acme-b*")
            .rename("sl-button", "never");
        let code = text(&elements)?;
        assert!(code.contains("<acme-btn"), "{code}");
        assert!(code.contains("<acme-badge"), "{code}");
        assert!(code.contains("<sl-icon"), "{code}");
        assert!(!code.contains("never"), "{code}");
        Ok(())
    }

    #[test]
    fn only_extends_and_no_globs_change_nothing() -> Test {
        let all = Elements::new(SHOELACE);
        let both = text(&all.clone().only(["sl-button"]).only(["sl-badge"]))?;
        assert_eq!(both, text(&all.clone().only(["sl-button", "sl-badge"]))?);
        assert!(
            both.contains("SlBadge") && both.contains("SlButton"),
            "{both}"
        );
        assert!(!both.contains("pub struct SlIcon "), "{both}");
        assert_eq!(text(&all.clone().only(Vec::<String>::new()))?, text(&all)?);
        let fewer = text(&all.except(["sl-icon*"]).except(["sl-button"]))?;
        assert!(
            fewer.contains("SlBadge") && !fewer.contains("pub struct SlIcon "),
            "{fewer}"
        );
        assert!(!fewer.contains("pub struct SlButton "), "{fewer}");
        Ok(())
    }

    #[test]
    fn settings_select_by_the_manifest_tag_whatever_the_order() -> Test {
        let base = || Elements::new(SHOELACE);
        let a = base()
            .only(["sl-b*"])
            .except(["sl-badge"])
            .rename("sl-*", "acme-*");
        let b = base()
            .rename("sl-*", "acme-*")
            .except(["sl-badge"])
            .only(["sl-b*"]);
        let code = text(&a)?;
        assert_eq!(code, text(&b)?);
        assert!(code.contains("<acme-button"), "{code}");
        assert!(!code.contains("SlBadge"), "{code}");
        Ok(())
    }

    #[test]
    fn bad_patterns_globs_and_results_are_reported_together() -> Test {
        let errors = failure(
            &Elements::new(BUTTON)
                .only(["X Y"])
                .rename("a-*-*", "b-*")
                .rename("sl-*", "acme"),
        )?;
        let shown = errors.to_string();
        let kinds: Vec<_> = errors.into_iter().collect();
        assert!(
            matches!(
                kinds.as_slice(),
                [
                    Error::Glob { .. },
                    Error::Rename {
                        problem: RenameProblem::MoreThanOneStar,
                        ..
                    },
                    Error::Rename {
                        problem: RenameProblem::UnequalStars,
                        ..
                    },
                ]
            ),
            "{shown}"
        );
        assert!(
            shown.contains(
                "cannot rename \"sl-*\" to \"acme\": the patterns need the same number of `*`"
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
        let invalid =
            failure(&Elements::new(BUTTON).only(["X Y"]).rename("sl-*", "*"))?;
        let invalid_shown = invalid.to_string();
        let invalid_kinds: Vec<_> = invalid.into_iter().collect();
        assert!(
            matches!(
                invalid_kinds.as_slice(),
                [Error::Glob { .. }, Error::RenamedTag { .. }]
            ),
            "{invalid_kinds:?}"
        );
        assert!(
            invalid_shown.contains("gives \"button\""),
            "{invalid_shown}"
        );
        Ok(())
    }

    #[test]
    fn missing_manifest_and_bad_glob_are_reported_together() -> Test {
        let errors =
            failure(&Elements::new("tests/fixtures/missing.json").only(["X Y"]))?;
        assert_eq!(errors.into_iter().count(), 2);
        Ok(())
    }

    #[test]
    fn a_glob_that_matches_no_tag_is_reported() -> Test {
        let generated = Elements::new(BUTTON)
            .only(["sl-*", "zz-*"])
            .except(["md-*"])
            .generate()?;
        let globs: Vec<_> = generated
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedGlob { .. }))
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            globs,
            [
                r#"tag glob "zz-*" matches no tag"#,
                r#"tag glob "md-*" matches no tag"#,
            ]
        );
        Ok(())
    }

    #[test]
    fn a_glob_that_matches_no_tag_suggests_the_closest_tag() -> Test {
        let generated = Elements::new(BUTTON)
            .only(["sl-button", "sl-buton", "zz-*"])
            .generate()?;
        let texts: Vec<_> = generated
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedGlob { .. }))
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            texts,
            [
                r#"tag glob "sl-buton" matches no tag; did you mean "sl-button"?"#,
                r#"tag glob "zz-*" matches no tag"#,
            ]
        );
        Ok(())
    }

    fn unused(elements: &Elements) -> Result<Vec<Diagnostic>, Errors> {
        Ok(elements
            .generate()?
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. }))
            .cloned()
            .collect())
    }

    #[test]
    fn a_rename_that_only_a_skipped_tag_would_break_is_fine() -> Test {
        let elements = Elements::new(SHOELACE)
            .only(["sl-badge"])
            .rename("sl-icon", "icon")
            .rename("sl-*", "acme-*");
        let code = text(&elements)?;
        assert!(code.contains("<acme-badge"), "{code}");
        assert_eq!(
            unused(&elements)?,
            [Diagnostic::UnusedRename {
                from: "sl-icon".to_owned()
            }]
        );
        Ok(())
    }

    #[test]
    fn a_rename_of_an_emitted_dependency_is_used() -> Test {
        let elements = Elements::new(SHOELACE)
            .only(["sl-dialog"])
            .rename("sl-icon-button", "acme-icon-button");
        let code = text(&elements)?;
        assert!(code.contains("acme-icon-button"), "{code}");
        assert_eq!(unused(&elements)?, Vec::<Diagnostic>::new());
        Ok(())
    }

    #[test]
    fn a_rename_of_an_emitted_dependency_is_still_validated() -> Test {
        let errors = failure(
            &Elements::new(SHOELACE)
                .only(["sl-dialog"])
                .rename("sl-icon-button", "button"),
        )?;
        let shown = errors.to_string();
        let kinds: Vec<_> = errors.into_iter().collect();
        assert!(
            matches!(kinds.as_slice(), [Error::RenamedTag { .. }]),
            "{kinds:?}"
        );
        assert!(shown.contains("gives \"button\""), "{shown}");
        Ok(())
    }

    #[test]
    fn a_rule_that_renames_nothing_is_a_diagnostic() -> Test {
        let generated = Elements::new(BUTTON)
            .rename("md-*", "x-*")
            .rename("sl-*", "acme-*")
            .rename("sl-button", "never-used")
            .generate()?;
        let unused: Vec<_> = generated
            .diagnostics()
            .filter(|diagnostic| matches!(diagnostic, Diagnostic::UnusedRename { .. }))
            .collect();
        let expected = ["md-*", "sl-button"].map(|from| Diagnostic::UnusedRename {
            from: from.to_owned(),
        });
        assert_eq!(unused, expected.iter().collect::<Vec<_>>());
        Ok(())
    }
}
