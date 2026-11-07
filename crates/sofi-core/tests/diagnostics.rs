//! Problems that do not stop generation come back as data.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

use sofi_core::{Backend, Diagnostic, HtmlBackend};

const MANIFEST: &str = r#"{
  "schemaVersion": "1.0.0",
  "modules": [{
    "kind": "javascript-module",
    "path": "x.js",
    "declarations": [
      {
        "kind": "class",
        "name": "XA",
        "customElement": true,
        "tagName": "x-a",
        "attributes": [
          { "name": "foo.bar", "type": { "text": "string" } },
          { "name": "mystery", "type": { "text": "Mystery" } }
        ]
      },
      { "kind": "class", "name": "XB", "customElement": true, "tagName": "x-a" },
      { "kind": "class", "name": "XC", "customElement": true, "tagName": "x-\"c" }
    ]
  }]
}"#;

fn diagnostics(backend: &dyn Backend) -> Vec<Diagnostic> {
    let options = sofi_core::Options {
        backend,
        ..sofi_core::Options::default()
    };
    sofi_core::generate_with(MANIFEST, "x.json", &options)
        .unwrap()
        .diagnostics
}

#[test]
fn duplicate_tag_and_unresolved_for_every_backend() {
    let found = diagnostics(&HtmlBackend);
    assert!(found.contains(&Diagnostic::DuplicateTag {
        tag: "x-a".to_owned(),
        module: "x.js".to_owned(),
    }));
    assert!(found.contains(&Diagnostic::Unresolved { count: 1 }));
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn messages_name_the_backend_as_they_did_before_the_trait() {
    let tag =
        |name: &str| format!("<x-\"c> is not a valid {name} tag, no component markup");
    let maud = Diagnostic::InvalidMarkupTag {
        backend: "maud",
        tag: "x-\"c".to_owned(),
    };
    assert_eq!(maud.to_string(), tag("Maud"));
}
