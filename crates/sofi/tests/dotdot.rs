//! A manifest path that goes through `..` finds the same types as the path
//! without it.

#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, html::Elements};

    /// The diagnostics of generating from the manifest at `path`.
    fn diagnostics(path: impl AsRef<std::path::Path>) -> Vec<Diagnostic> {
        Elements::new(path.as_ref()).generate().unwrap().diagnostics().cloned().collect()
    }

    #[test]
    fn a_manifest_path_through_dot_dot_resolves_its_types() {
        // given a package whose `mode` type is declared in a re-exported file
        let direct = "tests/fixtures/dotdot/pkg/custom-elements.json";
        // when the manifest is reached from a sibling directory through `..`
        let through = "tests/fixtures/dotdot/sub/../pkg/custom-elements.json";
        // then nothing is unresolved, as by the direct path
        assert_eq!(diagnostics(direct), []);
        assert_eq!(diagnostics(through), []);
    }

    #[test]
    fn a_manifest_path_that_starts_with_dot_dot_resolves_its_types() {
        // given a package under the crate directory
        // when the manifest is reached by leaving the crate and coming back
        let through = "../sofi/tests/fixtures/dotdot/pkg/custom-elements.json";
        // then nothing is unresolved
        assert_eq!(diagnostics(through), []);
    }

    #[test]
    #[cfg(unix)]
    fn a_manifest_path_through_a_symlinked_directory_resolves_its_types() {
        // given a symlink to the package directory
        let links = tempfile::tempdir().unwrap();
        let package = std::fs::canonicalize("tests/fixtures/dotdot/pkg").unwrap();
        std::os::unix::fs::symlink(&package, links.path().join("link")).unwrap();
        // when the manifest is reached through the link
        let found = diagnostics(links.path().join("link/custom-elements.json"));
        // then nothing is unresolved
        assert_eq!(found, []);
    }
}
