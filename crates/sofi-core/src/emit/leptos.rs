//! The leptos backend: a `components` module with one `#[component]` per
//! element, wrapping the custom element for client-side rendering. Named
//! slots are `ViewFn` props, so a closure can be passed.
//!
//! Attributes and properties are `Option<Signal<T>>` props: `into` takes a
//! plain value, a signal or a memo, and `None` leaves the element's own
//! default. JS-only property types are `!Send`, so their signals use
//! `LocalStorage`.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use super::{Json, Names, docs, field_base, field_ident};
use crate::ir::{Access, Element, Kind, Member, Slot};

/// The crates the generated file needs, for its header.
pub(super) const NOTE: &str = " Needs the `leptos` (0.8, `csr`), `wasm-bindgen`, \
                                `js-sys` and `web-sys` (features `CustomEvent`, \
                                `Element`) crates. Event details \
                                read themselves: `SomeDetail::from_event(&event)`.";

/// `pub mod components` with a component per element; `types` are the Rust
/// types of each element's attribute fields, without `Option`.
pub(super) fn components(
    elements: &[Element],
    structs: &[Ident],
    types: &[Vec<TokenStream>],
    json: &mut Json,
) -> TokenStream {
    let items = elements
        .iter()
        .zip(structs)
        .zip(types)
        .map(|((element, name), types)| component(element, name, types, json));
    let items: Vec<TokenStream> = items.collect();
    quote! {
        /// Leptos components wrapping the elements, for client-side rendering.
        pub mod components {
            #[allow(unused_imports, clippy::wildcard_imports, reason = "generated types are reused as is, when an element has any")]
            use super::*;

            #(#items)*
        }
    }
}

/// Names of `element` that [`component`] skips because [`markup_name`]
/// rejects them.
pub(super) fn skipped_names(element: &Element) -> impl Iterator<Item = &str> {
    let attributes = element
        .attributes
        .iter()
        .map(|attribute| attribute.name.as_str())
        .filter(|name| !markup_name(name, '-'));
    let properties = element
        .properties
        .iter()
        .filter(|property| property.access == Access::ReadWrite)
        .map(|property| property.name.as_str())
        .filter(|name| !markup_name(name, '_'));
    let events = element
        .events
        .iter()
        .map(|event| event.name.as_str())
        .filter(|name| !markup_name(name, '-'));
    attributes.chain(properties).chain(events)
}

/// Whether `name` can follow `attr:`, `prop:` or `on:` in `view!`.
fn markup_name(name: &str, extra: char) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == extra)
}

fn component(
    element: &Element,
    name: &Ident,
    types: &[TokenStream],
    json: &mut Json,
) -> TokenStream {
    let mut taken = Names::default();
    let has_children = element
        .slots
        .iter()
        .any(|slot| matches!(slot, Slot::Default));
    if has_children {
        taken.fresh("children");
    }
    let mut props = Vec::new();
    let mut markup = Vec::new();
    for (attribute, ty) in element.attributes.iter().zip(types) {
        if !markup_name(&attribute.name, '-') {
            continue;
        }
        let prop = field_ident(&taken.fresh(&field_base(&attribute.name)));
        let doc = docs(attribute.description.as_deref());
        props.push(quote! {
            #doc
            #[prop(optional, into)]
            #prop: Option<leptos::prelude::Signal<#ty>>,
        });
        let value = attribute_value(&attribute.ty.kind, json);
        let key = key("attr", &attribute.name);
        markup.push((
            key,
            quote! { move || #prop.map(|signal| { let value = signal.get(); #value }) },
        ));
    }
    properties(element, &mut taken, &mut props, &mut markup);
    let mut slots = Vec::new();
    if has_children {
        props.push(quote! {
            /// The default slot.
            #[prop(optional)]
            children: Option<leptos::prelude::Children>,
        });
        slots.push("{children.map(|children| children())}".to_owned());
    }
    for slot in &element.slots {
        let Slot::Named {
            name: slot,
            description,
        } = slot
        else {
            continue;
        };
        let prop = field_ident(&taken.fresh(&super::slot_base(&taken, slot)));
        let doc = docs(description.as_deref());
        let note = format!(" Rendered into slot=\"{slot}\".");
        props.push(quote! {
            #doc
            #[doc = #note]
            #[prop(optional, into)]
            #prop: Option<leptos::prelude::ViewFn>,
        });
        slots.push(format!(
            "{{{prop}.map(|content| view! {{\n    <span slot={slot:?} \
             style=\"display:contents\">{{content.run()}}</span>\n}})}}"
        ));
    }
    events(element, &mut taken, &mut props, &mut markup);
    let doc = docs(element.description.as_deref());
    let body = json
        .bodies
        .add(super::markup::leptos(&element.tag, &markup, &slots));
    quote! {
        #doc
        #[leptos::component]
        pub fn #name(#(#props)*) -> impl leptos::prelude::IntoView {
            use leptos::prelude::*;
            view! { #body }
        }
    }
}

/// Props and markup for the read-write JS properties of `element`.
fn properties(
    element: &Element,
    taken: &mut Names,
    props: &mut Vec<TokenStream>,
    markup: &mut Vec<(String, TokenStream)>,
) {
    for property in &element.properties {
        if property.access != Access::ReadWrite || !markup_name(&property.name, '_') {
            continue;
        }
        let prop = field_ident(&taken.fresh(&field_base(&property.name)));
        let (ty, storage) = property_type(&property.kind);
        let value = if ty.to_string() == "wasm_bindgen :: JsValue" {
            quote! { signal.get() }
        } else {
            quote! { wasm_bindgen::JsValue::from(signal.get()) }
        };
        let note = format!(" Sets the JS property `{}`.", property.name);
        props.push(quote! {
            #[doc = #note]
            #[prop(optional, into)]
            #prop: Option<leptos::prelude::Signal<#ty #storage>>,
        });
        let key = key("prop", &property.name);
        markup.push((key, quote! { move || #prop.map(|signal| #value) }));
    }
}

/// Callback props and listeners for the events of `element`.
fn events(
    element: &Element,
    taken: &mut Names,
    props: &mut Vec<TokenStream>,
    markup: &mut Vec<(String, TokenStream)>,
) {
    for event in &element.events {
        if !markup_name(&event.name, '-') {
            continue;
        }
        let prop =
            field_ident(&taken.fresh(&format!("on_{}", field_base(&event.name))));
        let note = format!(" Called on `{}`.", event.name);
        props.push(quote! {
            #[doc = #note]
            #[prop(optional, into)]
            #prop: Option<leptos::prelude::Callback<web_sys::CustomEvent>>,
        });
        let key = key("on", &event.name);
        markup.push((
            key,
            quote! {
                move |event: web_sys::Event| {
                    if let Some(callback) = #prop {
                        callback.run(wasm_bindgen::JsCast::unchecked_into(event));
                    }
                }
            },
        ));
    }
}

/// The expression turning `value: T` into `Option<String>`, `None` for an
/// absent boolean attribute.
fn attribute_value(kind: &Kind, json: &mut Json) -> TokenStream {
    match kind {
        Kind::Boolean => quote! { value.then(String::new) },
        Kind::String | Kind::Host(_) | Kind::Unknown(_) => quote! { Some(value) },
        Kind::Number => quote! { Some(js_number(value)) },
        Kind::Json(shape) => {
            let write = json.write(shape, &format_ident!("value"));
            quote! { let value = &value; let out = &mut String::new(); #write Some(out.clone()) }
        }
        Kind::Union(members) | Kind::Named { members, .. }
            if members.iter().any(|member| {
                matches!(member, Member::String | Member::Number | Member::Boolean)
            }) =>
        {
            quote! { Some(value.to_string()) }
        }
        Kind::Union(_) | Kind::Named { .. } => {
            quote! { Some(value.as_str().to_owned()) }
        }
    }
}

/// The Rust type of a property and the signal storage it needs.
pub(super) fn property_type(kind: &Kind) -> (TokenStream, Option<TokenStream>) {
    let local = Some(quote! { , leptos::prelude::LocalStorage });
    match kind {
        Kind::String => (quote! { String }, None),
        Kind::Number => (quote! { f64 }, None),
        Kind::Boolean => (quote! { bool }, None),
        Kind::Host(text) => {
            let text = text.replace(" | undefined", "").replace(" | null", "");
            let ty = match text.trim() {
                "Element" => quote! { web_sys::Element },
                "Date" => quote! { js_sys::Date },
                text if text == "Function" || text.contains("=>") => {
                    quote! { js_sys::Function }
                }
                _ => quote! { wasm_bindgen::JsValue },
            };
            (ty, local)
        }
        Kind::Union(_) | Kind::Named { .. } | Kind::Json(_) | Kind::Unknown(_) => {
            (quote! { wasm_bindgen::JsValue }, local)
        }
    }
}

/// `prefix:name` as `view!` reads it; `name` passed [`markup_name`].
fn key(prefix: &str, name: &str) -> String {
    format!("{prefix}:{name}")
}
