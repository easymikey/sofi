//! Reserves module type names before attribute and event types are discovered.

use proc_macro2::Ident;
use sofi_types::codegen::Diagnostic;

use crate::{
    engine::{
        PreparedModule,
        content::{self, SlotTypes},
        element,
        ident::TypeNames,
    },
    ir::{AttributeFormat, Element},
};

/// The prefix of the reservation order shared by `--used` and emission.
pub(in crate::engine) struct BuilderNames {
    pub(in crate::engine) structs: Vec<Ident>,
    pub(in crate::engine) diagnostics: Vec<Diagnostic>,
}

fn reserve_builders(elements: &[Element], strip_prefix: Option<&str>) -> (BuilderNames, TypeNames) {
    let mut taken = TypeNames::default();
    let (structs, diagnostics) = element::struct_names(elements, &mut taken, strip_prefix);
    (BuilderNames { structs, diagnostics }, taken)
}

#[cfg(feature = "tooling")]
pub(in crate::engine) fn builder_names(
    elements: &[Element],
    settings: Option<&str>,
) -> Vec<String> {
    let (builders, _) = reserve_builders(elements, settings);
    builders.structs.into_iter().map(|id| id.to_string()).collect()
}

pub(in crate::engine) struct ModuleNames {
    pub(in crate::engine) builders: BuilderNames,
    pub(in crate::engine) slotted: Option<SlotTypes>,
    pub(in crate::engine) setters: Option<SetterNames>,
    pub(in crate::engine) event_enums: Vec<Option<Ident>>,
}

impl ModuleNames {
    /// Returns the plan and the same namespace for types discovered during emission.
    pub(in crate::engine) fn plan(input: &PreparedModule<'_>) -> (Self, TypeNames) {
        let elements = input.elements;
        let settings = input.strip_prefix;
        let (builders, mut taken) = reserve_builders(elements, settings);
        let slotted = content::slot_types(elements, &mut taken);
        let setters = (!elements.is_empty()).then(|| SetterNames {
            buf: taken.fresh("ElementBuf"),
            opt_str: taken.fresh("OptStr"),
            opt_num: elements.iter().any(has_number_attr).then(|| taken.fresh("OptNum")),
        });
        let event_enums = elements
            .iter()
            .zip(&builders.structs)
            .map(|(el, name)| (!el.events.is_empty()).then(|| taken.fresh(&format!("{name}Event"))))
            .collect();
        (Self { builders, slotted, setters, event_enums }, taken)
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
        .any(|attr| matches!(attr.ty.kind.markup_format(), AttributeFormat::Number))
}
