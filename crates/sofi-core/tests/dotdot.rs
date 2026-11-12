//! A manifest path that goes through `..` finds the same types as the path
//! without it.
#![expect(clippy::disallowed_methods, reason = "the test sets up files on disk")]
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

use sofi_core::{Diagnostic, html::Elements};

type Test = Result<(), Box<dyn std::error::Error>>;

/// The diagnostics of generating from the manifest at `path`.
fn diagnostics(
    path: impl AsRef<std::path::Path>,
) -> Result<Vec<Diagnostic>, Box<dyn std::error::Error>> {
    Ok(Elements::new(path.as_ref())
        .generate()?
        .diagnostics()
        .cloned()
        .collect())
}

#[test]
fn a_manifest_path_through_dot_dot_resolves_its_types() -> Test {
    // given a package whose `mode` type is declared in a re-exported file
    let direct = "tests/fixtures/dotdot/pkg/custom-elements.json";
    // when the manifest is reached from a sibling directory through `..`
    let through = "tests/fixtures/dotdot/sub/../pkg/custom-elements.json";
    // then nothing is unresolved, as by the direct path
    assert_eq!(diagnostics(direct)?, []);
    assert_eq!(diagnostics(through)?, []);
    Ok(())
}

#[test]
fn a_manifest_path_that_starts_with_dot_dot_resolves_its_types() -> Test {
    // given a package under the crate directory
    // when the manifest is reached by leaving the crate and coming back
    let through = "../sofi-core/tests/fixtures/dotdot/pkg/custom-elements.json";
    // then nothing is unresolved
    assert_eq!(diagnostics(through)?, []);
    Ok(())
}

#[test]
#[cfg(unix)]
fn a_manifest_path_through_a_symlinked_directory_resolves_its_types() -> Test {
    // given a symlink to the package directory
    let links = tempfile::tempdir()?;
    let package = std::fs::canonicalize("tests/fixtures/dotdot/pkg")?;
    std::os::unix::fs::symlink(&package, links.path().join("link"))?;
    // when the manifest is reached through the link
    let found = diagnostics(links.path().join("link/custom-elements.json"))?;
    // then nothing is unresolved
    assert_eq!(found, []);
    Ok(())
}
