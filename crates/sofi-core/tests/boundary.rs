//! Types come only from the package: a manifest, a `package.json` or a
//! `.d.ts` file that points outside it reads nothing there.
#![expect(clippy::disallowed_methods, reason = "the test sets up files on disk")]
#![expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]

use rstest::rstest;
use sofi_core::{Diagnostic, html::Elements};

type Test = Result<(), Box<dyn std::error::Error>>;

/// The diagnostics of the fixture `boundary/{dir}`.
fn diagnostics(dir: &str) -> Result<Vec<Diagnostic>, Box<dyn std::error::Error>> {
    Ok(Elements::new(format!(
        "tests/fixtures/boundary/{dir}/custom-elements.json"
    ))
    .cache("tests/fixtures/cache")
    .generate()?
    .diagnostics()
    .cloned()
    .collect())
}

/// `mode` is typed `Secret`, declared only in `boundary/outside/`.
#[rstest]
#[case::a_reexport_that_leaves_the_package("inside")]
#[case::a_module_path_that_leaves_the_package("by-path")]
#[case::a_package_json_types_that_leaves_the_package("by-package-json")]
fn types_outside_the_package_are_not_read(#[case] dir: &str) -> Test {
    assert_eq!(
        diagnostics(dir)?,
        [Diagnostic::Unresolved {
            tag: "x-a".parse()?,
            names: vec!["mode".to_owned()],
        }]
    );
    Ok(())
}

/// `mode` is typed `Mode` from `dep`, which the package's lock puts in the
/// cache.
#[test]
fn types_from_a_cached_dependency_are_read() -> Test {
    assert_eq!(diagnostics("inside-ok")?, []);
    Ok(())
}

/// The lock names `dep`, but the cache lacks it: a diagnostic, not a silent
/// `Unknown`.
#[test]
fn a_locked_dependency_missing_from_the_cache_is_reported() -> Test {
    // given a library whose lock names a package the cache does not hold
    let empty = tempfile::tempdir()?;
    // when it is generated
    let found: Vec<Diagnostic> =
        Elements::new("tests/fixtures/boundary/inside-ok/custom-elements.json")
            .cache(empty.path())
            .generate()?
            .diagnostics()
            .cloned()
            .collect();
    // then the diagnostic names the package and the fix
    assert!(found.contains(&Diagnostic::MissingDependency {
        name: "dep".to_owned(),
        version: "1.0.0".to_owned(),
    }));
    assert_eq!(
        found
            .iter()
            .map(ToString::to_string)
            .find(|text| text.contains("dep@")),
        Some("dependency dep@1.0.0 is not in the cache; run sofi fetch".to_owned())
    );
    Ok(())
}

/// `package.json` names `t/index.d.ts`, and `t` links to a directory outside
/// the package.
#[test]
#[cfg(unix)]
fn a_types_directory_that_links_outside_the_package_is_not_read() -> Test {
    let outside = tempfile::tempdir()?;
    std::fs::write(
        outside.path().join("secret.d.ts"),
        "export type Secret = 'leak' | 'out';\n",
    )?;
    let package = tempfile::tempdir()?;
    std::os::unix::fs::symlink(outside.path(), package.path().join("t"))?;
    std::fs::write(
        package.path().join("package.json"),
        r#"{"name": "linked", "types": "t/index.d.ts"}"#,
    )?;
    std::fs::copy(
        "tests/fixtures/boundary/by-package-json/custom-elements.json",
        package.path().join("custom-elements.json"),
    )?;
    let found: Vec<Diagnostic> =
        Elements::new(package.path().join("custom-elements.json"))
            .generate()?
            .diagnostics()
            .cloned()
            .collect();
    assert_eq!(
        found,
        [Diagnostic::Unresolved {
            tag: "x-a".parse()?,
            names: vec!["mode".to_owned()],
        }]
    );
    Ok(())
}
