//! Maud bindings and typed templates.
//!
//! [`Maud`] generates `maud::Render` implementations and `script_tags_markup`.
//!
//! A build script needs `sofi` with the `maud` feature as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi::maud::Errors> {
//!     sofi::maud::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a glob or a rename rule that does not parse fails where it
//! is parsed:
//!
//! ```no_run
//! use sofi::maud::{Elements, Codegen};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*".parse()?])
//!         .except(["x-icon".parse()?])
//!         .rename(["x-*=acme-*".parse()?]);
//!     Ok(Codegen::file("elements.rs", elements).run()?)
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi::maud::{Elements, Errors, Codegen};
//!
//! fn main() -> Result<(), Errors> {
//!     Codegen::from([
//!         Codegen::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Codegen::file("material.rs", Elements::new("vendor/material.json")),
//!     ])
//!     .run()
//! }
//! ```
//!
//! The generated code needs `maud = "0.27"` in `[dependencies]`. The crate
//! includes the file and uses `new()` and one setter per attribute. For example,
//! with a kit that defines `sl-button` and its `danger` variant:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//!
//! fn delete_form() -> maud::Markup {
//!     maud::html! {
//!         form {
//!             (SlButton::new().variant(SlButtonVariant::Danger).children(maud::html! { "Delete" }))
//!         }
//!     }
//! }
//! ```

use std::path::PathBuf;

pub use sofi_codegen::{Maud, TypedMaud};

pub use crate::{Codegen, Errors};

/// The elements of a manifest, generated with [`Maud`].
pub type Elements = crate::Elements<Maud>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`TypedMaud`], and prints the cargo lines.
///
/// Use [`Elements`] instead to include the same manifest more than once in a crate
/// without exporting duplicate schema macros.
///
/// # Examples
///
/// ```no_run
/// # fn main() -> Result<(), sofi::maud::Errors> {
/// sofi::maud::build("vendor/custom-elements.json")?;
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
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
