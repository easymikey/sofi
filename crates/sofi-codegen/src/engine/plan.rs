//! Reserves module type names before attribute and event types are discovered.

use crate::engine::{
    Diagnostic, Element, ElementContent, Erased, Ident, Interop, Names, PreparedModule, Scripts,
    Setters, SlotTypes, TypeNames,
    content::{element_content, slot_types},
    css::{StyleTypes, style_types},
    element::struct_names,
};

const PRELUDE_TYPES: &[&str] = &[
    "String",
    "Option",
    "Some",
    "None",
    "Vec",
    "Default",
    "Box",
    "Result",
    "Ok",
    "Err",
    "Copy",
    "Clone",
    "Debug",
    "PartialEq",
    "Eq",
];

impl Default for TypeNames {
    fn default() -> Self {
        Self(Names::taking(PRELUDE_TYPES.iter().copied()))
    }
}

/// Excludes the prelude when importing parent types into a component module.
#[cfg(any(feature = "leptos", feature = "dioxus"))]
pub(in crate::engine) fn parent_types(taken: &TypeNames) -> std::collections::BTreeSet<&str> {
    taken.0.taken.keys().map(String::as_str).filter(|name| !PRELUDE_TYPES.contains(name)).collect()
}

/// The prefix of the reservation order shared by `--used` and emission.
pub(in crate::engine) struct BuilderNames {
    pub(in crate::engine) property: Option<Ident>,
    pub(in crate::engine) event: Option<Ident>,
    pub(in crate::engine) tag: Option<Ident>,
    pub(in crate::engine) style_types: StyleTypes,
    pub(in crate::engine) structs: Vec<Ident>,
    pub(in crate::engine) diagnostics: Vec<Diagnostic>,
}

fn reserve_builders(
    elements: &[Element],
    backend: &dyn Erased,
    (imports, strip_prefix, meta): (bool, Option<&str>, bool),
) -> (BuilderNames, TypeNames) {
    let mut taken = TypeNames::default();
    let meta = meta || backend.setters() == Setters::Omitted;
    let property = (meta && elements.iter().any(|el| !el.properties.is_empty()))
        .then(|| taken.fresh("Property"));
    let event =
        (meta && elements.iter().any(|el| !el.events.is_empty())).then(|| taken.fresh("Event"));
    let tag = (imports && backend.scripts() == Scripts::Included).then(|| taken.fresh("Tag"));
    let style_types = style_types(elements, &mut taken, meta);
    let (structs, diagnostics) = struct_names(elements, backend, &mut taken, strip_prefix);
    (BuilderNames { property, event, tag, style_types, structs, diagnostics }, taken)
}

#[cfg(feature = "tooling")]
pub(in crate::engine) fn element_struct_names(
    elements: &[Element],
    backend: &dyn Erased,
    settings: (bool, Option<&str>, bool),
) -> Vec<String> {
    let (builders, _) = reserve_builders(elements, backend, settings);
    builders.structs.into_iter().map(|id| id.to_string()).collect()
}

pub(in crate::engine) struct ModuleNames {
    pub(in crate::engine) builders: BuilderNames,
    pub(in crate::engine) refs: Vec<Option<Ident>>,
    pub(in crate::engine) content: ElementContent,
    pub(in crate::engine) html: Option<Ident>,
    pub(in crate::engine) slotted: Option<SlotTypes>,
    pub(in crate::engine) setters: Option<SetterNames>,
    pub(in crate::engine) event_enums: Vec<Option<Ident>>,
}

impl ModuleNames {
    /// Returns the plan and the same namespace for types discovered during emission.
    pub(in crate::engine) fn plan(
        input: &PreparedModule<'_>,
        backend: &dyn Erased,
    ) -> (Self, TypeNames) {
        let elements = input.elements;
        let settings = (input.imports.is_some(), input.strip_prefix, input.meta);
        let (builders, mut taken) = reserve_builders(elements, backend, settings);
        let client = backend.interop() == Interop::ClientReaders;
        let refs = builders
            .structs
            .iter()
            .map(|name| client.then(|| taken.fresh(&format!("{name}Ref"))))
            .collect();
        let (content, html) = element_content(backend.content(), elements, &mut taken);
        let slotted = slot_types(elements, &mut taken, backend.setters());
        let setters =
            (backend.setters() == Setters::Included && !elements.is_empty()).then(|| SetterNames {
                buf: taken.fresh("ElementBuf"),
                opt_str: taken.fresh("OptStr"),
                opt_num: elements.iter().any(has_number_attr).then(|| taken.fresh("OptNum")),
            });
        let event_enums = elements
            .iter()
            .zip(&builders.structs)
            .map(|(el, name)| (!el.events.is_empty()).then(|| taken.fresh(&format!("{name}Event"))))
            .collect();
        (Self { builders, refs, content, html, slotted, setters, event_enums }, taken)
    }
}

pub(in crate::engine) struct SetterNames {
    pub(in crate::engine) buf: Ident,
    pub(in crate::engine) opt_str: Ident,
    pub(in crate::engine) opt_num: Option<Ident>,
}

fn has_number_attr(element: &Element) -> bool {
    element
        .attributes
        .iter()
        .any(|attr| matches!(attr.ty.kind.markup_format(), crate::ir::AttributeFormat::Number))
}
