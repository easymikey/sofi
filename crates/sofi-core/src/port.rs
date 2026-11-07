//! What a port (a backend that adds framework code to the generated module)
//! builds on: element views, identifiers, [`Emitted`], JSON value writers,
//! markup printers and docs helpers.

use std::collections::BTreeSet;

use proc_macro2::{Ident, TokenStream};

pub use crate::{
    Diagnostic,
    emit::{
        Bodies,
        Names,
        PropertyStorage,
        dioxus_markup,
        docs as doc_attributes,
        expect_deprecated,
        field_base,
        field_ident,
        leptos_markup,
        property_type,
        slot_base,
    },
    ir::{
        Access,
        Attribute,
        Element,
        Kind as TypeKind,
        Member as UnionMember,
        Shape as JsonShape,
        Slot,
    },
};

/// A runtime function core generates once, when some emitted code calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Helper {
    /// `write_json_str`, which JSON writers of strings and maps call.
    WriteJsonStr,
}

/// What a port emits: code, items for the file, the helpers the code calls
/// and the markup bodies it left as placeholders.
#[derive(Debug, Default)]
pub struct Emitted {
    /// The code itself.
    pub tokens: TokenStream,
    /// Items the code needs next to the generated types.
    pub items: Vec<TokenStream>,
    /// Helpers `tokens` and `items` call.
    pub helpers: BTreeSet<Helper>,
    /// The `view!` and `rsx!` bodies behind the placeholders in `tokens`.
    pub bodies: Bodies,
}

impl Emitted {
    /// What both emitted: the code of `self`, then the code of `other`.
    #[must_use]
    pub fn merge(self, other: Self) -> Self {
        Self {
            tokens: [self.tokens, other.tokens].into_iter().collect(),
            items: self.items.into_iter().chain(other.items).collect(),
            helpers: self.helpers.into_iter().chain(other.helpers).collect(),
            bodies: self.bodies.merge(other.bodies),
        }
    }
}

/// Whether an element has the default slot, which becomes its children.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Children {
    /// The element renders what is put between its tags.
    Default,
    /// The element has no default slot.
    Absent,
}

/// An attribute of an element and the field of the element struct it became.
#[derive(Debug)]
#[non_exhaustive]
pub struct FieldCode<'a> {
    /// The field name.
    pub ident: &'a Ident,
    /// The field's Rust type, without `Option`.
    pub ty: &'a TokenStream,
    /// The attribute the field holds.
    pub attribute: &'a Attribute,
}

/// An element and the Rust code core generated for it so far.
#[derive(Debug)]
#[non_exhaustive]
pub struct ElementCode<'a> {
    /// The element in the model.
    pub element: &'a Element,
    /// The name of its struct.
    pub struct_name: &'a Ident,
    /// Its attribute fields, in attribute order.
    pub fields: &'a [FieldCode<'a>],
    /// Whether it has children.
    pub children: Children,
    /// The field names the struct took before its slots and global
    /// attributes: `children`, the names the backend reserves, then the
    /// attributes. Take a port's own prop names from a clone, so they never
    /// rename a slot or a global.
    pub field_names: &'a Names,
}

/// Every element of the module being generated.
#[derive(Debug)]
#[non_exhaustive]
pub struct ModuleCode<'a> {
    /// The elements, in module order.
    pub elements: &'a [ElementCode<'a>],
}

/// The diagnostic for an `element` whose tag is not a token sequence, so the
/// markup of `backend` has to omit it.
#[must_use]
pub fn invalid_markup_tag(
    element: &Element,
    backend: &'static str,
) -> Option<Diagnostic> {
    element
        .tag
        .parse::<TokenStream>()
        .is_err()
        .then(|| Diagnostic::InvalidMarkupTag {
            backend,
            tag: element.tag.clone(),
        })
}

/// Statements appending the reference `value` of `shape` as JSON to the
/// `out: &mut String` in scope. The helpers they call are in the result.
#[must_use]
pub fn json_value_expression(shape: &JsonShape, value: &Ident) -> Emitted {
    let (tokens, writes_str) = crate::emit::json_written(shape, value);
    Emitted {
        tokens,
        helpers: writes_str
            .then_some(Helper::WriteJsonStr)
            .into_iter()
            .collect(),
        ..Emitted::default()
    }
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;

    use super::*;

    fn helpers(shape: &JsonShape) -> BTreeSet<Helper> {
        json_value_expression(shape, &Ident::new("value", Span::call_site())).helpers
    }

    #[test]
    fn strings_and_maps_call_write_json_str() {
        let calls = BTreeSet::from([Helper::WriteJsonStr]);
        assert_eq!(helpers(&JsonShape::String), calls);
        assert_eq!(helpers(&JsonShape::Map(Box::new(JsonShape::Number))), calls);
        assert_eq!(
            helpers(&JsonShape::Array(Box::new(JsonShape::String))),
            calls
        );
    }

    #[test]
    fn numbers_and_booleans_call_no_helper() {
        assert!(helpers(&JsonShape::Number).is_empty());
        assert!(helpers(&JsonShape::Boolean).is_empty());
    }
}
