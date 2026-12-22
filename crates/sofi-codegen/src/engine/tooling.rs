//! Queries for consumers that need to predict names and types without emitting a module.

use sofi_types::{codegen::Loader, element::TagName};

use crate::{
    backend::Backend,
    engine::{self, global_attributes, ident, plan},
    ir::{Element, JsPropertyType},
};

/// Predicts the builder names used by emission before a usage filter prunes the elements.
///
/// Provide the same loader, tag prefix and metadata setting as the final generation.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Html, engine::tooling::builder_names};
/// use sofi_types::codegen::Loader;
/// let names = builder_names(&Html, &[], (Loader::ImportMap, Some("x-"), false));
/// assert!(names.is_empty());
/// ```
#[must_use]
pub fn builder_names(
    backend: &impl Backend,
    elements: &[Element],
    (loader, strip_prefix, meta): (Loader, Option<&str>, bool),
) -> Vec<String> {
    plan::builder_names(elements, backend, (loader == Loader::ImportMap, strip_prefix, meta))
}

/// Computes the base registration variant for a manifest tag before collision numbering.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::tooling::variant_base;
/// assert_eq!(variant_base(&"x-panel".parse()?), "XPanel");
/// # Ok::<(), sofi_types::element::InvalidTagName>(())
/// ```
#[must_use]
pub fn variant_base(tag: &TagName) -> String {
    ident::pascal(tag.as_str())
}

/// Returns the emitted Rust type spelling for a JavaScript setter.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{engine::tooling::property_type, ir::JsPropertyType};
/// assert_eq!(property_type(&JsPropertyType::Untyped), "wasm_bindgen::JsValue");
/// ```
#[must_use]
pub fn property_type(ty: &JsPropertyType) -> String {
    engine::property_type(ty).0.to_string().replace(" :: ", "::")
}

/// Checks whether an SSR builder accepts `name` as a literal global attribute.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::tooling::has_global_attribute;
/// assert!(has_global_attribute("title"));
/// ```
#[must_use]
pub fn has_global_attribute(name: &str) -> bool {
    global_attributes::contains(name)
}
