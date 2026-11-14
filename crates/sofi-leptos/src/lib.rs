//! The leptos backend of sofi: [`Leptos`] adds a `components` module with
//! one `#[component]` per element, wrapping the custom element for client-side
//! rendering. Named slots are `ViewFn` props, so a closure can be passed.
//!
//! Attributes and properties are `Option<Signal<T>>` props: `into` takes a
//! plain value, a signal or a memo, and `None` leaves the element's own
//! default. JS-only property types are `!Send`, so their signals use
//! `LocalStorage`.
//!
//! A build script needs only `sofi-leptos` as a build-dependency:
//!
//! ```no_run
//! // build.rs: one file, every element
//! fn main() -> Result<(), sofi_leptos::Errors> {
//!     sofi_leptos::build("node_modules/x-kit/custom-elements.json")
//! }
//! ```
//!
//! With settings; a bad glob, a bad rename pattern and a missing manifest
//! arrive together:
//!
//! ```no_run
//! use sofi_leptos::{Elements, Errors, Plan};
//!
//! fn main() -> Result<(), Errors> {
//!     let elements = Elements::new("node_modules/x-kit/custom-elements.json")
//!         .only(["x-*"])
//!         .except(["x-icon"])
//!         .rename("x-*", "acme-*");
//!     Plan::file("elements.rs", elements).run()
//! }
//! ```
//!
//! Two libraries in one crate; nothing is written when either fails:
//!
//! ```no_run
//! use sofi_leptos::{Elements, Errors, Plan};
//!
//! fn main() -> Result<(), Errors> {
//!     Plan::from([
//!         Plan::file("shoelace.rs", Elements::new("vendor/shoelace.json")),
//!         Plan::file("material.rs", Elements::new("vendor/material.json")),
//!     ])
//!     .run()
//! }
//! ```
//!
//! The generated code needs these `[dependencies]`:
//!
//! ```toml
//! leptos = { version = "0.8", features = ["csr"] }
//! wasm-bindgen = "0.2"
//! js-sys = "0.3"
//! web-sys = { version = "0.3", features = ["CustomEvent", "Element"] }
//! ```
//!
//! The crate includes the file and uses the components in `view!`:
//!
//! ```ignore
//! include!(concat!(env!("OUT_DIR"), "/elements.rs"));
//! view! { <components::XButton disabled=true>"Go"</components::XButton> }
//! ```

use std::{collections::BTreeSet, path::PathBuf};

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use sofi_core::{
    Backend, Interop, Scripts, Setters,
    backend::{
        Access, AttributeKind, BackendOutput, Bodies, Children, Element, ElementCode, Helper,
        ModuleCode, Names, PropertyStorage, Slot, UnionMember, Unsupported, doc_attributes as docs,
        field_base, field_ident, indent_lines, invalid_markup_tag, json_value_expression,
        markup_expr, property_type, slot_base,
    },
};
pub use sofi_core::{Errors, Plan};

/// The crates the generated file needs, for its header.
const NOTE: &str = " Needs the `leptos` (0.8, `csr`), `wasm-bindgen`, \
                    `js-sys` and `web-sys` (features `CustomEvent`, \
                    `Element`) crates. Event details \
                    read themselves: `SomeDetail::from_event(&event)`.";

/// The elements of a manifest, generated with [`Leptos`].
pub type Elements = sofi_core::Elements<Leptos>;

/// Writes `$OUT_DIR/elements.rs` for the `custom-elements.json` at
/// `manifest` with [`Leptos`], and prints the cargo lines.
///
/// # Errors
///
/// Every failure of reading, generating or writing, together.
pub fn build(manifest: impl Into<PathBuf>) -> Result<(), Errors> {
    Plan::file("elements.rs", Elements::new(manifest)).run()
}

/// Components for client-side rendering with leptos.
#[derive(Debug, Clone, Copy, Default)]
pub struct Leptos;

impl Backend for Leptos {
    const NAME: &'static str = "leptos";
    const NOTE: &'static str = NOTE;
    const INTEROP: Interop = Interop::ClientReaders;
    const SCRIPTS: Scripts = Scripts::Omitted;
    const SETTERS: Setters = Setters::Omitted;
    // `#[component] fn X` defines `XProps` next to the component.
    const RESERVED_SUFFIXES: &'static [&'static str] = &["Props"];

    fn unsupported(&self, element: &Element) -> Vec<Unsupported> {
        invalid_markup_tag(element)
            .into_iter()
            .chain(skipped_names(element).map(|name| Unsupported::Name(name.to_owned())))
            .collect()
    }

    fn element_items(&self, _element: &ElementCode<'_>) -> BackendOutput {
        BackendOutput::default()
    }

    fn module_items(&self, module: &ModuleCode<'_>) -> BackendOutput {
        components(module)
    }
}

/// `pub mod components` with a component per element.
fn components(module: &ModuleCode<'_>) -> BackendOutput {
    let items =
        module.elements.iter().map(component).fold(BackendOutput::default(), BackendOutput::merge);
    let components = &items.tokens;
    // Only these kinds put a type or a helper of the parent module in a component.
    let from_super = module.elements.iter().flat_map(|code| &code.element.attributes).any(|a| {
        !matches!(
            a.ty.kind,
            AttributeKind::Boolean
                | AttributeKind::String
                | AttributeKind::JsOnly(_)
                | AttributeKind::Unknown(_)
        )
    });
    let import = from_super.then(|| quote! { use super::*; });
    let tokens = quote! {
        /// Leptos components wrapping the elements, for client-side rendering.
        pub mod components {
            #import

            #components
        }
    };
    BackendOutput { tokens, ..items }
}

/// Names of `element` that [`component`] skips because [`markup_name`]
/// rejects them.
fn skipped_names(element: &Element) -> impl Iterator<Item = &str> {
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
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == extra)
}

/// `<tag` with one `key=value` per line, `>`, the children, `</tag>`: a
/// `view!` body.
fn view_body(tag: &str, attributes: &[(String, TokenStream)], children: &[String]) -> String {
    let attrs = attributes
        .iter()
        .map(|(key, value)| format!("\n    {key}={}", indent_lines(&markup_expr(value))))
        .collect::<Vec<_>>()
        .concat();
    let kids = children
        .iter()
        .map(|child| format!("\n    {}", indent_lines(child)))
        .collect::<Vec<_>>()
        .concat();
    let close = if attributes.is_empty() { ">" } else { "\n>" };
    format!("<{tag}{attrs}{close}{kids}\n</{tag}>")
}

fn component(code: &ElementCode<'_>) -> BackendOutput {
    let (element, name) = (code.element, code.struct_name);
    let has_children = code.children == Children::Default;
    let (taken, _) = Names::default().thread(has_children.then_some("children"), Names::fresh);
    let (taken, parts) = taken.thread(
        code.fields.iter().filter(|field| markup_name(&field.attribute.name, '-')),
        |taken, field| {
            let (attribute, ty) = (field.attribute, field.ty);
            let prop = field_ident(&taken.fresh(&field_base(&attribute.name)));
            let doc = docs(attribute.description.as_deref());
            let (value, called) = attribute_value(&attribute.ty.kind);
            (
                quote! {
                    #doc
                    #[prop(optional, into)]
                    #prop: Option<leptos::prelude::Signal<#ty>>,
                },
                (
                    key("attr", &attribute.name),
                    quote! { move || #prop.map(|signal| { let value = signal.get(); #value }) },
                ),
                called,
            )
        },
    );
    let helpers: BTreeSet<Helper> =
        parts.iter().flat_map(|(_, _, called)| called.iter().copied()).collect();
    let (part_props, part_markup): (Vec<_>, Vec<_>) =
        parts.into_iter().map(|(prop, entry, _)| (prop, entry)).unzip();
    let (taken, properties) = properties(element, taken);
    let (property_props, property_markup): (Vec<_>, Vec<_>) = properties.into_iter().unzip();
    let children = has_children.then(|| {
        (
            quote! {
                /// The default slot.
                #[prop(optional)]
                children: Option<leptos::prelude::Children>,
            },
            "{children.map(|children| children())}".to_owned(),
        )
    });
    let (taken, (slot_props, slot_texts)) = named_slots(element, taken);
    let (_, events) = events(element, taken);
    let (event_props, event_markup): (Vec<_>, Vec<_>) = events.into_iter().unzip();
    let (children_prop, children_slot) = children.unzip();
    let props: Vec<TokenStream> = part_props
        .into_iter()
        .chain(property_props)
        .chain(children_prop)
        .chain(slot_props)
        .chain(event_props)
        .collect();
    let markup: Vec<(String, TokenStream)> =
        part_markup.into_iter().chain(property_markup).chain(event_markup).collect();
    let slots: Vec<String> = children_slot.into_iter().chain(slot_texts).collect();
    let doc = docs(element.description.as_deref());
    let body = Bodies::placeholder(name, "view");
    let tokens = quote! {
        #doc
        #[leptos::component]
        pub fn #name(#(#props)*) -> impl leptos::prelude::IntoView {
            use leptos::prelude::*;
            view! { #body }
        }
    };
    BackendOutput {
        tokens,
        helpers,
        bodies: Bodies::default().with(
            name,
            "view",
            view_body(element.tag.as_ref(), &markup, &slots),
        ),
        ..BackendOutput::default()
    }
}

/// Props and `slot` markup texts for the named slots of `element`: a prop
/// rendered as it is, whose element carries `attr:slot`, and a `_markup` prop
/// in a `<span>`.
fn named_slots(element: &Element, taken: Names) -> (Names, (Vec<TokenStream>, Vec<String>)) {
    let (taken, slots) = taken.thread(
        element.slots.iter().filter_map(|slot| match slot {
            Slot::Named { name, description } => Some((name, description)),
            Slot::Default => None,
        }),
        |taken, (slot, description)| {
            let prop = field_ident(&taken.fresh(&slot_base(taken, slot)));
            let markup = field_ident(&taken.fresh(&format!("{prop}_markup")));
            let doc = docs(description.as_deref());
            let note = format!(
                " Takes a generated element, rendered with no wrapper: give it `attr:slot=\"{slot}\"`. \
                 Free content goes through `{markup}`."
            );
            let markup_note = format!(
                " Takes free content, rendered inside `<span slot=\"{slot}\" \
                 style=\"display:contents\">`. A generated element goes through `{prop}`."
            );
            (
                quote! {
                    #doc
                    #[doc = #note]
                    #[prop(optional, into)]
                    #prop: Option<leptos::prelude::ViewFn>,
                    #doc
                    #[doc = #markup_note]
                    #[prop(optional, into)]
                    #markup: Option<leptos::prelude::ViewFn>,
                },
                format!(
                    "{{{prop}.map(|content| content.run())}}\n{{{markup}.map(|content| view! {{\n    \
                     <span slot={slot:?} style=\"display:contents\">{{content.run()}}</span>\n}})}}"
                ),
            )
        },
    );
    (taken, slots.into_iter().unzip())
}

/// Props and markup for the read-write JS properties of `element`.
fn properties(element: &Element, taken: Names) -> (Names, Vec<Entry>) {
    taken.thread(
        element.properties.iter().filter(|property| {
            property.access == Access::ReadWrite && markup_name(&property.name, '_')
        }),
        |taken, property| {
            let prop = field_ident(&taken.fresh(&field_base(&property.name)));
            let (ty, storage) = property_type(&property.kind);
            let storage = match storage {
                PropertyStorage::Send => None,
                PropertyStorage::JsOnly => Some(quote! { , leptos::prelude::LocalStorage }),
            };
            let value = signal_value(&ty);
            let note = format!(" Sets the JS property `{}`.", property.name);
            let key = key("prop", &property.name);
            (
                quote! {
                    #[doc = #note]
                    #[prop(optional, into)]
                    #prop: Option<leptos::prelude::Signal<#ty #storage>>,
                },
                (key, quote! { move || #prop.map(|signal| #value) }),
            )
        },
    )
}

/// Reads `signal` as a `JsValue`, converting unless it already is one.
fn signal_value(ty: &TokenStream) -> TokenStream {
    if ty.to_string() == "wasm_bindgen :: JsValue" {
        quote! { signal.get() }
    } else {
        quote! { wasm_bindgen::JsValue::from(signal.get()) }
    }
}

/// A prop and the markup entry that reads it.
type Entry = (TokenStream, (String, TokenStream));

/// Callback props and listeners for the events of `element`.
fn events(element: &Element, taken: Names) -> (Names, Vec<Entry>) {
    taken.thread(
        element.events.iter().filter(|event| markup_name(&event.name, '-')),
        |taken, event| {
            let prop = field_ident(&taken.fresh(&format!("on_{}", field_base(&event.name))));
            let note = format!(" Called on `{}`.", event.name);
            let key = key("on", &event.name);
            (
                quote! {
                    #[doc = #note]
                    #[prop(optional, into)]
                    #prop: Option<leptos::prelude::Callback<web_sys::CustomEvent>>,
                },
                (
                    key,
                    quote! {
                        move |event: web_sys::Event| {
                            if let Some(callback) = #prop {
                                callback.run(wasm_bindgen::JsCast::unchecked_into(event));
                            }
                        }
                    },
                ),
            )
        },
    )
}

/// The expression turning `value: T` into `Option<String>`, `None` for an
/// absent boolean attribute, and the helpers it calls.
fn attribute_value(kind: &AttributeKind) -> (TokenStream, BTreeSet<Helper>) {
    match kind {
        AttributeKind::Boolean => (quote! { value.then(String::new) }, BTreeSet::new()),
        AttributeKind::String | AttributeKind::JsOnly(_) | AttributeKind::Unknown(_) => {
            (quote! { Some(value) }, BTreeSet::new())
        }
        AttributeKind::Number => {
            (quote! { Some(js_number(value)) }, BTreeSet::from([Helper::JsNumber]))
        }
        AttributeKind::Json(shape) => {
            let BackendOutput { tokens: write, helpers, .. } =
                json_value_expression(shape, &format_ident!("value"));
            (
                quote! { let value = &value; let out = &mut String::new(); #write Some(out.clone()) },
                helpers,
            )
        }
        AttributeKind::Union(members) | AttributeKind::Alias { members, .. }
            if members.iter().any(|member| {
                matches!(member, UnionMember::String | UnionMember::Number | UnionMember::Boolean)
            }) =>
        {
            (quote! { Some(value.to_string()) }, BTreeSet::new())
        }
        AttributeKind::Union(_) | AttributeKind::Alias { .. } => {
            (quote! { Some(value.as_str().to_owned()) }, BTreeSet::new())
        }
    }
}

/// `prefix:name` as `view!` reads it; `name` passed [`markup_name`].
fn key(prefix: &str, name: &str) -> String {
    format!("{prefix}:{name}")
}
