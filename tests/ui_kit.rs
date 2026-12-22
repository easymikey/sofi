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
    #[cfg(feature = "leptos")]
    use std::path::Path;
    use std::path::PathBuf;

    use rstest::rstest;
    use sofi_test_common::fixture;

    #[cfg(feature = "leptos")]
    use crate::ui_kit::{LIBRARY, unresolved};
    use crate::ui_kit::{generated_text, library, manifest};

    #[test]
    fn no_node_modules_exists_above_the_library() {
        // given the library directory
        let dir = library().unwrap();

        // when every directory above it is searched
        let node_modules_dirs = dir
            .ancestors()
            .map(|ancestor| ancestor.join("node_modules"))
            .filter(|candidate| fixture::exists(candidate).unwrap())
            .collect::<Vec<_>>();

        // then none holds a node_modules
        assert_eq!(node_modules_dirs, Vec::<PathBuf>::new());
    }

    #[test]
    fn html_generation_holds_every_component() {
        let manifest = manifest().unwrap();
        insta::assert_snapshot!(generated_text(&manifest).unwrap());
    }

    #[rstest]
    #[case::badge("pub struct UiBadge(")]
    #[case::button("pub struct UiButton(")]
    #[case::card("pub struct UiCard(")]
    #[case::list("pub struct UiList(")]
    #[case::own_package_type_enum("pub enum Size {")]
    #[case::own_package_type_use("pub fn size(self, size: impl Into<Option<Size>>) -> Self")]
    #[case::library_interface_struct("pub struct PressDetail {")]
    #[case::library_interface_detail("/// Detail: [`PressDetail`].")]
    fn the_generated_html_holds(#[case] needle: &str) {
        let text = generated_text(&manifest().unwrap()).unwrap();
        assert!(text.contains(needle), "{needle}");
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
}
