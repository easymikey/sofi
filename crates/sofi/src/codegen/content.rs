//! The children/slot content type and the HTML content enum.

use super::{Content, Element, Ident, Setters, Slot, TokenStream, TypeNames, quote};

/// The type of children and slots in element structs, as [`Content`] and the
/// content enum's name resolve it.
pub(super) struct ElementContent {
    pub(super) ty: TokenStream,
    /// Parameter type accepted by `children` and `<slot>_markup` setters.
    pub(super) param: TokenStream,
    /// Statements writing the reference `value` to the formatter `f`.
    pub(super) write: TokenStream,
    /// Converts the setter argument identifier into `ty`.
    pub(super) convert: fn(&Ident) -> TokenStream,
    /// Writes escaped HTML into the destination buffer.
    pub(super) to_html: fn(&Ident, &TokenStream, &TokenStream) -> TokenStream,
    pub(super) comparable: bool,
}

fn convert_into(arg: &Ident) -> TokenStream {
    quote! { #arg.into() }
}

fn html_to_string(arg: &Ident, ty: &TokenStream, buf: &TokenStream) -> TokenStream {
    quote! { let _ = core::fmt::Write::write_fmt(#buf, format_args!("{}", ::core::convert::Into::<#ty>::into(#arg))); }
}

#[cfg(any(feature = "maud", feature = "maud-macro"))]
fn foreign_to_html(arg: &Ident, _ty: &TokenStream, buf: &TokenStream) -> TokenStream {
    quote! { maud::Render::render_to(&#arg, #buf); }
}

/// Resolves slot content and reserves `Html` only when an element needs it.
pub(super) fn element_content(
    content: Content,
    elements: &[Element],
    taken: &mut TypeNames,
) -> (ElementContent, Option<Ident>) {
    match content {
        Content::Html => {
            let html = elements
                .iter()
                .any(|element| !element.slots.is_empty())
                .then(|| taken.fresh("Html"));
            (
                ElementContent {
                    ty: quote! { #html },
                    param: quote! { impl Into<#html> },
                    write: quote! { core::fmt::Display::fmt(value, f)?; },
                    convert: convert_into,
                    to_html: html_to_string,
                    comparable: true,
                },
                html,
            )
        }
        #[cfg(any(feature = "maud", feature = "maud-macro"))]
        Content::Foreign { ty, param, write, convert, equality } => (
            ElementContent {
                ty,
                param,
                write,
                convert,
                to_html: foreign_to_html,
                comparable: equality == crate::backend::Equality::Comparable,
            },
            None,
        ),
    }
}

/// Element content for the non-maud backends: text escaped by default, raw
/// markup only when asked for; with `setters` the marker trait is out of the docs.
pub(super) fn html_enum(
    name: &Ident,
    marker: &Ident,
    structs: &[Ident],
    setters: Setters,
) -> TokenStream {
    let hidden = setters.hidden();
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
        #hidden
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
                let mut iter = parts.into_iter().map(Into::<Self>::into);
                let Some(first) = iter.next() else {
                    return Self::default();
                };
                let Some(second) = iter.next() else {
                    return first;
                };
                let mut out = String::new();
                let _ = core::fmt::Write::write_fmt(&mut out, format_args!("{first}{second}"));
                for part in iter {
                    let _ = core::fmt::Write::write_fmt(&mut out, format_args!("{part}"));
                }
                Self::Raw(out)
            }
        }

        impl<T: Into<#name>, const N: usize> From<[T; N]> for #name {
            fn from(parts: [T; N]) -> Self {
                parts.into_iter().collect()
            }
        }
    }
}

/// The names of the generated enum a named slot holds, of the trait the
/// element structs implement and of the trait a slot setter takes.
pub(super) struct SlotTypes {
    pub(super) slotted: Ident,
    pub(super) element: Ident,
    pub(super) into: Ident,
    pub(super) setters: Setters,
}

/// The names for a file whose elements have named slots.
pub(super) fn slot_types(
    elements: &[Element],
    taken: &mut TypeNames,
    setters: Setters,
) -> Option<SlotTypes> {
    let named = elements
        .iter()
        .any(|element| element.slots.iter().any(|slot| matches!(slot, Slot::Named { .. })));
    named.then(|| SlotTypes {
        slotted: taken.fresh("Slotted"),
        element: taken.fresh("Slottable"),
        into: taken.fresh("IntoSlotted"),
        setters,
    })
}

/// The enum a named slot holds, the trait of the element structs and the trait
/// of what a slot setter takes; with `setters` they are out of the docs.
pub(super) fn slot_items(SlotTypes { slotted, element, into, setters }: &SlotTypes) -> TokenStream {
    let hidden = setters.hidden();
    quote! {
        /// What a named slot holds: a generated element, written with `slot`
        /// on its root tag, or free content inside a `<span>`.
        #hidden
        #[derive(Debug, Clone, PartialEq)]
        pub enum #slotted<C> {
            /// The element's markup, `slot` already on its root tag.
            Element(String),
            /// Free content, written inside `<span slot style="display:contents">`.
            Markup(C),
        }

        /// Implemented by the element structs of this file, which a named slot
        /// takes as itself.
        #hidden
        pub trait #element: core::fmt::Display {
            /// Length of the start tag up to the end of its name, `<` included.
            const OPEN: usize;

            /// Unsets the element's own `slot` attribute, which the slot it is
            /// put in replaces.
            fn clear_slot(&mut self);

            /// The element in the slot `slot`: its markup with `slot` after the
            /// tag name.
            fn in_slot<C>(self, slot: &str) -> #slotted<C>
            where
                Self: Sized,
            {
                #slotted::Element(self.slot_html(slot))
            }

            /// The markup of [`Self::in_slot`].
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

        /// What a named slot setter takes: one generated element, or an array
        /// or a `Vec` of them. Each element carries the slot itself.
        #hidden
        pub trait #into {
            /// The elements in the slot `slot`, in order; `None` when there are
            /// none, which leaves the slot unset.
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

/// The HTML escaper attributes and text content share.
pub(super) fn write_escaped() -> TokenStream {
    quote! {
        fn write_escaped<W: core::fmt::Write + ?Sized>(
            f: &mut W,
            value: &str,
        ) -> core::fmt::Result {
            let mut last = 0;
            for (idx, byte) in value.bytes().enumerate() {
                let escaped = match byte {
                    b'&' => "&amp;",
                    b'"' => "&quot;",
                    b'<' => "&lt;",
                    b'>' => "&gt;",
                    b'\'' => "&#39;",
                    _ => continue,
                };
                f.write_str(value.get(last..idx).unwrap_or_default())?;
                f.write_str(escaped)?;
                last = idx + 1;
            }
            f.write_str(value.get(last..).unwrap_or_default())
        }

        fn write_escaped_display(
            f: &mut core::fmt::Formatter<'_>,
            value: &dyn core::fmt::Display,
        ) -> core::fmt::Result {
            struct EscapeWriter<'a, 'b>(&'a mut core::fmt::Formatter<'b>);
            impl core::fmt::Write for EscapeWriter<'_, '_> {
                fn write_str(&mut self, s: &str) -> core::fmt::Result {
                    write_escaped(self.0, s)
                }
            }
            core::fmt::Write::write_fmt(&mut EscapeWriter(f), format_args!("{value}"))
        }
    }
}
