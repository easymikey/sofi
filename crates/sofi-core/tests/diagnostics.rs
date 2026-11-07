//! Problems that do not stop generation come back as data.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

use sofi_core::{Backend, Diagnostic};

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

fn diagnostics(backend: Backend) -> Vec<Diagnostic> {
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
    let found = diagnostics(Backend::Core);
    assert!(found.contains(&Diagnostic::DuplicateTag {
        tag: "x-a".to_owned(),
        module: "x.js".to_owned(),
    }));
    assert!(found.contains(&Diagnostic::Unresolved { count: 1 }));
    assert_eq!(found.len(), 2, "{found:?}");
}

#[test]
fn leptos_reports_skipped_names_and_invalid_tags() {
    let found = diagnostics(Backend::Leptos);
    assert!(found.contains(&Diagnostic::SkippedName {
        tag: "x-a".to_owned(),
        name: "foo.bar".to_owned(),
    }));
    assert!(found.contains(&Diagnostic::InvalidTag {
        tag: "x-\"c".to_owned(),
        backend: Backend::Leptos,
    }));
}

#[test]
fn dioxus_reports_invalid_tags_only() {
    let found = diagnostics(Backend::Dioxus);
    assert!(found.contains(&Diagnostic::InvalidTag {
        tag: "x-\"c".to_owned(),
        backend: Backend::Dioxus,
    }));
    assert!(
        !found
            .iter()
            .any(|diagnostic| matches!(diagnostic, Diagnostic::SkippedName { .. }))
    );
}
