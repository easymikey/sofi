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

/// `mode` is typed `Mode` from `node_modules/dep` inside the package.
#[test]
fn types_from_the_package_node_modules_are_read() -> Test {
    assert_eq!(diagnostics("inside-ok")?, []);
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
