//! Named slot support for generated Maud builders.

use proc_macro2::{Ident, TokenStream};
use quote::quote;

use crate::{
    engine::ident::TypeNames,
    ir::{Element, Slot},
};

/// The names of the generated enum a named slot holds, of the trait the
/// element structs implement and of the trait a slot setter takes.
pub(in crate::engine) struct SlotTypes {
    pub(in crate::engine) slotted: Ident,
    pub(in crate::engine) element: Ident,
    pub(in crate::engine) into: Ident,
}

/// The names for a file whose elements have named slots.
pub(in crate::engine) fn slot_types(
    elements: &[Element],
    taken: &mut TypeNames,
) -> Option<SlotTypes> {
    let named = elements
        .iter()
        .any(|element| element.slots.iter().any(|slot| matches!(slot, Slot::Named { .. })));
    named.then(|| SlotTypes {
        slotted: taken.fresh("Slotted"),
        element: taken.fresh("Slottable"),
        into: taken.fresh("IntoSlotted"),
    })
}

/// The enum a named slot holds, the trait of the element structs and the trait
/// of what a slot setter takes.
pub(in crate::engine) fn slot_items(
    SlotTypes { slotted, element, into }: &SlotTypes,
) -> TokenStream {
    quote! {
        #[doc = " What a named slot holds: a generated element, written with `slot`"]
        #[doc = " on its root tag, or free content inside a `<span>`."]
        #[doc(hidden)]
        #[derive(Debug, Clone, PartialEq)]
        #[allow(dead_code)]
        pub enum #slotted<C> {
            #[doc = " The element's markup, `slot` already on its root tag."]
            Element(String),
            #[doc = " Free content, written inside `<span slot style=\"display:contents\">`."]
            Markup(C),
        }

        #[doc = " Implemented by the element structs of this file, which a named slot"]
        #[doc = " takes as itself."]
        #[doc(hidden)]
        #[allow(dead_code)]
        pub trait #element: core::fmt::Display {
            #[doc = " Length of the start tag up to the end of its name, `<` included."]
            const OPEN: usize;

            #[doc = " Unsets the element's own `slot` attribute, which the slot it is"]
            #[doc = " put in replaces."]
            fn clear_slot(&mut self);

            #[doc = " The element in the slot `slot`: its markup with `slot` after the"]
            #[doc = " tag name."]
            fn in_slot<C>(self, slot: &str) -> #slotted<C>
            where
                Self: Sized,
            {
                #slotted::Element(self.slot_html(slot))
            }

            #[doc = " The markup of [`Self::in_slot`]."]
            fn slot_html(mut self, slot: &str) -> String
            where
                Self: Sized,
            {
                self.clear_slot();
                let mut html = self.to_string();
                let mut attribute = String::from(" slot=\"");
                let _ = write_escaped(&mut attribute, slot);
                let _ = core::fmt::Write::write_char(&mut attribute, '"');
                html.insert_str(Self::OPEN, &attribute);
                html
            }
        }

        #[doc = " What a named slot setter takes: one generated element, or an array"]
        #[doc = " or a `Vec` of them. Each element carries the slot itself."]
        #[doc(hidden)]
        #[allow(dead_code)]
        pub trait #into {
            #[doc = " The elements in the slot `slot`, in order; `None` when there are"]
            #[doc = " none, which leaves the slot unset."]
            fn into_slotted<C>(self, slot: &str) -> Option<#slotted<C>>;
        }

        impl<E: #element> #into for E {
            fn into_slotted<C>(self, slot: &str) -> Option<#slotted<C>> {
                Some(self.in_slot(slot))
            }
        }

        impl<E: #element, const N: usize> #into for [E; N] {
            fn into_slotted<C>(self, slot: &str) -> Option<#slotted<C>> {
                (N > 0).then(|| {
                    #slotted::Element(self.into_iter().map(|element| element.slot_html(slot)).collect())
                })
            }
        }

        impl<E: #element> #into for Vec<E> {
            fn into_slotted<C>(self, slot: &str) -> Option<#slotted<C>> {
                (!self.is_empty()).then(|| {
                    #slotted::Element(self.into_iter().map(|element| element.slot_html(slot)).collect())
                })
            }
        }
    }
}
