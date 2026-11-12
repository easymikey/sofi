#![expect(clippy::disallowed_methods, reason = "the test inspects files on disk")]
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]
//! The `fixtures/ui-kit` library, generated from its own directory only: no
//! `node_modules` above it; its package.json sits above the manifest.

use std::path::{Path, PathBuf};

use sofi_core::html::Elements;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LIBRARY: &str = "../../fixtures/ui-kit";

fn library() -> std::io::Result<PathBuf> {
    std::fs::canonicalize(LIBRARY)
}

fn manifest() -> std::io::Result<PathBuf> {
    library().map(|dir| dir.join("dist/custom-elements.json"))
}

/// The generated module with the machine-specific manifest path masked.
fn generated_text(manifest: &Path) -> Result<String, Box<dyn std::error::Error>> {
    // The import map depends on which packages the machine's cache holds.
    Ok(Elements::new(manifest)
        .generate()?
        .to_string()
        .replace(&manifest.display().to_string(), "<manifest>")
        .lines()
        .filter(|line| !line.starts_with("pub const IMPORT_MAP"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// The `Unresolved` diagnostics of the library read from `manifest`.
fn unresolved(manifest: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    Ok(Elements::new(manifest)
        .generate()?
        .diagnostics()
        .filter(|diagnostic| {
            matches!(diagnostic, sofi_core::Diagnostic::Unresolved { .. })
        })
        .map(ToString::to_string)
        .collect())
}

#[test]
fn no_node_modules_exists_above_the_library() -> TestResult {
    // given the library directory
    let dir = library()?;

    // when every directory above it is searched
    let found = dir
        .ancestors()
        .map(|ancestor| ancestor.join("node_modules"))
        .filter(|candidate| candidate.exists())
        .collect::<Vec<_>>();

    // then none holds a node_modules
    assert_eq!(found, Vec::<PathBuf>::new());
    Ok(())
}

#[test]
fn html_generation_holds_every_component() -> TestResult {
    // given the library, which has no package.json or node_modules to lean on
    let manifest = manifest()?;

    // when the html module is generated
    let text = generated_text(&manifest)?;

    // then every component is there, in a snapshot
    let missing = ["UiBadge", "UiButton", "UiCard", "UiList"]
        .into_iter()
        .filter(|name| !text.contains(&format!("pub struct {name} ")))
        .collect::<Vec<_>>();
    assert_eq!(missing, Vec::<&str>::new());
    insta::assert_snapshot!(text);
    Ok(())
}

#[test]
fn a_property_typed_with_a_lit_type_is_unknown_with_a_diagnostic() -> TestResult {
    // given a card whose `header` is a `TemplateResult` of lit, which is not
    // installed
    let manifest = manifest()?;

    // when the library is generated
    let report = unresolved(&manifest)?;

    // then that property is the one unresolved type, reported
    assert_eq!(report, ["<ui-card> header typed Unknown"]);
    Ok(())
}

#[test]
fn a_type_imported_through_the_package_own_name_resolves() -> TestResult {
    // given a badge whose `size` is `Size` imported from
    // `@sofi-fixtures/ui-kit/types.js`, the package's own name
    let manifest = manifest()?;

    // when the library is generated
    let text = generated_text(&manifest)?;

    // then `Size` is a generated enum and the badge uses it
    assert!(text.contains("pub enum Size {"));
    assert!(text.contains("pub size: Option<Size>,"));
    Ok(())
}

#[test]
fn a_manifest_path_that_climbs_with_dotdot_keeps_the_named_types() -> TestResult {
    // given the manifest named by a relative path that starts with `..`
    let relative = Path::new(LIBRARY).join("dist/custom-elements.json");

    // when the library is generated
    let report = unresolved(&relative)?;

    // then only the Lit-typed header stays Unknown, as by an absolute path
    assert_eq!(report, ["<ui-card> header typed Unknown"]);
    Ok(())
}

#[test]
fn an_event_typed_with_a_library_interface_gets_that_type() -> TestResult {
    // given a button whose `ui-press` is `CustomEvent<PressDetail>`, with
    // `PressDetail` an interface of the library that `ui-button.d.ts` does not
    // import
    let manifest = manifest()?;

    // when the library is generated
    let text = generated_text(&manifest)?;

    // then `PressDetail` is a generated struct and the event's detail
    assert!(text.contains("pub struct PressDetail {"));
    assert!(text.contains("/// Detail: [`PressDetail`]."));
    Ok(())
}
