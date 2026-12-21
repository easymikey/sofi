#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, html::Elements};
    #[cfg(unix)]
    use sofi_test_common::fixture;

    /// The diagnostics of generating from the manifest at `path`.
    fn manifest_diagnostics(path: impl AsRef<std::path::Path>) -> Vec<Diagnostic> {
        Elements::new(path.as_ref()).generate().unwrap().diagnostics().cloned().collect()
    }

    #[test]
    fn a_manifest_path_through_dot_dot_resolves_its_types() {
        // given a package whose `mode` type is declared in a re-exported file
        let direct = "fixtures/dotdot/pkg/custom-elements.json";
        // when the manifest is reached from a sibling directory through `..`
        let through = "fixtures/dotdot/sub/../pkg/custom-elements.json";
        // then nothing is unresolved, as by the direct path
        assert_eq!(manifest_diagnostics(direct), []);
        assert_eq!(manifest_diagnostics(through), []);
    }

    #[test]
    fn a_manifest_path_that_starts_with_dot_dot_resolves_its_types() {
        // given a package under the crate directory
        // when the manifest is reached by leaving the crate and coming back
        let through = "../tests/fixtures/dotdot/pkg/custom-elements.json";
        // then nothing is unresolved
        assert_eq!(manifest_diagnostics(through), []);
    }

    #[test]
    #[cfg(unix)]
    fn a_manifest_path_through_a_symlinked_directory_resolves_its_types() {
        // given a symlink to the package directory
        let links = tempfile::tempdir().unwrap();
        let package = fixture::canonicalize("fixtures/dotdot/pkg").unwrap();
        fixture::symlink(&package, links.path().join("link")).unwrap();
        // when the manifest is reached through the link
        let diagnostics = manifest_diagnostics(links.path().join("link/custom-elements.json"));
        // then nothing is unresolved
        assert_eq!(diagnostics, []);
    }
}
