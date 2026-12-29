//! Queries for consumers that need to predict names and types without emitting a module.

use sofi_types::element::TagName;

use crate::{
    MaudVersion,
    engine::{self, Generated, PreparedModule, global_attributes, ident, plan},
    ir::{Element, HostKind, JsPropertyType, ValueKind},
};

/// Predicts the builder names used by emission before a usage filter prunes the elements.
///
/// Provide the same tag prefix as the final generation.
///
/// # Examples
///
/// ```
/// use sofi_codegen::engine::tooling::builder_names;
/// let names = builder_names(&[], Some("x-"));
/// assert!(names.is_empty());
/// ```
#[must_use]
pub fn builder_names(elements: &[Element], settings: Option<&str>) -> Vec<String> {
    plan::builder_names(elements, settings)
}

/// Allocates catalog variants in manifest order, after explicit filters but before usage pruning.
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
    tags.iter().map(move |tag| taken.fresh(&variant_base(tag)))
}

/// Emits a pruned module retaining the catalog variants of the original selection.
/// Pass the same ordered manifest tags as for [`variant_names`], excluding dependency-only tags.
///
/// # Examples
///
/// ```
/// use sofi_codegen::{MaudVersion, engine::{PreparedModule, tooling::emit_pruned}};
/// let module = PreparedModule::new("kit.json", &[]);
/// let output = emit_pruned(&module, MaudVersion::compiled(), &[]);
/// ```
#[must_use]
pub fn emit_pruned(
    module: &PreparedModule<'_>,
    version: MaudVersion,
    tags: &[TagName],
) -> Generated {
    engine::emit(module, version, tags)
}

/// Computes the base catalog variant for a manifest tag before collision numbering.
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
/// assert_eq!(property_type(&JsPropertyType::Untyped), "JsValue");
/// ```
#[must_use]
pub fn property_type(ty: &JsPropertyType) -> String {
    let host_type = |kind| match kind {
        HostKind::Element => "Element",
        HostKind::Date => "Date",
        HostKind::Function => "Function",
        HostKind::Opaque => "JsValue",
    };
    let value_type = |kind: &ValueKind| match kind {
        ValueKind::String => "String",
        ValueKind::Number => "f64",
        ValueKind::Boolean => "bool",
        ValueKind::JsOnly(host) => host_type(host.kind),
        ValueKind::Union(_)
        | ValueKind::Alias { .. }
        | ValueKind::Json(_)
        | ValueKind::Unknown(_) => "JsValue",
    };
    match ty {
        JsPropertyType::Modelled(value) => value_type(&value.kind),
        JsPropertyType::OnlyNullish { fallback: Some(value), .. } => value_type(&value.kind),
        JsPropertyType::JsOnly { host, .. } => host_type(host.kind),
        JsPropertyType::OnlyNullish { fallback: None, .. }
        | JsPropertyType::Unmodelled { .. }
        | JsPropertyType::Untyped => "JsValue",
    }
    .to_owned()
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
