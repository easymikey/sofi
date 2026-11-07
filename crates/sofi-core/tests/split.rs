//! The paths sofi-core owns for every port: refusing split output and
//! reporting invalid markup tags. `OneFile` doubles as the smallest
//! out-of-tree port: it implements `Backend` with the required methods only.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

use sofi_core::{
    Backend,
    Content,
    Diagnostic,
    Error,
    Interop,
    LayoutSupport,
    Options,
    Scripts,
    Split,
    port::{self, Element, ElementCode, Emitted, ModuleCode},
};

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
        "attributes": [{ "name": "foo.bar", "type": { "text": "string" } }]
      },
      { "kind": "class", "name": "XC", "customElement": true, "tagName": "x-\"c" }
    ]
  }]
}"#;

/// A port that writes one file and reports only invalid tags.
#[derive(Debug)]
struct OneFile;

impl Backend for OneFile {
    fn name(&self) -> &'static str {
        "onefile"
    }

    fn content(&self) -> Content {
        Content::Html
    }

    fn interop(&self) -> Interop {
        Interop::ServerOnly
    }

    fn scripts(&self) -> Scripts {
        Scripts::Omitted
    }

    fn layouts(&self) -> LayoutSupport {
        LayoutSupport::SingleFileOnly
    }

    fn diagnostics(&self, elements: &[Element]) -> Vec<Diagnostic> {
        elements
            .iter()
            .filter_map(|element| port::invalid_markup_tag(element, self.name()))
            .collect()
    }

    fn element_items(&self, _element: &ElementCode<'_>) -> Emitted {
        Emitted::default()
    }

    fn module_items(&self, _module: &ModuleCode<'_>) -> Emitted {
        Emitted::default()
    }
}

fn options(split: Split) -> Options<'static> {
    Options {
        backend: &OneFile,
        split,
        ..Options::default()
    }
}

#[test]
fn split_output_is_refused_for_a_single_file_port() {
    let error = sofi_core::generate_with(MANIFEST, "x.json", &options(Split::Modules))
        .unwrap_err();
    assert!(matches!(error, Error::SplitBackend("onefile")), "{error:?}");
    assert_eq!(
        error.to_string(),
        "split output is not supported for the Onefile backend; write one file (drop --split / Builder::split)"
    );
}

#[test]
fn invalid_tag_is_reported_and_invalid_name_is_not() {
    let found = sofi_core::generate_with(MANIFEST, "x.json", &options(Split::Off))
        .unwrap()
        .diagnostics;
    assert!(found.contains(&Diagnostic::InvalidMarkupTag {
        backend: "onefile",
        tag: "x-\"c".to_owned(),
    }));
    assert!(
        !found
            .iter()
            .any(|found| matches!(found, Diagnostic::InvalidMarkupName { .. })),
        "{found:?}"
    );
}
