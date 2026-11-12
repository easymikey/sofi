//! A specifier naming the library itself resolves through the `exports` of its
//! package.json; any other bare specifier leads nowhere.
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

use sofi_core::{Diagnostic, html::Elements};

type Test = Result<(), Box<dyn std::error::Error>>;

/// The diagnostics of generating from `exports/{manifest}`.
fn diagnostics(manifest: &str) -> Result<Vec<Diagnostic>, Box<dyn std::error::Error>> {
    Ok(Elements::new(format!("tests/fixtures/exports/{manifest}"))
        .generate()?
        .diagnostics()
        .cloned()
        .collect())
}

#[test]
fn a_subpath_pattern_and_nested_conditions_resolve_own_library_types() -> Test {
    // given `Mode` behind the pattern `./*.js` with nested `import` and `types`
    // conditions, and `Size` behind the subpath `./sizes` with a list of
    // targets when the manifest is generated
    let found = diagnostics("custom-elements.json")?;
    // then both types are found
    assert_eq!(found, []);
    Ok(())
}

#[test]
fn a_subpath_that_exports_does_not_lead_to_is_unresolved() -> Test {
    // given an import of `exports-kit/absent.js`, whose file does not exist
    // when the manifest is generated
    let found = diagnostics("missing.json")?;
    // then the type stays unresolved
    assert_eq!(
        found,
        [Diagnostic::Unresolved {
            tag: "x-a".parse()?,
            names: vec!["gone".to_owned()],
        }]
    );
    Ok(())
}
