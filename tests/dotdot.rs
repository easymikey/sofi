#[cfg(test)]
mod tests {
    use sofi::{Diagnostic, maud::Elements};
    #[cfg(unix)]
    use sofi_test_common::fixture;

    /// The diagnostics of generating from the manifest at `path`.
    fn manifest_diagnostics(path: impl AsRef<std::path::Path>) -> Vec<Diagnostic> {
        Elements::new(path.as_ref()).generate().unwrap().diagnostics().cloned().collect()
    }

    #[test]
    fn a_manifest_path_through_dot_dot_resolves_its_types() {
        let direct = "fixtures/dotdot/pkg/custom-elements.json";
        let through = "fixtures/dotdot/sub/../pkg/custom-elements.json";
        assert_eq!(manifest_diagnostics(direct), []);
        assert_eq!(manifest_diagnostics(through), []);
    }

    #[test]
    fn a_manifest_path_that_starts_with_dot_dot_resolves_its_types() {
        let through = "../tests/fixtures/dotdot/pkg/custom-elements.json";
        assert_eq!(manifest_diagnostics(through), []);
    }

    #[test]
    #[cfg(unix)]
    fn a_manifest_path_through_a_symlinked_directory_resolves_its_types() {
        let links = tempfile::tempdir().unwrap();
        let package = fixture::canonicalize("fixtures/dotdot/pkg").unwrap();
        fixture::symlink(&package, links.path().join("link")).unwrap();
        let diagnostics = manifest_diagnostics(links.path().join("link/custom-elements.json"));
        assert_eq!(diagnostics, []);
    }
}
