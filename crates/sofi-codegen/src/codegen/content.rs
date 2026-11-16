//! The children/slot content type and the HTML content enum.

use super::{Content, Element, Equality, Ident, Slot, TokenStream, TypeNames, quote};

/// The type of children and slots in element structs, as [`Content`] and the
/// content enum's name resolve it.
pub(super) struct ElementContent {
    pub(super) ty: TokenStream,
    /// Statements writing the reference `value` to the formatter `f`.
    pub(super) write: TokenStream,
    pub(super) comparable: bool,
}

/// `content` for the elements of a file whose content enum is named `html`
/// (`None` when no element has slots, so nothing uses the type).
pub(super) fn element_content(content: Content, html: Option<&Ident>) -> ElementContent {
    match content {
        Content::Html => ElementContent {
            ty: quote! { #html },
            write: quote! { core::fmt::Display::fmt(value, f)?; },
            comparable: true,
        },
        Content::Foreign { ty, write, equality } => {
            ElementContent { ty, write, comparable: equality == Equality::Comparable }
        }
    }
}

/// The content type name; `None` for a content type of the port's framework,
/// and when no element has slots.
pub(super) fn html_name(
    elements: &[Element],
    content: &Content,
    taken: &mut TypeNames,
) -> Option<Ident> {
    (matches!(content, Content::Html) && elements.iter().any(|element| !element.slots.is_empty()))
        .then(|| taken.fresh("Html"))
}

/// Element content for the non-maud backends: text escaped by default, raw
/// markup only when asked for.
pub(super) fn html_enum(name: &Ident, marker: &Ident, structs: &[Ident]) -> TokenStream {
    let marks = structs.iter().map(|item| quote! { impl #marker for #item {} });
    quote! {
        /// Element or slot content: `Text` is escaped on output, `Raw` is
        /// written as is.
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub enum #name {
            Text(String),
            Raw(String),
        }

        impl Default for #name {
            fn default() -> Self {
                Self::Text(String::new())
            }
        }

        impl From<&str> for #name {
            fn from(text: &str) -> Self {
                Self::Text(text.to_owned())
            }
        }

        impl From<String> for #name {
            fn from(text: String) -> Self {
                Self::Text(text)
            }
        }

        impl core::fmt::Display for #name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                match self {
                    Self::Text(text) => write_escaped(f, text),
                    Self::Raw(html) => f.write_str(html),
                }
            }
        }

        /// Marks the element structs of this file; they convert into raw
        /// content, already escaped by their own `Display`.
        pub trait #marker: core::fmt::Display {}

        #(#marks)*

        impl<T: #marker> From<T> for #name {
            fn from(element: T) -> Self {
                Self::Raw(element.to_string())
            }
        }

        /// Concatenates the parts in order, text escaped and elements raw;
        /// no parts is the default.
        impl<T: Into<#name>> FromIterator<T> for #name {
            fn from_iter<I: IntoIterator<Item = T>>(parts: I) -> Self {
                parts
                    .into_iter()
                    .map(Into::<Self>::into)
                    .reduce(|head, part| Self::Raw(format!("{head}{part}")))
                    .unwrap_or_default()
            }
        }

        impl<T: Into<#name>, const N: usize> From<[T; N]> for #name {
            fn from(parts: [T; N]) -> Self {
                parts.into_iter().collect()
            }
        }
    }
}

/// The names of the generated enum a named slot holds and of the trait the
/// element structs implement.
pub(super) struct SlotTypes {
    pub(super) slotted: Ident,
    pub(super) element: Ident,
}

/// The names for a file whose elements have named slots.
pub(super) fn slot_types(elements: &[Element], taken: &mut TypeNames) -> Option<SlotTypes> {
    let named = elements
        .iter()
        .any(|element| element.slots.iter().any(|slot| matches!(slot, Slot::Named { .. })));
    named.then(|| SlotTypes { slotted: taken.fresh("Slotted"), element: taken.fresh("Slottable") })
}

/// The enum a named slot holds and the trait of the element structs.
pub(super) fn slot_items(SlotTypes { slotted, element }: &SlotTypes) -> TokenStream {
    quote! {
        /// What a named slot holds: a generated element, written with `slot`
        /// on its root tag, or free content inside a `<span>`.
        #[derive(Debug, Clone, PartialEq)]
        pub enum #slotted<C> {
            /// The element's markup, `slot` already on its root tag.
            Element(String),
            /// Free content, written inside `<span slot style="display:contents">`.
            Markup(C),
        }

        /// Implemented by the element structs of this file, which a named slot
        /// takes as itself.
        pub trait #element: core::fmt::Display {
            /// Length of the start tag up to the end of its name, `<` included.
            const OPEN: usize;

            /// The element in the slot `slot`: its markup with `slot` after the
            /// tag name.
            fn in_slot<C>(self, slot: &str) -> #slotted<C>
            where
                Self: Sized,
            {
                let mut html = self.to_string();
                html.insert_str(Self::OPEN, &format!(" slot=\"{slot}\""));
                #slotted::Element(html)
            }
        }
    }
}

/// The HTML escaper attributes and text content share.
pub(super) fn write_escaped() -> TokenStream {
    quote! {
        fn write_escaped(f: &mut core::fmt::Formatter<'_>, value: &str) -> core::fmt::Result {
            for c in value.chars() {
                match c {
                    '&' => f.write_str("&amp;")?,
                    '"' => f.write_str("&quot;")?,
                    '<' => f.write_str("&lt;")?,
                    '>' => f.write_str("&gt;")?,
                    '\'' => f.write_str("&#39;")?,
                    c => core::fmt::Write::write_char(f, c)?,
                }
            }
            Ok(())
        }
    }
}
