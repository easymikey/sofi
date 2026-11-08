//! Problems that do not stop generation come back as data.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

use sofi_core::{Diagnostic, html::Elements, port::Unsupported};

#[test]
fn duplicate_tag_and_unresolved_for_every_backend() {
    let generated = Elements::new("tests/fixtures/diagnostics.json")
        .generate()
        .unwrap();
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert!(found.contains(&&Diagnostic::DuplicateTag {
        tag: "x-a".parse().unwrap(),
        module: "x.js".to_owned(),
    }));
    assert!(found.contains(&&Diagnostic::Unresolved { count: 1 }));
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn messages_name_the_backend_as_they_did_before_the_trait() {
    let tag =
        |name: &str| format!("<x-\"c> is not a valid {name} tag, no component markup");
    let maud = Diagnostic::Unsupported {
        backend: "maud",
        tag: "x-\"c".parse().unwrap(),
        what: Unsupported::Tag,
    };
    assert_eq!(maud.to_string(), tag("Maud"));
}

#[test]
fn a_tag_that_is_no_custom_element_name_is_reported_and_skipped() {
    let generated = Elements::new("tests/fixtures/invalid-tag.json")
        .generate()
        .unwrap();
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert_eq!(
        found,
        [&Diagnostic::InvalidTag {
            tag: "Plain".to_owned(),
            module: "x.js".to_owned(),
        }]
    );
    let code = generated.to_string();
    assert!(code.contains("XA"), "{code}");
    assert!(!code.contains("Plain"), "{code}");
}

#[test]
fn a_package_json_that_is_not_json_is_a_diagnostic() {
    let generated = Elements::new("tests/fixtures/broken-package/custom-elements.json")
        .generate()
        .unwrap();
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert!(
        matches!(
            found.as_slice(),
            [Diagnostic::InvalidPackageJson { path, problem }]
                if path.ends_with("broken-package/package.json") && !problem.is_empty()
        ),
        "{found:?}"
    );
}
