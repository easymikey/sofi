use std::path::{Path, PathBuf};

use sofi::html::Elements;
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

/// The `Unresolved` diagnostics of the library read from `manifest`, for a
/// backend that reads properties.
#[cfg(feature = "leptos")]
fn unresolved(manifest: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    Ok(sofi::leptos::Elements::new(manifest)
        .generate()?
        .diagnostics()
        .filter(|diagnostic| matches!(diagnostic, sofi::Diagnostic::Unresolved { .. }))
        .map(ToString::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rstest::rstest;
    use sofi_test_common::fixture;

    #[cfg(feature = "leptos")]
    use crate::ui_kit::unresolved;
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
    fn html_generation_holds_every_component() {
        let manifest = manifest().unwrap();
        insta::assert_snapshot!(generated_text(&manifest).unwrap());
    }

    #[cfg(feature = "leptos")]
    #[rstest]
    #[case::absolute(manifest().unwrap())]
    #[case::climbing_with_dotdot(Path::new(LIBRARY).join("dist/custom-elements.json"))]
    fn only_the_lit_typed_header_stays_unknown(#[case] manifest: PathBuf) {
        assert_eq!(
            unresolved(&manifest).unwrap(),
            ["<ui-card> property header: type \"TemplateResult\" is not modelled"]
        );
    }

    #[rstest]
    #[case::absolute(manifest().unwrap())]
    #[case::climbing_with_dotdot(Path::new(LIBRARY).join("dist/custom-elements.json"))]
    fn html_resolves_attributes_without_reading_property_only_types(#[case] manifest: PathBuf) {
        let generated = sofi::html::Elements::new(manifest).generate().unwrap();
        assert!(!generated.diagnostics().any(|d| matches!(d, sofi::Diagnostic::Unresolved { .. })));
    }
}
