//! The paths sofi-core owns for every port: reporting invalid markup tags.
//! `OneFile` doubles as the smallest out-of-tree port: it implements
//! `Backend` with the required methods only.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

use sofi_core::{
    Backend,
    Diagnostic,
    Elements,
    Scripts,
    port::{self, Element, Unsupported},
};

/// A port that reports only invalid tags.
#[derive(Debug, Default)]
struct OneFile;

impl Backend for OneFile {
    const NAME: &'static str = "onefile";
    const SCRIPTS: Scripts = Scripts::Omitted;

    fn unsupported(&self, element: &Element) -> Vec<Unsupported> {
        port::invalid_markup_tag(element).into_iter().collect()
    }
}

#[test]
fn invalid_tag_is_reported_and_invalid_name_is_not() {
    let generated = Elements::<OneFile>::new("tests/fixtures/invalid-markup-tag.json")
        .generate()
        .unwrap();
    let found: Vec<&Diagnostic> = generated.diagnostics().collect();
    assert!(found.contains(&&Diagnostic::Unsupported {
        backend: "onefile",
        tag: "x-\"c".parse().unwrap(),
        what: Unsupported::Tag,
    }));
    assert!(
        !found.iter().any(|found| matches!(
            found,
            Diagnostic::Unsupported {
                what: Unsupported::Name(_),
                ..
            }
        )),
        "{found:?}"
    );
}
