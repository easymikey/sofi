use std::path::{Path, PathBuf};

use sofi::maud::Elements;
use sofi_test_common::fixture;

const LIBRARY: &str = "fixtures/ui-kit";

fn library() -> std::io::Result<PathBuf> {
    fixture::canonicalize(LIBRARY)
}

fn manifest() -> std::io::Result<PathBuf> {
    library().map(|dir| dir.join("dist/custom-elements.json"))
}

/// The generated module with the machine-specific manifest path masked.
fn generated_text(manifest: &Path) -> Result<String, Box<dyn std::error::Error>> {
    Ok(Elements::new(manifest)
        .generate()?
        .to_string()
        .replace(&manifest.display().to_string(), "<manifest>")
        .trim_end()
        .to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rstest::rstest;
    use sofi_test_common::fixture;

    use crate::ui_kit::{LIBRARY, generated_text, library, manifest};

    #[test]
    fn no_node_modules_exists_above_the_library() {
        let dir = library().unwrap();

        let node_modules_dirs = dir
            .ancestors()
            .map(|ancestor| ancestor.join("node_modules"))
            .filter(|candidate| fixture::exists(candidate).unwrap())
            .collect::<Vec<_>>();

        assert_eq!(node_modules_dirs, Vec::<PathBuf>::new());
    }

    #[test]
    fn maud_generation_holds_every_component() {
        let manifest = manifest().unwrap();
        insta::assert_snapshot!(generated_text(&manifest).unwrap());
    }

    #[rstest]
    #[case::absolute(manifest().unwrap())]
    #[case::climbing_with_dotdot(Path::new(LIBRARY).join("dist/custom-elements.json"))]
    fn maud_resolves_attributes_without_reading_property_only_types(#[case] manifest: PathBuf) {
        let generated = sofi::maud::Elements::new(manifest).generate().unwrap();
        assert!(!generated.diagnostics().any(|d| matches!(d, sofi::Diagnostic::Unresolved { .. })));
    }
}
