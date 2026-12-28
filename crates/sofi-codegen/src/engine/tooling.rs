//! Queries for consumers that need to predict names and types without emitting a module.

use sofi_types::{codegen::Loader, element::TagName};

use crate::{
    backend::{AnyBackend, Backend},
    engine::{self, Generated, PreparedModule, global_attributes, ident, plan, scripts},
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
    plan::builder_names(
        elements,
        AnyBackend::of(backend),
        (loader == Loader::ImportMap, strip_prefix, meta),
    )
}

/// Allocates registration variants in manifest order, after explicit filters but before usage pruning.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::tooling::variant_names;
/// let tags = ["x_card-panel".parse()?, "x-card-panel".parse()?];
/// assert_eq!(variant_names(&tags).collect::<Vec<_>>(), ["XCardPanel", "XCardPanel2"]);
/// # Ok::<(), sofi_types::element::InvalidTagName>(())
/// ```
pub fn variant_names(tags: &[TagName]) -> impl Iterator<Item = String> {
    let mut taken = ident::Names::default();
    tags.iter().map(move |tag| scripts::allocate(&mut taken, tag))
}

/// Emits a pruned module retaining the registration variants of the original selection.
/// Pass the same ordered manifest tags as for [`variant_names`], excluding dependency-only tags.
///
/// # Errors
///
/// Returns the same errors as [`PreparedModule::emit`].
///
/// # Examples
///
/// ```
/// use sofi_codegen::{Html, engine::{PreparedModule, tooling::emit_pruned}};
/// let module = PreparedModule::new("kit.json", &[]);
/// let output = emit_pruned(&module, &Html, &[])?;
/// # Ok::<(), sofi_types::codegen::Error>(())
/// ```
pub fn emit_pruned(
    module: &PreparedModule<'_>,
    backend: &impl Backend,
    tags: &[TagName],
) -> Result<Generated, sofi_types::codegen::Error> {
    engine::emit(module, AnyBackend::of(backend), tags)
        .map_err(|error| error.in_manifest(module.source))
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

/// Returns the Rust type spelling used to compare JavaScript properties.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{engine::tooling::property_type, ir::JsPropertyType};
/// assert_eq!(property_type(&JsPropertyType::Untyped), "wasm_bindgen::JsValue");
/// ```
#[must_use]
pub fn property_type(ty: &JsPropertyType) -> String {
    engine::property_type(ty).0.to_owned()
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
