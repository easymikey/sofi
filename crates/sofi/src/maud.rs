//! Generates Maud bindings (`Render` (0.27) or `ToHtml` (0.28)) and typed template schemas.
//!
//! Enable `codegen` or `maud` on the `sofi` build dependency. The generated
//! code uses `maud` in the consuming crate's dependencies.
//!
//! ```no_run
//! fn main() -> Result<(), sofi::maud::Errors> {
//!     sofi::maud::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! ```ignore
//! sofi::slay!();
//! use slay::*;
//!
//! fn delete_form() -> Html {
//!     html! {
//!         form {
//!             sl-button variant="danger" { "Delete" }
//!         }
//!     }
//! }
//! ```

use std::path::PathBuf;

pub use crate::{Codegen, Elements, Errors};

/// Writes Maud builders and a typed schema to `$OUT_DIR/elements.rs` and prints Cargo watches.
///
/// Use [`Codegen::file`] to generate multiple modules from the same manifest.
///
/// # Errors
///
/// Returns [`Errors`] if reading, generating, or writing fails.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::maud::Errors> {
/// sofi::maud::build("vendor/custom-elements.json")
/// # }
/// ```
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Elements::build_path(manifest.into())
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "build")]
    #[test]
    fn head_emits_modulepreload_and_fouc_css() {
        let generated = crate::Elements::from_manifest_json(
            r#"{"modules":[{"path":"kit.js","declarations":[
                {"name":"XButton","customElement":true,"tagName":"x-button"},
                {"name":"XDotV1","customElement":true,"tagName":"x.dot-v1"}
            ]}]}"#,
        )
        .bundle_url(Some("/assets/bundle.abc.js".to_owned()))
        .generate()
        .unwrap()
        .to_string();
        assert!(generated.contains("pub const fn head ()"), "{generated}");
        assert!(
            generated.contains(r#"link rel=\"modulepreload\" href=\"/assets/bundle.abc.js\""#),
            "{generated}"
        );
        assert!(
            generated.contains("x-button:is(:not(:defined),[defer-hydration]){visibility:hidden}"),
            "{generated}"
        );
        assert!(
            generated
                .contains(r"x\\.dot-v1:is(:not(:defined),[defer-hydration]){visibility:hidden}"),
            "{generated}"
        );
        assert!(
            generated.contains(r#"script type=\"module\" src=\"/assets/bundle.abc.js\""#),
            "{generated}"
        );
        assert!(generated.contains("customElements.whenDefined"), "{generated}");
        assert!(generated.contains("setTimeout(d,120)"), "{generated}");
        assert!(generated.contains("data-sofi-ready"), "{generated}");
    }
}
