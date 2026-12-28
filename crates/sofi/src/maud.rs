//! Generates Maud bindings (`maud::Render` and `script_tags_markup`) and typed template schemas.
//!
//! ```no_run
//! fn main() -> Result<(), sofi::maud::Errors> {
//!     sofi::maud::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
// The typed-maud consumer runs this example with its generated OUT_DIR.
#![doc = concat!("```text\n", include_str!("maud_delete_form.rs"), "```")]

use std::path::PathBuf;

pub use sofi_codegen::{Maud, TypedMaud};

pub use crate::{Codegen, Errors};

/// The elements of a manifest, generated with [`Maud`].
pub type Elements = crate::Elements<Maud>;

/// Writes `$OUT_DIR/elements.rs` from `manifest` with [`TypedMaud`] and prints Cargo watch directives.
///
/// Use [`Elements`] instead to include the same manifest multiple times without duplicate schema macros.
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
    crate::Elements::<TypedMaud>::build(manifest)
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "tooling")]
    #[test]
    fn bundle_head_markup_emits_modulepreload_and_fouc_css() {
        let generated = crate::Elements::<crate::maud::Maud>::from_manifest_json(
            r#"{"modules":[{"path":"kit.js","declarations":[
                {"name":"XButton","customElement":true,"tagName":"x-button"},
                {"name":"XDotV1","customElement":true,"tagName":"x.dot-v1"}
            ]}]}"#,
        )
        .bundle_url(Some("/assets/bundle.abc.js".to_owned()))
        .generate()
        .unwrap()
        .to_string();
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
